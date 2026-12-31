use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use uuid::Uuid;
use xcvoxel_core::{unix_now, write_file_atomic};

use crate::error::{AuthError, AuthResult};
use crate::msa::{
    CompletedMinecraftAuth, complete_minecraft_auth, msa_client_id, refresh_msa_token,
};
use crate::vault::{OsKeyringVault, SecretVault};

/// Public metadata of a Microsoft account that owns the game, persisted in `accounts.json`.
///
/// Never contains OAuth refresh tokens or Minecraft access tokens — all secrets live
/// exclusively inside the OS Keyring via [`SecretVault`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountRecord {
    pub id: String,
    pub username: String,
    pub uuid: String,
    pub active: bool,
    pub skin_url: Option<String>,
    pub expires_at: Option<i64>,
    pub created_at: i64,
}

/// Ephemeral launch credentials passed directly to the Minecraft JVM process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchAuth {
    pub username: String,
    pub uuid: String,
    pub access_token: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct AccountsFile {
    #[serde(default = "schema_v1")]
    schema_version: u32,
    #[serde(default)]
    accounts: Vec<AccountRecord>,
}

fn schema_v1() -> u32 {
    1
}

/// Manages user accounts across `accounts.json` (public metadata) and `SecretVault` (OS Keyring).
#[derive(Clone)]
pub struct AccountManager {
    accounts_path: PathBuf,
    vault: Arc<dyn SecretVault>,
}

impl AccountManager {
    pub fn new(accounts_path: PathBuf) -> Self {
        Self::with_vault(accounts_path, Arc::new(OsKeyringVault::new()))
    }

    pub fn with_vault(accounts_path: PathBuf, vault: Arc<dyn SecretVault>) -> Self {
        Self { accounts_path, vault }
    }

    pub fn accounts_path(&self) -> &Path {
        &self.accounts_path
    }

    pub fn list_accounts(&self) -> AuthResult<Vec<AccountRecord>> {
        if !self.accounts_path.exists() {
            return Ok(Vec::new());
        }
        let raw = fs::read_to_string(&self.accounts_path).map_err(|source| {
            xcvoxel_core::CoreError::Io { path: self.accounts_path.clone(), source }
        })?;
        let mut parsed: AccountsFile = serde_json::from_str(&raw)?;
        // Before the first release, there also were accounts without a sign-in.
        parsed.accounts.retain(|account| account.expires_at.is_some());
        Ok(parsed.accounts)
    }

    pub fn active_account(&self) -> AuthResult<Option<AccountRecord>> {
        let accounts = self.list_accounts()?;
        Ok(accounts.iter().find(|a| a.active).cloned().or_else(|| accounts.into_iter().next()))
    }

    /// Persist a completed Microsoft account into `accounts.json` and store its secrets
    /// exclusively inside the OS Keyring.
    pub fn save_microsoft_account(
        &self,
        auth: &CompletedMinecraftAuth,
        msa_refresh_token: Option<&str>,
    ) -> AuthResult<AccountRecord> {
        let mut accounts = self.list_accounts()?;
        for acc in &mut accounts {
            acc.active = false;
        }

        let now = unix_now();
        let expires_at = Some(now + auth.mc_expires_in.max(60));

        let record = if let Some(existing) = accounts.iter_mut().find(|a| a.uuid == auth.uuid) {
            existing.username = auth.username.clone();
            existing.active = true;
            existing.skin_url = auth.skin_url.clone();
            existing.expires_at = expires_at;
            existing.clone()
        } else {
            let rec = AccountRecord {
                id: Uuid::new_v4().to_string(),
                username: auth.username.clone(),
                uuid: auth.uuid.clone(),
                active: true,
                skin_url: auth.skin_url.clone(),
                expires_at,
                created_at: now,
            };
            accounts.push(rec.clone());
            rec
        };

        self.vault.set_secret(&mc_access_key(&record.id), &auth.mc_access_token)?;
        if let Some(refresh) = msa_refresh_token {
            self.vault.set_secret(&msa_refresh_key(&record.id), refresh)?;
        }

        self.save_accounts(&accounts)?;
        Ok(record)
    }

