use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use uuid::Uuid;
use xcvoxel_core::{unix_now, write_file_atomic};

use crate::error::{AuthError, AuthResult};
use crate::msa::{
    CompletedMinecraftAuth, complete_minecraft_auth, refresh_msa_token, resolve_msa_client_id,
};
use crate::offline::{offline_launch_auth, offline_uuid};
use crate::vault::{OsKeyringVault, SecretVault};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AccountKind {
    Microsoft,
    Offline,
    AuthlibInjector { api_url: String },
}

/// Public account metadata persisted in `accounts.json`.
///
/// Never contains OAuth refresh tokens or Minecraft access tokens — all secrets live
/// exclusively inside the OS Keyring via [`SecretVault`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountRecord {
    pub id: String,
    pub kind: AccountKind,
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
    pub user_type: String,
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
        let parsed: AccountsFile = serde_json::from_str(&raw)?;
        Ok(parsed.accounts)
    }

    pub fn active_account(&self) -> AuthResult<Option<AccountRecord>> {
        let accounts = self.list_accounts()?;
        Ok(accounts.iter().find(|a| a.active).cloned().or_else(|| accounts.into_iter().next()))
    }

    pub fn add_offline_account(&self, username: &str) -> AuthResult<AccountRecord> {
        let clean = username.trim();
        if clean.is_empty() || clean.len() > 16 {
            return Err(AuthError::InvalidUsername(username.to_string()));
        }

        let mut accounts = self.list_accounts()?;
        for acc in &mut accounts {
            acc.active = false;
        }

        let uuid = offline_uuid(clean).hyphenated().to_string();
        if let Some(existing) = accounts
            .iter_mut()
            .find(|a| a.kind == AccountKind::Offline && a.username.eq_ignore_ascii_case(clean))
        {
            existing.username = clean.to_string();
            existing.uuid = uuid;
            existing.active = true;
            let updated = existing.clone();
            self.save_accounts(&accounts)?;
            return Ok(updated);
        }

        let record = AccountRecord {
            id: Uuid::new_v4().to_string(),
            kind: AccountKind::Offline,
            username: clean.to_string(),
            uuid,
            active: true,
            skin_url: None,
            expires_at: None,
            created_at: unix_now(),
        };
        accounts.push(record.clone());
        self.save_accounts(&accounts)?;
        Ok(record)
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

        let record = if let Some(existing) =
            accounts.iter_mut().find(|a| a.kind == AccountKind::Microsoft && a.uuid == auth.uuid)
        {
            existing.username = auth.username.clone();
            existing.active = true;
            existing.skin_url = auth.skin_url.clone();
            existing.expires_at = expires_at;
            existing.clone()
        } else {
            let rec = AccountRecord {
                id: Uuid::new_v4().to_string(),
                kind: AccountKind::Microsoft,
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
        msa_client_id_override: Option<&str>,
        account_id: Option<&str>,
    ) -> AuthResult<LaunchAuth> {
        let account = match account_id {
            Some(id) => self
                .list_accounts()?
                .into_iter()
                .find(|a| a.id == id)
                .ok_or_else(|| AuthError::AccountNotFound(id.to_string()))?,
            None => self.active_account()?.ok_or(AuthError::NoActiveAccount)?,
        };

        match &account.kind {
            AccountKind::Offline => offline_launch_auth(&account.username),
            AccountKind::Microsoft => {
                let now = unix_now();
                let still_valid = account.expires_at.is_some_and(|exp| exp > now + 120);
                if still_valid
                    && let Some(token) = self.vault.get_secret(&mc_access_key(&account.id))?
                {
                    return Ok(LaunchAuth {
                        username: account.username,
                        uuid: account.uuid,
                        access_token: token,
                        user_type: "msa".to_string(),
                    });
                }

                let refresh = self
                    .vault
                    .get_secret(&msa_refresh_key(&account.id))?
                    .ok_or(AuthError::ReauthRequired)?;
                let client_id = resolve_msa_client_id(msa_client_id_override);
                let renew = async {
                    let msa = refresh_msa_token(http, &client_id, &refresh).await?;
                    let completed = complete_minecraft_auth(http, &msa.access_token).await?;
                    AuthResult::Ok((msa, completed))
                };
                let (msa, completed) = match renew.await {
                    Ok(renewed) => renewed,
                    // Without the internet, the old sign-in is enough for singleplayer.
                    Err(AuthError::Http(err)) if err.is_connect() || err.is_timeout() => {
                        let token = self.vault.get_secret(&mc_access_key(&account.id))?;
                        return Ok(LaunchAuth {
                            username: account.username,
                            uuid: account.uuid,
                            access_token: token.unwrap_or_else(|| "0".to_string()),
                            user_type: "msa".to_string(),
                        });
                    }
                    Err(err) => return Err(err),
                };
                self.save_microsoft_account(
                    &completed,
                    msa.refresh_token.as_deref().or(Some(refresh.as_str())),
                )?;

                Ok(LaunchAuth {
                    username: completed.username,
                    uuid: completed.uuid,
                    access_token: completed.mc_access_token,
                    user_type: "msa".to_string(),
                })
            }
            AccountKind::AuthlibInjector { .. } => {
                let token = self
                    .vault
                    .get_secret(&mc_access_key(&account.id))?
                    .ok_or(AuthError::ReauthRequired)?;
                Ok(LaunchAuth {
                    username: account.username,
                    uuid: account.uuid,
                    access_token: token,
                    user_type: "mojang".to_string(),
                })
            }
        }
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
        let expired = CompletedMinecraftAuth {
            username: "Steve".into(),
            uuid: "12345678-1234-1234-1234-123456789abc".into(),
            mc_access_token: "old".into(),
            mc_expires_in: -10,
            skin_url: None,
        };
        accounts.save_microsoft_account(&expired, Some("refresh")).expect("save");
        let nowhere = reqwest::Proxy::all("http://127.0.0.1:9").expect("proxy");
        let http = reqwest::Client::builder().proxy(nowhere).build().expect("client");
        let auth = accounts.resolve_launch_auth(&http, None, None).await.expect("auth");
        assert_eq!((auth.username.as_str(), auth.access_token.as_str()), ("Steve", "old"));
    }

    #[test]
    fn offline_account_crud_and_active_switching() {
        let tmp = TempDir::new().expect("temp dir");
        let mgr = AccountManager::with_vault(
            tmp.path().join("accounts.json"),
            Arc::new(MemoryVault::default()),
        );

        let a = mgr.add_offline_account("PlayerOne").unwrap();
        let b = mgr.add_offline_account("PlayerTwo").unwrap();
        assert_eq!(mgr.active_account().unwrap().unwrap().id, b.id);

        mgr.set_active_account(&a.id).unwrap();
        assert_eq!(mgr.active_account().unwrap().unwrap().username, "PlayerOne");
    }
}
