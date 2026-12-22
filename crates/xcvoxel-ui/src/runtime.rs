use std::collections::HashMap;
use std::sync::{Arc, Mutex, mpsc};

use tracing::info;
use xcvoxel_auth::{
    AccountManager, AccountRecord, DeviceCodePrompt, complete_minecraft_auth, poll_device_code,
    resolve_msa_client_id, start_device_code,
};
use xcvoxel_core::{InstanceRecord, LauncherConfig, LauncherPaths};
use xcvoxel_java::{
    JavaInstallation, component_for_java_major, detect_installations, ensure_java_runtime,
};
use xcvoxel_launch::{
    CrashHint, JvmPreset, LaunchEvent, LaunchStage, LogStream, PrepareConfig,
    RunningInstanceHandle, prepare_vanilla_instance, spawn_prepared_instance,
};
use xcvoxel_meta::{MojangMetaClient, VersionManifestV2};
use xcvoxel_net::{DownloadProgress, NetClient};

/// Events pushed from Tokio background tasks back to the GPUI foreground shell.
#[derive(Debug, Clone)]
pub enum BgEvent {
    ManifestLoaded(Result<VersionManifestV2, String>),
    JavaScanned(Vec<JavaInstallation>),
    JavaProvisionProgress {
        major: u32,
        progress: DownloadProgress,
    },
    JavaProvisioned {
        major: u32,
        result: Result<JavaInstallation, String>,
    },
    DeviceCodeStarted(Result<DeviceCodePrompt, String>),
    MsaLoginCompleted(Result<AccountRecord, String>),
    InstanceStage {
        instance_id: String,
        stage: LaunchStage,
    },
    InstanceDownloadProgress {
        instance_id: String,
        progress: DownloadProgress,
    },
    InstanceStarted {
        instance_id: String,
        pid: Option<u32>,
        command_preview: String,
    },
    InstanceLogLine {
        instance_id: String,
        stream: LogStream,
        line: String,
    },
    InstanceExited {
        instance_id: String,
        exit_code: Option<i32>,
        started_at: i64,
        ended_at: i64,
        duration_secs: i64,
        crash_hint: Option<CrashHint>,
    },
    InstanceLaunchFailed {
        instance_id: String,
        error: String,
    },
}

/// Headless background Tokio runtime bridge for non-blocking downloads, auth, Java
/// provisioning, and live Minecraft process management.
pub struct LauncherRuntime {
    rt: tokio::runtime::Runtime,
    net: NetClient,
    paths: LauncherPaths,
    accounts: AccountManager,
    tx: mpsc::Sender<BgEvent>,
    rx: Mutex<mpsc::Receiver<BgEvent>>,
    running: Arc<Mutex<HashMap<String, RunningInstanceHandle>>>,
}

impl LauncherRuntime {
    pub fn new(paths: LauncherPaths, use_hardlinks: bool) -> anyhow::Result<Self> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .thread_name("xcvoxel-bg")
            .build()?;

        let net = NetClient::with_cache_db(
            Some(paths.blobs_dir()),
            Some(paths.database_file()),
            use_hardlinks,
        )?;
        let accounts = AccountManager::new(paths.accounts_file());
        let (tx, rx) = mpsc::channel();

