//! Starts the game process, streams its log and watches for its end.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};
use tracing::{info, warn};
use xcvoxel_auth::LaunchAuth;
use xcvoxel_core::{WindowMode, unix_now};
use xcvoxel_instance::settings::split_command_line;
use xcvoxel_meta::RuleContext;
use xcvoxel_net::DownloadProgress;

use crate::crash::{CrashHint, analyze_crash, read_crash_report};
use crate::error::{LaunchError, LaunchResult};
use crate::jvm::{build_gc_flags, join_classpath, substitute_placeholders};
use crate::prepare::{LaunchStage, PreparedLaunch, QuickPlay};
use crate::system::{maximized_size, wait_for_window};

/// Lines kept for the crash analysis.
const TAIL_LINES: usize = 600;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogStream {
    Stdout,
    Stderr,
    Launcher,
}

#[derive(Debug, Clone)]
pub enum LaunchEvent {
    StageChanged(LaunchStage),
    DownloadProgress(DownloadProgress),
    Started {
        pid: Option<u32>,
        command_preview: String,
    },
    LogLine {
        stream: LogStream,
        line: String,
    },
    /// The game shows its window.
    WindowOpened,
    Exited {
        exit_code: Option<i32>,
        started_at: i64,
        ended_at: i64,
        duration_secs: i64,
        /// The user ended the process, so a bad exit code means nothing.
        killed: bool,
        crash_hint: Option<CrashHint>,
    },
}

/// Control handle of a running game.
pub struct RunningInstanceHandle {
    kill_tx: Option<oneshot::Sender<()>>,
}

impl RunningInstanceHandle {
    pub fn kill(&mut self) {
        if let Some(tx) = self.kill_tx.take() {
            let _ = tx.send(());
        }
    }
}

