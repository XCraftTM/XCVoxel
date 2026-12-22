use std::collections::{HashMap, VecDeque};
use std::process::Stdio;
use std::time::{SystemTime, UNIX_EPOCH};

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};
use tracing::{info, warn};
use xcvoxel_auth::LaunchAuth;
use xcvoxel_meta::RuleContext;
use xcvoxel_net::DownloadProgress;

use crate::error::{LaunchError, LaunchResult};
use crate::jvm::{
    CrashHint, analyze_crash_hint, build_gc_flags, join_classpath, substitute_placeholders,
};
use crate::prepare::{LaunchStage, PreparedLaunch};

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
    Exited {
        exit_code: Option<i32>,
        started_at: i64,
        ended_at: i64,
        duration_secs: i64,
        crash_hint: Option<CrashHint>,
    },
}

/// Control handle for a live Minecraft process, allowing instant Force Kill.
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

/// Assemble the complete JVM + main class + game argument list for `prepared` and `auth`.
pub fn build_command_args(prepared: &PreparedLaunch, auth: &LaunchAuth) -> Vec<String> {
    let mut rule_ctx = RuleContext::current();
    if prepared.quick_play_singleplayer.is_some() {
        rule_ctx = rule_ctx.with_feature("is_quick_play_singleplayer", true);
    }
    if prepared.quick_play_multiplayer.is_some() {
        rule_ctx = rule_ctx.with_feature("is_quick_play_multiplayer", true);
    }

    let classpath_str = join_classpath(&prepared.classpath);
    let mut vars: HashMap<&str, String> = HashMap::new();
    vars.insert("auth_player_name", auth.username.clone());
    vars.insert("version_name", prepared.version_details.id.clone());
    vars.insert("game_directory", prepared.game_dir.to_string_lossy().into_owned());
    vars.insert("assets_root", prepared.assets_dir.to_string_lossy().into_owned());
    vars.insert("game_assets", prepared.assets_dir.to_string_lossy().into_owned());
    vars.insert("assets_index_name", prepared.asset_index_id.clone());
    vars.insert("auth_uuid", auth.uuid.clone());
    vars.insert("auth_access_token", auth.access_token.clone());
    vars.insert("auth_session", format!("token:{}:{}", auth.access_token, auth.uuid));
    vars.insert("clientid", "0".to_string());
    vars.insert("auth_xuid", "0".to_string());
    vars.insert("user_type", auth.user_type.clone());
    vars.insert("user_properties", "{}".to_string());
    vars.insert("version_type", prepared.version_details.version_type.clone());
    vars.insert("natives_directory", prepared.natives_dir.to_string_lossy().into_owned());
    vars.insert("launcher_name", "XCVoxel".to_string());
    vars.insert("launcher_version", env!("CARGO_PKG_VERSION").to_string());
    vars.insert("classpath", classpath_str);
    vars.insert(
        "classpath_separator",
        if cfg!(target_os = "windows") { ";" } else { ":" }.to_string(),
    );
    vars.insert(
        "library_directory",
        prepared
            .assets_dir
            .parent()
            .map(|root| root.join("libraries"))
            .unwrap_or_else(|| prepared.game_dir.join("libraries"))
            .to_string_lossy()
            .into_owned(),
    );
    if let Some(sp) = &prepared.quick_play_singleplayer {
        vars.insert("quickPlaySingleplayer", sp.clone());
    }
    if let Some(mp) = &prepared.quick_play_multiplayer {
        vars.insert("quickPlayMultiplayer", mp.clone());
    }

    let mut args = build_gc_flags(
        &prepared.jvm_preset,
        prepared.java.major,
        prepared.min_memory_mb,
        prepared.max_memory_mb,
    );

    if let Some(log4j) = &prepared.log4j_arg {
        args.push(log4j.clone());
    }

    for raw in prepared.version_details.resolve_jvm_args(&rule_ctx) {
        args.push(substitute_placeholders(&raw, &vars));
    }

    args.push(prepared.version_details.main_class.clone());

    for raw in prepared.version_details.resolve_game_args(&rule_ctx) {
        args.push(substitute_placeholders(&raw, &vars));
    }

    args
}

fn redact_command_preview(java_path: &str, args: &[String], access_token: &str) -> String {
    let mut parts = Vec::with_capacity(args.len() + 1);
    parts.push(java_path.to_string());
    let mut redact_next = false;
    for arg in args {
        if redact_next {
            parts.push("***".to_string());
            redact_next = false;
            continue;
        }
        if arg == "--accessToken" {
            redact_next = true;
            parts.push(arg.clone());
        } else if !access_token.is_empty() && access_token != "0" && arg.contains(access_token) {
            parts.push(arg.replace(access_token, "***"));
        } else {
            parts.push(arg.clone());
        }
    }
    parts.join(" ")
}