    /// Save what renewing a sign-in gave. Which account is active stays as it is, and one that was
    /// removed meanwhile does not come back.
    fn save_renewed(&self, account_id: &str, auth: &CompletedMinecraftAuth) -> AuthResult<()> {
        let mut accounts = self.list_accounts()?;
        let account = accounts.iter_mut().find(|account| account.id == account_id);
        let account = account.ok_or_else(|| AuthError::AccountNotFound(account_id.to_string()))?;
        account.username.clone_from(&auth.username);
        account.skin_url.clone_from(&auth.skin_url);
        account.expires_at = Some(unix_now() + auth.mc_expires_in.max(60));
        self.vault.set_secret(&mc_access_key(account_id), &auth.mc_access_token)?;
        self.save_accounts(&accounts)
    }

    pub fn set_active_account(&self, account_id: &str) -> AuthResult<AccountRecord> {
        let mut accounts = self.list_accounts()?;
        let mut selected = None;
        for acc in &mut accounts {
            if acc.id == account_id {
                acc.active = true;
                selected = Some(acc.clone());
            } else {
                acc.active = false;
            }
        }
        let chosen = selected.ok_or_else(|| AuthError::AccountNotFound(account_id.to_string()))?;
        self.save_accounts(&accounts)?;
        Ok(chosen)
    }

    /// Remember what a player wears.
    pub fn set_skin_url(&self, account_id: &str, url: Option<&str>) -> AuthResult<()> {
        let mut accounts = self.list_accounts()?;
        let account = accounts.iter_mut().find(|account| account.id == account_id);
        let account = account.ok_or_else(|| AuthError::AccountNotFound(account_id.to_string()))?;
        if account.skin_url.as_deref() == url {
            return Ok(());
        }
        account.skin_url = url.map(str::to_string);
        self.save_accounts(&accounts)
    }

    pub fn remove_account(&self, account_id: &str) -> AuthResult<()> {
        let mut accounts = self.list_accounts()?;
        let before = accounts.len();
        accounts.retain(|a| a.id != account_id);
        if accounts.len() == before {
            return Err(AuthError::AccountNotFound(account_id.to_string()));
        }
        if !accounts.iter().any(|a| a.active)
            && let Some(first) = accounts.first_mut()
        {
            first.active = true;
        }
        let _ = self.vault.delete_secret(&mc_access_key(account_id));
        let _ = self.vault.delete_secret(&msa_refresh_key(account_id));
        self.save_accounts(&accounts)?;
        Ok(())
    }

    /// Resolve valid launch credentials for the active (or specified) account, silently
    /// refreshing expired Microsoft tokens via the OS Keyring refresh token.
    pub async fn resolve_launch_auth(
        &self,
        http: &reqwest::Client,
        account_id: Option<&str>,
    ) -> AuthResult<LaunchAuth> {
        let account = match account_id {
            Some(id) => self.account(id)?,
            None => self.active_account()?.ok_or(AuthError::NoActiveAccount)?,
        };
        if let Some(auth) = self.still_valid(&account)? {
            return Ok(auth);
        }
        // Microsoft hands out a new refresh token each time, so only one program renews at once.
        // The others find its result.
        let _lock = self.lock_renewal().await;
        let account = self.account(&account.id)?;
        if let Some(auth) = self.still_valid(&account)? {
            return Ok(auth);
        }

        let refresh = self
            .vault
            .get_secret(&msa_refresh_key(&account.id))?
            .ok_or(AuthError::ReauthRequired)?;
        let renew = async {
            let msa = refresh_msa_token(http, msa_client_id(), &refresh).await?;
            // Saved before anything else can fail, but not for an account that was removed.
            self.account(&account.id)?;
            if let Some(refresh) = &msa.refresh_token {
                self.vault.set_secret(&msa_refresh_key(&account.id), refresh)?;
            }
            complete_minecraft_auth(http, &msa.access_token).await
        };
        let completed = match renew.await {
            Ok(completed) => completed,
            // The old sign-in is enough for singleplayer.
            Err(err) if err.is_outage() => {
                let token = self.vault.get_secret(&mc_access_key(&account.id))?;
                return Ok(LaunchAuth {
                    username: account.username,
                    uuid: account.uuid,
                    access_token: token.unwrap_or_else(|| "0".to_string()),
                });
            }
            Err(err) => return Err(err),
        };
        self.save_renewed(&account.id, &completed)?;

        Ok(LaunchAuth {
            username: completed.username,
            uuid: completed.uuid,
            access_token: completed.mc_access_token,
        })
    }