/// Build the complete argument list: JVM options, main class, game arguments.
pub fn build_command_args(prepared: &PreparedLaunch, auth: &LaunchAuth) -> Vec<String> {
    let (profile, options) = (&prepared.profile, &prepared.options);
    let text = |path: &Path| path.to_string_lossy().into_owned();
    let mut ctx = RuleContext::current();
    let mut vars: HashMap<&str, String> = HashMap::from([
        ("auth_player_name", auth.username.clone()),
        // Forge looks for the client JAR by this name.
        ("version_name", profile.mc_version.clone()),
        ("game_directory", text(&prepared.game_dir)),
        ("assets_root", text(&prepared.assets_dir)),
        ("game_assets", text(&prepared.game_assets_dir)),
        ("assets_index_name", profile.asset_index.id.clone()),
        ("auth_uuid", auth.uuid.clone()),
        ("auth_access_token", auth.access_token.clone()),
        ("auth_session", format!("token:{}:{}", auth.access_token, auth.uuid)),
        ("clientid", "0".to_string()),
        ("auth_xuid", "0".to_string()),
        ("user_type", "msa".to_string()),
        ("user_properties", "{}".to_string()),
        ("version_type", profile.version_type.clone()),
        ("natives_directory", text(&prepared.natives_dir)),
        ("launcher_name", "XCVoxel".to_string()),
        ("launcher_version", env!("CARGO_PKG_VERSION").to_string()),
        ("classpath", join_classpath(&prepared.classpath)),
        ("classpath_separator", if cfg!(windows) { ";" } else { ":" }.to_string()),
        ("library_directory", text(&prepared.libraries_dir)),
    ]);
    let size = match options.window.mode {
        WindowMode::Windowed => options.window.width.zip(options.window.height),
        WindowMode::Maximized => maximized_size(),
        WindowMode::Fullscreen => None,
    };
    if let Some((width, height)) = size {
        ctx = ctx.with_feature("has_custom_resolution", true);
        vars.insert("resolution_width", width.to_string());
        vars.insert("resolution_height", height.to_string());
    }
    match &prepared.quick_play {
        Some(QuickPlay::World(world)) => {
            ctx = ctx.with_feature("is_quick_play_singleplayer", true);
            vars.insert("quickPlaySingleplayer", world.clone());
        }
        Some(QuickPlay::Server(address)) => {
            ctx = ctx.with_feature("is_quick_play_multiplayer", true);
            vars.insert("quickPlayMultiplayer", address.clone());
        }
        None => {}
    }

    let mut args = build_gc_flags(options.arguments.preset, prepared.java.major, &options.memory);
    args.push("-Dlog4j2.formatMsgNoLookups=true".to_string());
    args.extend(["-Dstdout.encoding=UTF-8".to_string(), "-Dstderr.encoding=UTF-8".to_string()]);
    args.extend(prepared.home_dir.as_deref().map(|home| format!("-Duser.home={}", text(home))));
    args.extend(prepared.proxy_args.iter().cloned());
    args.extend(prepared.log_config_arg.clone());
    args.extend(prepared.agent_args.iter().cloned());
    args.extend(
        profile.resolve_jvm_args(&ctx).iter().map(|raw| substitute_placeholders(raw, &vars)),
    );
    for (library, path) in [
        ("glfw", &options.tweaks.glfw),
        ("openal", &options.tweaks.openal),
        ("sdl", &options.tweaks.sdl),
    ] {
        let path = path.as_deref().map(text);
        args.extend(path.map(|path| format!("-Dorg.lwjgl.{library}.libname={path}")));
    }
    args.extend(split_command_line(&options.arguments.java));

    args.push(profile.main_class.clone());

    let mut game_args: Vec<String> = profile
        .resolve_game_args(&ctx)
        .iter()
        .map(|raw| substitute_placeholders(raw, &vars))
        .collect();
    // Older versions have no conditional arguments, but know these options.
    let has = |args: &[String], name: &str| args.iter().any(|arg| arg == name);
    if let Some((width, height)) = size
        && !has(&game_args, "--width")
    {
        game_args.extend(["--width".into(), width.to_string()]);
        game_args.extend(["--height".into(), height.to_string()]);
    }
    if let Some(QuickPlay::Server(address)) = &prepared.quick_play
        && !has(&game_args, "--quickPlayMultiplayer")
    {
        let (host, port) = xcvoxel_instance::ping::split_address(address);
        game_args.extend(["--server".into(), host]);
        game_args.extend(["--port".into(), port.unwrap_or(25565).to_string()]);
    }
    args.extend(game_args);
    if options.window.mode == WindowMode::Fullscreen {
        args.push("--fullscreen".to_string());
    }
    args.extend(split_command_line(&options.arguments.game));
    args
}

fn redact_command_preview(
    program: &str,
    args: &[String],
    access_token: &str,
    extra_secrets: &[String],
) -> String {
    let mut parts = Vec::with_capacity(args.len() + 1);
    parts.push(program.to_string());
    let mut redact_next = false;
    for arg in args {
        if redact_next {
            parts.push("***".to_string());
            redact_next = false;
        } else if arg == "--accessToken" {
            redact_next = true;
            parts.push(arg.clone());
        } else if let Some(prefix) =
            ["-Dhttp.proxyPassword=", "-Dhttps.proxyPassword=", "-Djava.net.socks.password="]
                .into_iter()
                .find(|prefix| arg.starts_with(prefix))
        {
            parts.push(format!("{prefix}***"));
        } else {
            let mut clean = if access_token.len() > 1 && arg.contains(access_token) {
                arg.replace(access_token, "***")
            } else {
                arg.clone()
            };
            for secret in extra_secrets {
                if secret.len() > 1 && clean.contains(secret.as_str()) {
                    clean = clean.replace(secret.as_str(), "***");
                }
            }
            parts.push(clean);
        }
    }
    parts.join(" ")
}

/// Variables for the user's commands, named like in MultiMC and Prism Launcher so that existing
/// scripts keep working.
fn instance_variables(prepared: &PreparedLaunch) -> BTreeMap<String, String> {
    let text = |path: &Path| path.to_string_lossy().into_owned();
    let options = &prepared.options;
    let java_args = [
        build_gc_flags(options.arguments.preset, prepared.java.major, &options.memory),
        split_command_line(&options.arguments.java),
    ];
    BTreeMap::from([
        ("INST_NAME".to_string(), prepared.instance.name.clone()),
        ("INST_ID".to_string(), prepared.instance.slug.clone()),
        ("INST_DIR".to_string(), text(&prepared.instance_dir)),
        ("INST_MC_DIR".to_string(), text(&prepared.game_dir)),
        ("INST_JAVA".to_string(), text(&prepared.java.path)),
        ("INST_JAVA_ARGS".to_string(), java_args.concat().join(" ")),
        ("INST_MC_VER".to_string(), prepared.instance.mc_version.clone()),
    ])
}

