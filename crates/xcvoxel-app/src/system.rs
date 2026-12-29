//! Minecraft's version list, Java and signing in.

use std::path::PathBuf;

use xcvoxel_auth::{
    AccountRecord, BrowserCallbackPage, DeviceCodePrompt, complete_minecraft_auth, msa_client_id,
    poll_device_code, start_browser_auth, start_device_code,
};
use xcvoxel_core::GameOptions;
use xcvoxel_instance::settings::split_command_line;
use xcvoxel_java::{
    JavaInstallation, arch_for_java, component_for_java_major, detect_installations,
    ensure_java_runtime, probe_java_executable,
};
use xcvoxel_launch::jvm::build_gc_flags;
use xcvoxel_meta::{MojangMetaClient, VersionManifestV2};
use xcvoxel_net::DownloadProgress;

use crate::error::{AppError, AppResult, blocking};
use crate::launcher::Launcher;

impl Launcher {
    /// Every Minecraft version, newest first. Works offline once it was loaded.
    pub async fn minecraft_versions(&self) -> AppResult<VersionManifestV2> {
        Ok(MojangMetaClient::new().fetch_manifest(self.net()).await?)
    }

    pub async fn java_installations(&self) -> AppResult<Vec<JavaInstallation>> {
        let launcher = self.clone();
        blocking(move || Ok(detect_installations(launcher.paths()))).await
    }

    pub async fn install_java<P>(&self, major: u32, on_progress: P) -> AppResult<JavaInstallation>
    where
        P: Fn(DownloadProgress) + Send + Sync + Clone + 'static,
    {
        let component = component_for_java_major(major);
        let concurrency = self.concurrency();
        let java = ensure_java_runtime(
            self.net(),
            self.paths(),
            major,
            component,
            arch_for_java(major),
            concurrency,
            on_progress,
        );
        Ok(java.await?)
    }

    /// Memory other programs do not use, if the system tells.
    pub fn free_memory_mb(&self) -> Option<u64> {
        xcvoxel_launch::free_memory_mb()
    }

    /// Try to start Java with the given options, without a game. Returns what it says.
    pub async fn test_java(&self, java: PathBuf, options: &GameOptions) -> AppResult<String> {
        let major = {
            let java = java.clone();
            blocking(move || Ok(probe_java_executable(&java, false).map(|found| found.major)))
        };
        let major = major.await?.ok_or_else(|| AppError::Other(java.display().to_string()))?;
        let arguments = &options.arguments;
        let mut command = tokio::process::Command::new(&java);
        command
            .args(build_gc_flags(arguments.preset, major, &options.memory))
            .args(split_command_line(&arguments.java))
            .arg("-version")
            .kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let output = command.output().await.map_err(AppError::io(&java))?;
        let said = [output.stdout, output.stderr].concat();
        let said = String::from_utf8_lossy(&said).trim().to_string();
        if output.status.success() { Ok(said) } else { Err(AppError::Other(said)) }
    }

    /// Sign in with Microsoft via device code. `on_code` gets the code the user enters on
    /// Microsoft's page.
    pub async fn sign_in(
        &self,
        on_code: impl FnOnce(DeviceCodePrompt) + Send,
    ) -> AppResult<AccountRecord> {
        let http = self.net().raw_client();
        let client_id = msa_client_id();
        let prompt = start_device_code(&http, client_id).await?;
        on_code(prompt.clone());
        let tokens = poll_device_code(&http, client_id, &prompt).await?;
        let account = complete_minecraft_auth(&http, &tokens.access_token).await?;
        let refresh_token = tokens.refresh_token.as_deref();
        Ok(self.accounts().save_microsoft_account(&account, refresh_token)?)
    }

    /// Sign in with Microsoft directly in the system browser via RFC 8252 OAuth2 PKCE on
    /// `http://localhost:<port>`. `on_url` receives the authorization URL to open in the browser.
    pub async fn sign_in_browser(
        &self,
        page: BrowserCallbackPage,
        on_url: impl FnOnce(String) + Send,
    ) -> AppResult<AccountRecord> {
        let http = self.net().raw_client();
        let client_id = msa_client_id();
        let listener = start_browser_auth(client_id).await?;
        on_url(listener.authorize_url().to_string());
        let tokens = listener.complete(&http, client_id, &page).await?;
        let account = complete_minecraft_auth(&http, &tokens.access_token).await?;
        let refresh_token = tokens.refresh_token.as_deref();
        Ok(self.accounts().save_microsoft_account(&account, refresh_token)?)
    }
}