        Ok(Self {
            rt,
            net,
            paths,
            accounts,
            tx,
            rx: Mutex::new(rx),
            running: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    pub fn account_manager(&self) -> &AccountManager {
        &self.accounts
    }

    /// Drain all pending background events without blocking the UI thread.
    pub fn drain_events(&self) -> Vec<BgEvent> {
        let mut out = Vec::new();
        if let Ok(rx) = self.rx.lock() {
            while let Ok(ev) = rx.try_recv() {
                out.push(ev);
            }
        }
        out
    }

    pub fn fetch_mojang_manifest(&self) {
        let net = self.net.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let meta = MojangMetaClient::new();
            let res = meta.fetch_manifest(&net).await.map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::ManifestLoaded(res));
        });
    }

    pub fn scan_java_installations(&self) {
        let paths = self.paths.clone();
        let tx = self.tx.clone();
        self.rt.spawn_blocking(move || {
            let found = detect_installations(&paths);
            let _ = tx.send(BgEvent::JavaScanned(found));
        });
    }

    pub fn install_java_runtime(&self, major: u32, max_concurrency: usize) {
        let net = self.net.clone();
        let paths = self.paths.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let tx_prog = tx.clone();
            let res = ensure_java_runtime(
                &net,
                &paths,
                major,
                component_for_java_major(major),
                max_concurrency,
                move |progress| {
                    let _ = tx_prog.send(BgEvent::JavaProvisionProgress { major, progress });
                },
            )
            .await
            .map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::JavaProvisioned { major, result: res });
            // Re-scan installed JVMs after installation.
            let rescanned = detect_installations(&paths);
            let _ = tx.send(BgEvent::JavaScanned(rescanned));
        });
    }

    pub fn start_microsoft_device_code_login(&self, client_id_override: Option<String>) {
        let http = self.net.raw_client().clone();
        let accounts = self.accounts.clone();
        let tx = self.tx.clone();

        self.rt.spawn(async move {
            let client_id = match resolve_msa_client_id(client_id_override.as_deref()) {
                Ok(id) => id,
                Err(err) => {
                    let _ = tx.send(BgEvent::DeviceCodeStarted(Err(err.to_string())));
                    return;
                }
            };

            let prompt = match start_device_code(&http, &client_id).await {
                Ok(prompt) => {
                    let _ = tx.send(BgEvent::DeviceCodeStarted(Ok(prompt.clone())));
                    prompt
                }
                Err(err) => {
                    let _ = tx.send(BgEvent::DeviceCodeStarted(Err(err.to_string())));
                    return;
                }
            };

            let msa_tokens = match poll_device_code(&http, &client_id, &prompt).await {
                Ok(tokens) => tokens,
                Err(err) => {
                    let _ = tx.send(BgEvent::MsaLoginCompleted(Err(err.to_string())));
                    return;
                }
            };

            let completed = match complete_minecraft_auth(&http, &msa_tokens.access_token).await {
                Ok(c) => c,
                Err(err) => {
                    let _ = tx.send(BgEvent::MsaLoginCompleted(Err(err.to_string())));
                    return;
                }
            };

            let saved = accounts
                .save_microsoft_account(&completed, msa_tokens.refresh_token.as_deref())
                .map_err(|e| e.to_string());
            let _ = tx.send(BgEvent::MsaLoginCompleted(saved));
        });
    }

    pub fn launch_instance(&self, instance: InstanceRecord, config: LauncherConfig) {
        let net = self.net.clone();
        let paths = self.paths.clone();
        let accounts = self.accounts.clone();
        let tx = self.tx.clone();
        let running = self.running.clone();
        let inst_id = instance.id.clone();

        self.rt.spawn(async move {
            let auth = match accounts
                .resolve_launch_auth(net.raw_client(), config.custom_msa_client_id.as_deref(), None)
                .await
            {
                Ok(auth) => auth,
                Err(err) => {
                    let _ = tx.send(BgEvent::InstanceLaunchFailed {
                        instance_id: inst_id,
                        error: err.to_string(),
                    });
                    return;
                }
            };

            let cfg = PrepareConfig {
                instance,
                paths,
                min_memory_mb: config.default_min_memory_mb,
                max_memory_mb: config.default_max_memory_mb,
                jvm_preset: JvmPreset::GenerationalZgc,
                max_concurrency: usize::from(config.max_concurrent_downloads.max(1)),
                custom_java_path: None,
                quick_play_singleplayer: None,
                quick_play_multiplayer: None,
            };

            let tx_stage = tx.clone();
            let id_stage = inst_id.clone();
            let tx_prog = tx.clone();
            let id_prog = inst_id.clone();

            let prepared = match prepare_vanilla_instance(
                &net,
                &cfg,
                move |stage| {
                    let _ = tx_stage
                        .send(BgEvent::InstanceStage { instance_id: id_stage.clone(), stage });
                },
                move |progress| {
                    let _ = tx_prog.send(BgEvent::InstanceDownloadProgress {
                        instance_id: id_prog.clone(),
                        progress,
                    });
                },
            )
            .await
            {
                Ok(p) => p,
                Err(err) => {
                    let _ = tx.send(BgEvent::InstanceLaunchFailed {
                        instance_id: inst_id,
                        error: err.to_string(),
                    });
                    return;
                }
            };

            let (ev_tx, mut ev_rx) = tokio::sync::mpsc::unbounded_channel();
            let handle = match spawn_prepared_instance(prepared, auth, ev_tx) {
                Ok(handle) => handle,
                Err(err) => {
                    let _ = tx.send(BgEvent::InstanceLaunchFailed {
                        instance_id: inst_id,
                        error: err.to_string(),
                    });
                    return;
                }
            };

            if let Ok(mut map) = running.lock() {
                map.insert(inst_id.clone(), handle);
            }

            while let Some(ev) = ev_rx.recv().await {
                match ev {
                    LaunchEvent::StageChanged(stage) => {
                        let _ =
                            tx.send(BgEvent::InstanceStage { instance_id: inst_id.clone(), stage });
                    }
                    LaunchEvent::DownloadProgress(progress) => {
                        let _ = tx.send(BgEvent::InstanceDownloadProgress {
                            instance_id: inst_id.clone(),
                            progress,
                        });
                    }
                    LaunchEvent::Started { pid, command_preview } => {
                        let _ = tx.send(BgEvent::InstanceStarted {
                            instance_id: inst_id.clone(),
                            pid,
                            command_preview,
                        });
                    }
                    LaunchEvent::LogLine { stream, line } => {
                        let _ = tx.send(BgEvent::InstanceLogLine {
                            instance_id: inst_id.clone(),
                            stream,
                            line,
                        });
                    }
                    LaunchEvent::Exited {
                        exit_code,
                        started_at,
                        ended_at,
                        duration_secs,
                        crash_hint,
                    } => {
                        if let Ok(mut map) = running.lock() {
                            map.remove(&inst_id);
                        }
                        let _ = tx.send(BgEvent::InstanceExited {
                            instance_id: inst_id.clone(),
                            exit_code,
                            started_at,
                            ended_at,
                            duration_secs,
                            crash_hint,
                        });
                    }
                }
            }
        });
    }

    pub fn kill_instance(&self, instance_id: &str) {
        if let Ok(mut map) = self.running.lock()
            && let Some(mut handle) = map.remove(instance_id)
        {
            info!(instance_id, "sending kill signal to running instance");
            handle.kill();
        }
    }
}