/// Split a user command and replace `$INST_…` in it. No shell is involved, so names of
/// instances cannot inject anything.
fn parse_user_command(raw: &str, variables: &BTreeMap<String, String>) -> Vec<String> {
    // Longest names first: `$INST_MC_DIR` must not be read as `$INST_MC` + `_DIR`.
    let mut names: Vec<_> = variables.iter().collect();
    names.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
    split_command_line(raw)
        .into_iter()
        .map(|part| {
            names.iter().fold(part, |part, (name, value)| part.replace(&format!("${name}"), value))
        })
        .collect()
}

fn base_command(parts: &[String], prepared: &PreparedLaunch) -> Option<Command> {
    let (program, args) = parts.split_first()?;
    let mut command = Command::new(program);
    if cfg!(target_os = "linux") {
        // An AppImage describes itself in these. The game would pass them on to other programs.
        for name in ["APPDIR", "APPIMAGE", "ARGV0", "OWD"] {
            command.env_remove(name);
        }
    }
    command
        .args(args)
        .current_dir(&prepared.game_dir)
        .envs(instance_variables(prepared))
        .envs(&prepared.options.env)
        .stdin(Stdio::null());
    #[cfg(target_os = "windows")]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    Some(command)
}

/// Wrapper programs and variables behind the Linux switches.
fn linux_extras(prepared: &PreparedLaunch) -> (Vec<String>, Vec<(&'static str, &'static str)>) {
    let linux = prepared.options.linux;
    let (mut wrapper, mut env) = (Vec::new(), Vec::new());
    if !cfg!(target_os = "linux") {
        return (wrapper, env);
    }
    if linux.gamemode {
        wrapper.push("gamemoderun".to_string());
    }
    if linux.mangohud {
        wrapper.push("mangohud".to_string());
    }
    if linux.dedicated_gpu {
        env.extend([
            ("DRI_PRIME", "1"),
            ("__NV_PRIME_RENDER_OFFLOAD", "1"),
            ("__VK_LAYER_NV_optimus", "NVIDIA_only"),
            ("__GLX_VENDOR_LIBRARY_NAME", "nvidia"),
        ]);
    }
    (wrapper, env)
}

/// The system's GLFW supports Wayland where the bundled one may not.
fn wayland_argument(prepared: &PreparedLaunch) -> Option<String> {
    if !cfg!(target_os = "linux") || !prepared.options.linux.native_wayland {
        return None;
    }
    ["/usr/lib/libglfw.so.3", "/usr/lib64/libglfw.so.3", "/usr/lib/x86_64-linux-gnu/libglfw.so.3"]
        .into_iter()
        .find(|path| Path::new(path).exists())
        .map(|path| format!("-Dorg.lwjgl.glfw.libname={path}"))
}