    fn account(&self, id: &str) -> AuthResult<AccountRecord> {
        let account = self.list_accounts()?.into_iter().find(|account| account.id == id);
        account.ok_or_else(|| AuthError::AccountNotFound(id.to_string()))
    }

    /// The saved sign-in, unless it is about to expire.
    fn still_valid(&self, account: &AccountRecord) -> AuthResult<Option<LaunchAuth>> {
        if account.expires_at.is_none_or(|at| at <= unix_now() + 120) {
            return Ok(None);
        }
        let token = self.vault.get_secret(&mc_access_key(&account.id))?;
        Ok(token.map(|access_token| LaunchAuth {
            username: account.username.clone(),
            uuid: account.uuid.clone(),
            access_token,
        }))
    }

    /// Wait until no other program renews a sign-in. `None` on drives without locks.
    async fn lock_renewal(&self) -> Option<File> {
        let path = self.accounts_path.with_extension("lock");
        let lock = move || {
            let file = File::options().write(true).create(true).truncate(false).open(path).ok()?;
            file.lock().ok()?;
            Some(file)
        };
        tokio::task::spawn_blocking(lock).await.ok().flatten()
    }

    fn save_accounts(&self, accounts: &[AccountRecord]) -> AuthResult<()> {
        let payload = AccountsFile { schema_version: 1, accounts: accounts.to_vec() };
        let json = serde_json::to_vec_pretty(&payload)?;
        write_file_atomic(&self.accounts_path, &json)?;
        Ok(())
    }
}

fn mc_access_key(account_id: &str) -> String {
    format!("mc_access:{account_id}")
}