/// Spawn a prepared Minecraft instance asynchronously, streaming stdout/stderr live and
/// emitting an [`LaunchEvent::Exited`] event with playtime & crash hints when done.
pub fn spawn_prepared_instance(
    prepared: PreparedLaunch,
    auth: LaunchAuth,
    event_tx: mpsc::UnboundedSender<LaunchEvent>,
) -> LaunchResult<RunningInstanceHandle> {
    let _ = event_tx.send(LaunchEvent::StageChanged(LaunchStage::StartingGame));

    let args = build_command_args(&prepared, &auth);
    let preview =
        redact_command_preview(&prepared.java.path.to_string_lossy(), &args, &auth.access_token);

    let mut cmd = Command::new(&prepared.java.path);
    cmd.args(&args)
        .current_dir(&prepared.game_dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd
        .spawn()
        .map_err(|source| LaunchError::Io { path: prepared.java.path.clone(), source })?;

    let pid = child.id();
    let started_at = unix_now();
    info!(instance = %prepared.instance_name, ?pid, "spawned Minecraft process");

    let _ = event_tx.send(LaunchEvent::Started { pid, command_preview: preview });
    let _ = event_tx.send(LaunchEvent::StageChanged(LaunchStage::Running));

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let (kill_tx, mut kill_rx) = oneshot::channel::<()>();

    let (tail_tx, mut tail_rx) = mpsc::unbounded_channel::<String>();

    if let Some(out) = stdout {
        let tx = event_tx.clone();
        let ttx = tail_tx.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(out).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let _ = ttx.send(line.clone());
                let _ = tx.send(LaunchEvent::LogLine { stream: LogStream::Stdout, line });
            }
        });
    }

    if let Some(err) = stderr {
        let tx = event_tx.clone();
        let ttx = tail_tx.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(err).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let _ = ttx.send(line.clone());
                let _ = tx.send(LaunchEvent::LogLine { stream: LogStream::Stderr, line });
            }
        });
    }
    drop(tail_tx);

    let inst_name = prepared.instance_name.clone();
    tokio::spawn(async move {
        let mut tail: VecDeque<String> = VecDeque::with_capacity(80);
        let exit_code: Option<i32>;

        loop {
            tokio::select! {
                Some(line) = tail_rx.recv() => {
                    if tail.len() >= 80 {
                        tail.pop_front();
                    }
                    tail.push_back(line);
                }
                _ = &mut kill_rx => {
                    warn!(instance = %inst_name, "force-killing Minecraft process");
                    let _ = event_tx.send(LaunchEvent::LogLine {
                        stream: LogStream::Launcher,
                        line: "Process force-killed by user.".to_string(),
                    });
                    let _ = child.kill().await;
                    let status = child.wait().await.ok();
                    exit_code = status.and_then(|s| s.code());
                    break;
                }
                status_res = child.wait() => {
                    exit_code = status_res.ok().and_then(|s| s.code());
                    break;
                }
            }
        }

        // Drain any remaining buffered lines briefly for crash analysis.
        while let Ok(line) = tail_rx.try_recv() {
            if tail.len() >= 80 {
                tail.pop_front();
            }
            tail.push_back(line);
        }

        let ended_at = unix_now();
        let duration_secs = (ended_at - started_at).max(0);
        let tail_vec: Vec<String> = tail.into_iter().collect();
        let crash_hint = analyze_crash_hint(exit_code, &tail_vec);

        let _ = event_tx.send(LaunchEvent::StageChanged(LaunchStage::Exited));
        let _ = event_tx.send(LaunchEvent::Exited {
            exit_code,
            started_at,
            ended_at,
            duration_secs,
            crash_hint,
        });
    });

    Ok(RunningInstanceHandle { kill_tx: Some(kill_tx) })
}

fn unix_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_access_token_from_command_preview() {
        let args = vec![
            "--username".to_string(),
            "XCraftTM".to_string(),
            "--accessToken".to_string(),
            "eyJhbGciOiJSUzI1NiJ9.SECRET".to_string(),
        ];
        let preview = redact_command_preview("java", &args, "eyJhbGciOiJSUzI1NiJ9.SECRET");
        assert!(preview.contains("XCraftTM"));
        assert!(!preview.contains("SECRET"));
        assert!(preview.contains("--accessToken ***"));
    }
}