/// Run the user's "before start" command, then start the game. Events arrive on `event_tx`
/// until [`LaunchEvent::Exited`].
pub async fn start_prepared_instance(
    prepared: PreparedLaunch,
    auth: LaunchAuth,
    event_tx: mpsc::UnboundedSender<LaunchEvent>,
) -> LaunchResult<RunningInstanceHandle> {
    let _ = event_tx.send(LaunchEvent::StageChanged(LaunchStage::StartingGame));
    let variables = instance_variables(&prepared);

    let pre_launch = parse_user_command(&prepared.options.commands.pre_launch, &variables);
    if let Some(mut command) = base_command(&pre_launch, &prepared) {
        let failed = |message: String| LaunchError::PreLaunchCommand(message);
        let output = command
            .kill_on_drop(true)
            .output()
            .await
            .map_err(|err| failed(format!("{}: {err}", pre_launch[0])))?;
        for (stream, bytes) in
            [(LogStream::Stdout, &output.stdout), (LogStream::Stderr, &output.stderr)]
        {
            for line in String::from_utf8_lossy(bytes).lines() {
                let _ = event_tx.send(LaunchEvent::LogLine { stream, line: line.to_string() });
            }
        }
        if !output.status.success() {
            return Err(failed(output.status.to_string()));
        }
    }

    let (mut parts, linux_env) = linux_extras(&prepared);
    parts.extend(parse_user_command(&prepared.options.commands.wrapper, &variables));
    parts.push(prepared.java.path.to_string_lossy().into_owned());
    parts.extend(wayland_argument(&prepared));
    parts.extend(build_command_args(&prepared, &auth));
    let preview =
        redact_command_preview(&parts[0], &parts[1..], &auth.access_token, &prepared.secrets);

    let mut command = base_command(&parts, &prepared).expect("a command with a program");
    if let Some(home) = &prepared.home_dir {
        command.env(if cfg!(windows) { "APPDATA" } else { "HOME" }, home);
    }
    // Closing the launcher must not take the game with it, so there is no `kill_on_drop`.
    let mut child =
        command.envs(linux_env).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(
            |err| match err.raw_os_error() {
                // A program for Intel on a Mac that cannot run those.
                Some(86) if cfg!(target_os = "macos") => LaunchError::NeedsRosetta,
                _ => LaunchError::io(Path::new(&parts[0]))(err),
            },
        )?;

    let pid = child.id();
    let started_at = unix_now();
    info!(instance = %prepared.instance.name, ?pid, "started Minecraft");
    let _ = event_tx.send(LaunchEvent::Started { pid, command_preview: preview });

    let ended = Arc::new(AtomicBool::new(false));
    if let Some(pid) = pid {
        let (ended, event_tx) = (ended.clone(), event_tx.clone());
        let maximize = prepared.options.window.mode == WindowMode::Maximized;
        tokio::task::spawn_blocking(move || {
            if wait_for_window(pid, maximize, &ended) {
                let _ = event_tx.send(LaunchEvent::WindowOpened);
            }
        });
    }

    let (tail_tx, mut tail_rx) = mpsc::unbounded_channel::<String>();
    let mut readers = tokio::task::JoinSet::new();
    if let Some(stdout) = child.stdout.take() {
        readers.spawn(forward_lines(stdout, LogStream::Stdout, event_tx.clone(), tail_tx.clone()));
    }
    if let Some(stderr) = child.stderr.take() {
        readers.spawn(forward_lines(stderr, LogStream::Stderr, event_tx.clone(), tail_tx.clone()));
    }
    drop(tail_tx);

    let (kill_tx, mut kill_rx) = oneshot::channel::<()>();
    tokio::spawn(async move {
        let mut tail: VecDeque<String> = VecDeque::with_capacity(TAIL_LINES);
        let mut remember = |line: String| {
            if tail.len() == TAIL_LINES {
                tail.pop_front();
            }
            tail.push_back(line);
        };
        let mut killed = false;
        let status = loop {
            tokio::select! {
                Some(line) = tail_rx.recv() => remember(line),
                Ok(()) = &mut kill_rx, if !killed => {
                    killed = true;
                    warn!(instance = %prepared.instance.name, "ending Minecraft on request");
                    let _ = child.start_kill();
                }
                status = child.wait() => break status.ok(),
            }
        };
        ended.store(true, Ordering::Relaxed);
        // The last lines can still be on their way. A program started by the game may keep the
        // pipes open, so do not wait forever.
        let drain = async {
            while let Some(line) = tail_rx.recv().await {
                remember(line);
            }
        };
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), drain).await;

        let exit_code = status.and_then(exit_code);
        let ended_at = unix_now();
        // Nobody waits for this command: the game is over, however long it takes. It is started
        // before anybody hears of that, because the launcher may close then.
        let post_exit = parse_user_command(&prepared.options.commands.post_exit, &variables);
        if let Some(mut command) = base_command(&post_exit, &prepared)
            && let Err(err) = command.stdout(Stdio::null()).stderr(Stdio::null()).spawn()
        {
            let line = format!("{}: {err}", post_exit[0]);
            let _ = event_tx.send(LaunchEvent::LogLine { stream: LogStream::Launcher, line });
        }
        let crash_hint = if killed {
            None
        } else {
            let report = read_crash_report(&prepared.game_dir, started_at);
            analyze_crash(exit_code, &Vec::from(tail), report.as_deref())
        };
        let _ = event_tx.send(LaunchEvent::Exited {
            exit_code,
            started_at,
            ended_at,
            duration_secs: (ended_at - started_at).max(0),
            killed,
            crash_hint,
        });
        drop(readers);
    });
    Ok(RunningInstanceHandle { kill_tx: Some(kill_tx) })
}