fn msa_refresh_key(account_id: &str) -> String {
    format!("msa_refresh:{account_id}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::MemoryVault;
    use tempfile::TempDir;

    #[test]
    fn never_writes_tokens_to_accounts_json() {
        let tmp = TempDir::new().expect("temp dir");
        let path = tmp.path().join("accounts.json");
        let vault = Arc::new(MemoryVault::default());
        let mgr = AccountManager::with_vault(path.clone(), vault.clone());

        let msa_auth = CompletedMinecraftAuth {
            username: "XCraftTM".into(),
            uuid: "12345678-1234-1234-1234-123456789abc".into(),
            mc_access_token: "SUPER_SECRET_MC_TOKEN".into(),
            mc_expires_in: 86400,
            skin_url: None,
        };
        let saved = mgr
            .save_microsoft_account(&msa_auth, Some("SUPER_SECRET_REFRESH_TOKEN"))
            .expect("save msa account");

        let raw_json = fs::read_to_string(&path).expect("read accounts.json");
        assert!(!raw_json.contains("SUPER_SECRET_MC_TOKEN"));
        assert!(!raw_json.contains("SUPER_SECRET_REFRESH_TOKEN"));
        assert!(raw_json.contains("XCraftTM"));

        assert_eq!(
            vault.get_secret(&mc_access_key(&saved.id)).unwrap().as_deref(),
            Some("SUPER_SECRET_MC_TOKEN")
        );
        assert_eq!(
            vault.get_secret(&msa_refresh_key(&saved.id)).unwrap().as_deref(),
            Some("SUPER_SECRET_REFRESH_TOKEN")
        );

        // Removing the account deletes keyring secrets too.
        mgr.remove_account(&saved.id).expect("remove account");
        assert_eq!(vault.get_secret(&mc_access_key(&saved.id)).unwrap(), None);
        assert_eq!(vault.get_secret(&msa_refresh_key(&saved.id)).unwrap(), None);
    }

    #[tokio::test]
    async fn an_expired_sign_in_is_enough_without_the_internet() {
        let tmp = TempDir::new().expect("temp dir");
        let vault = Arc::new(MemoryVault::default());
        let accounts = AccountManager::with_vault(tmp.path().join("accounts.json"), vault);
        let expired = player("Steve", "12345678-1234-1234-1234-123456789abc", "old", -10);
        accounts.save_microsoft_account(&expired, Some("refresh")).expect("save");
        let nowhere = reqwest::Proxy::all("http://127.0.0.1:9").expect("proxy");
        let http = reqwest::Client::builder().proxy(nowhere).build().expect("client");
        let auth = accounts.resolve_launch_auth(&http, None).await.expect("auth");
        assert_eq!((auth.username.as_str(), auth.access_token.as_str()), ("Steve", "old"));
    }

    fn player(name: &str, uuid: &str, token: &str, expires_in: i64) -> CompletedMinecraftAuth {
        CompletedMinecraftAuth {
            username: name.into(),
            uuid: uuid.into(),
            mc_access_token: token.into(),
            mc_expires_in: expires_in,
            skin_url: None,
        }
    }

    #[test]
    fn renewing_a_sign_in_leaves_the_active_account_alone() {
        let tmp = TempDir::new().expect("temp dir");
        let vault = Arc::new(MemoryVault::default());
        let accounts = AccountManager::with_vault(tmp.path().join("accounts.json"), vault.clone());
        let other = accounts.save_microsoft_account(&player("Alex", "1", "a", 0), Some("r"));
        let other = other.expect("save");
        let active = accounts.save_microsoft_account(&player("Steve", "2", "b", 0), None);
        let active = active.expect("save");

        let renewed = player("Alexandra", "1", "new", 86400);
        accounts.save_renewed(&other.id, &renewed).expect("renew");
        assert_eq!(accounts.active_account().unwrap().unwrap().id, active.id);
        let saved = accounts.account(&other.id).expect("still there");
        assert_eq!((saved.username.as_str(), saved.active), ("Alexandra", false));
        let auth = accounts.still_valid(&saved).expect("read").expect("valid");
        assert_eq!(auth.access_token, "new");
        assert!(accounts.still_valid(&active).expect("read").is_none());

        accounts.remove_account(&other.id).expect("remove");
        let gone = accounts.save_renewed(&other.id, &renewed);
        assert!(matches!(gone, Err(AuthError::AccountNotFound(_))));
        assert_eq!(accounts.list_accounts().unwrap().len(), 1);
        assert_eq!(vault.get_secret(&mc_access_key(&other.id)).unwrap(), None);
    }

    #[tokio::test]
    async fn only_one_program_renews_a_sign_in() {
        let tmp = TempDir::new().expect("temp dir");
        let vault = Arc::new(MemoryVault::default());
        let open = || AccountManager::with_vault(tmp.path().join("accounts.json"), vault.clone());
        let (window, assistant) = (open(), open());
        // Without a refresh token, asking Microsoft is not possible.
        let account = window.save_microsoft_account(&player("Alex", "1", "old", 0), None);
        let account = account.expect("save");

        let lock = window.lock_renewal().await.expect("lock");
        let http = reqwest::Client::new();
        let waiting = assistant.resolve_launch_auth(&http, None);
        let renewing = async {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            window.save_renewed(&account.id, &player("Alex", "1", "new", 86400)).expect("renew");
            drop(lock);
        };
        let (auth, ()) = tokio::join!(waiting, renewing);
        assert_eq!(auth.expect("renewed by the window").access_token, "new");
    }

    #[test]
    fn switches_between_accounts_and_forgets_those_without_a_sign_in() {
        let tmp = TempDir::new().expect("temp dir");
        let path = tmp.path().join("accounts.json");
        let old = r#"{ "accounts": [{ "id": "x", "kind": { "type": "offline" }, "username": "Alex",
            "uuid": "", "active": true, "skin_url": null, "expires_at": null, "created_at": 0 }] }"#;
        fs::write(&path, old).expect("write");
        let mgr = AccountManager::with_vault(path, Arc::new(MemoryVault::default()));
        assert_eq!(mgr.active_account().expect("read"), None);

        let sign_in = |name: &str, uuid: &str| {
            let auth = player(name, uuid, "token", 86400);
            mgr.save_microsoft_account(&auth, None).expect("save")
        };
        let (one, two) = (sign_in("PlayerOne", "1"), sign_in("PlayerTwo", "2"));
        assert_eq!(mgr.active_account().unwrap().unwrap().id, two.id);
        mgr.set_active_account(&one.id).unwrap();
        assert_eq!(mgr.active_account().unwrap().unwrap().username, "PlayerOne");
        assert_eq!(mgr.list_accounts().unwrap().len(), 2);
    }
}