/// Exit code of a game. Signals that ended it are counted from 128 on, as in a shell.
fn exit_code(status: ExitStatus) -> Option<i32> {
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
        return Some(128 + signal);
    }
    status.code()
}

/// Send every line to the log and the crash analysis. Bytes that are not UTF-8 are replaced:
/// Java on Windows often writes in the system's old character set.
async fn forward_lines(
    pipe: impl AsyncRead + Unpin,
    stream: LogStream,
    events: mpsc::UnboundedSender<LaunchEvent>,
    tail: mpsc::UnboundedSender<String>,
) {
    let mut reader = BufReader::new(pipe);
    let mut buffer = Vec::new();
    while matches!(reader.read_until(b'\n', &mut buffer).await, Ok(count) if count > 0) {
        let line = String::from_utf8_lossy(&buffer).trim_end_matches(['\r', '\n']).to_string();
        buffer.clear();
        let _ = tail.send(line.clone());
        let _ = events.send(LaunchEvent::LogLine { stream, line });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_access_token_and_proxy_password_from_command_preview() {
        let secret = "eyJhbGciOiJSUzI1NiJ9.SECRET";
        let args = [
            "-Dhttp.proxyPassword=myProxyPass",
            "-Djava.net.socks.password=socksPass",
            "--username",
            "Player",
            "--accessToken",
            secret,
            &format!("token:{secret}:1"),
        ]
        .map(str::to_string);
        let preview = redact_command_preview("java", &args, secret, &["myProxyPass".to_string()]);
        assert!(preview.contains("Player") && preview.contains("--accessToken ***"));
        assert!(preview.contains("-Dhttp.proxyPassword=***"));
        assert!(preview.contains("-Djava.net.socks.password=***"));
        assert!(!preview.contains("SECRET"));
        assert!(!preview.contains("myProxyPass"));
        assert!(!preview.contains("socksPass"));
    }

    /// A program that ends at once takes the place of Java.
    #[tokio::test]
    async fn the_game_is_over_before_the_command_after_it() {
        let (java, command) = if cfg!(windows) {
            ("hostname.exe", "ping -n 11 127.0.0.1")
        } else {
            ("/bin/echo", "sleep 10")
        };
        let tmp = tempfile::TempDir::new().expect("temp dir");
        let dir = tmp.path().to_path_buf();
        let instance = serde_json::json!({
            "id": "i", "slug": "i", "name": "I", "group_name": "", "sort_order": 0,
            "mc_version": "1.0", "loader": "vanilla", "loader_version": null,
            "graphics_backend": "auto", "icon_key": "x", "plate": "", "banner": "",
            "playtime_secs": 0, "last_played_at": null, "created_at": 0, "updated_at": 0,
            "pinned": false,
        });
        let details = serde_json::json!({
            "id": "1.0", "type": "release", "mainClass": "Main", "assets": "a",
            "assetIndex": { "id": "a", "sha1": "", "size": 0, "url": "" },
            "downloads": { "client": { "sha1": "", "size": 0, "url": "" } },
        });
        let mut options = xcvoxel_core::GameOptions::default();
        options.commands.post_exit = command.into();
        let prepared = PreparedLaunch {
            instance: serde_json::from_value(instance).expect("instance"),
            loader_version: None,
            instance_dir: dir.clone(),
            game_dir: dir.clone(),
            natives_dir: dir.clone(),
            libraries_dir: dir.clone(),
            assets_dir: dir.clone(),
            game_assets_dir: dir,
            home_dir: None,
            java: xcvoxel_java::JavaInstallation {
                path: java.into(),
                version_string: "21".into(),
                major: 21,
                vendor: String::new(),
                arch: String::new(),
                managed: false,
            },
            profile: xcvoxel_meta::LaunchProfile::from_vanilla(
                &serde_json::from_value(details).expect("details"),
            ),
            classpath: Vec::new(),
            agent_args: Vec::new(),
            proxy_args: Vec::new(),
            secrets: Vec::new(),
            log_config_arg: None,
            options,
            quick_play: None,
        };
        let auth = LaunchAuth { username: "A".into(), uuid: "0".into(), access_token: "0".into() };
        let (tx, mut events) = mpsc::unbounded_channel();
        let _handle = start_prepared_instance(prepared, auth, tx).await.expect("start");
        let ended = async {
            while let Some(event) = events.recv().await {
                match event {
                    LaunchEvent::Exited { .. } => return true,
                    LaunchEvent::LogLine { stream: LogStream::Launcher, line } => panic!("{line}"),
                    _ => {}
                }
            }
            false
        };
        let ended = tokio::time::timeout(std::time::Duration::from_secs(8), ended).await;
        assert_eq!(ended, Ok(true));
    }

    #[test]
    fn user_commands_get_instance_variables_without_a_shell() {
        let variables = BTreeMap::from([
            ("INST_MC_DIR".to_string(), "C:/My Games".to_string()),
            ("INST_NAME".to_string(), "a; rm -rf".to_string()),
        ]);
        assert_eq!(
            parse_user_command("backup --from $INST_MC_DIR/saves $INST_NAME", &variables),
            ["backup", "--from", "C:/My Games/saves", "a; rm -rf"]
        );
        assert!(parse_user_command("  ", &variables).is_empty());
    }

    #[test]
    fn proxy_jvm_args_cover_http_socks_system_and_disabled() {
        use crate::prepare::build_proxy_args;
        use xcvoxel_core::{ProxyConfig, ProxyKind};

        let off = ProxyConfig {
            kind: ProxyKind::Http,
            host: "proxy.local".into(),
            port: 8080,
            apply_to_minecraft: false,
            ..ProxyConfig::default()
        };
        assert!(build_proxy_args(&off, Some("secret")).0.is_empty());

        let http = ProxyConfig {
            kind: ProxyKind::Http,
            host: "proxy.local".into(),
            port: 8080,
            username: "alice".into(),
            apply_to_minecraft: true,
        };
        let (args, secrets) = build_proxy_args(&http, Some("s3cr3t"));
        assert!(args.contains(&"-Dhttp.proxyHost=proxy.local".to_string()));
        assert!(args.contains(&"-Dhttps.proxyPort=8080".to_string()));
        assert!(args.contains(&"-Dhttp.proxyUser=alice".to_string()));
        assert!(args.contains(&"-Dhttps.proxyPassword=s3cr3t".to_string()));
        assert_eq!(secrets, vec!["s3cr3t".to_string()]);

        let socks = ProxyConfig {
            kind: ProxyKind::Socks5,
            host: "127.0.0.1".into(),
            port: 1080,
            username: "bob".into(),
            apply_to_minecraft: true,
        };
        let (args, secrets) = build_proxy_args(&socks, Some("pw"));
        assert!(args.contains(&"-DsocksProxyHost=127.0.0.1".to_string()));
        assert!(args.contains(&"-DsocksProxyPort=1080".to_string()));
        assert!(args.contains(&"-Djava.net.socks.username=bob".to_string()));
        assert!(args.contains(&"-Djava.net.socks.password=pw".to_string()));
        assert_eq!(secrets, vec!["pw".to_string()]);

        let sys = ProxyConfig { kind: ProxyKind::System, apply_to_minecraft: true, ..off };
        assert_eq!(
            build_proxy_args(&sys, None).0,
            vec!["-Djava.net.useSystemProxies=true".to_string()]
        );
    }
}
