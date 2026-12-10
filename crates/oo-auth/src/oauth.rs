use std::collections::HashMap;
use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use oo_domain::AccountProvider;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex as AsyncMutex;
use url::Url;

use crate::error::{AuthError, Result};
use crate::pkce::PkcePair;
use crate::secret_store::SecretStore;

/// Refresh access tokens proactively when within 5 minutes of expiry.
pub const DEFAULT_REFRESH_SKEW_SECS: i64 = 300;

/// OAuth 2.0 endpoint & client configuration for Microsoft or Google.
#[derive(Clone, Serialize, Deserialize)]
pub struct OAuthProviderConfig {
    pub provider: AccountProvider,
    pub client_id: String,
    /// Optional client secret (Google desktop OAuth apps may supply one; Microsoft public
    /// desktop PKCE apps leave this `None`).
    #[serde(default)]
    pub client_secret: Option<String>,
    pub authorize_url: String,
    pub token_url: String,
    pub scopes: Vec<String>,
    /// Optional extra authorization query parameters (e.g. `access_type=offline`, `prompt=consent`).
    #[serde(default)]
    pub extra_auth_params: Vec<(String, String)>,
}

impl fmt::Debug for OAuthProviderConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthProviderConfig")
            .field("provider", &self.provider)
            .field("client_id", &self.client_id)
            .field(
                "client_secret",
                &self.client_secret.as_ref().map(|_| "[REDACTED]"),
            )
            .field("authorize_url", &self.authorize_url)
            .field("token_url", &self.token_url)
            .field("scopes", &self.scopes)
            .finish()
    }
}

impl OAuthProviderConfig {
    /// Standard Microsoft Entra / Outlook.com / Hotmail OAuth 2.0 PKCE configuration.
    pub fn microsoft_default(client_id: impl Into<String>, tenant: Option<&str>) -> Self {
        let tenant = tenant.unwrap_or("consumers");
        Self {
            provider: AccountProvider::Microsoft,
            client_id: client_id.into(),
            client_secret: None,
            authorize_url: format!(
                "https://login.microsoftonline.com/{tenant}/oauth2/v2.0/authorize"
            ),
            token_url: format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0/token"),
            scopes: vec![
                "offline_access".into(),
                "User.Read".into(),
                "Mail.ReadWrite".into(),
                "Mail.Send".into(),
                "Calendars.ReadWrite".into(),
                "Contacts.ReadWrite".into(),
            ],
            extra_auth_params: vec![("prompt".into(), "select_account".into())],
        }
    }

    /// Standard Google / Gmail desktop OAuth 2.0 PKCE configuration.
    pub fn google_default(
        client_id: impl Into<String>,
        client_secret: Option<String>,
    ) -> Self {
        Self {
            provider: AccountProvider::Google,
            client_id: client_id.into(),
            client_secret,
            authorize_url: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            token_url: "https://oauth2.googleapis.com/token".into(),
            scopes: vec![
                "openid".into(),
                "email".into(),
                "profile".into(),
                "https://mail.google.com/".into(),
            ],
            extra_auth_params: vec![
                ("access_type".into(), "offline".into()),
                ("prompt".into(), "consent".into()),
            ],
        }
    }

    /// Builds the browser authorization URL with PKCE `S256` challenge and CSRF `state`.
    pub fn build_authorize_url(
        &self,
        redirect_uri: &str,
        pkce: &PkcePair,
        state: &str,
        login_hint: Option<&str>,
    ) -> Result<String> {
        if self.client_id.trim().is_empty() {
            return Err(AuthError::InvalidConfig("client_id is empty".into()));
        }
        let mut url = Url::parse(&self.authorize_url)
            .map_err(|e| AuthError::InvalidConfig(format!("invalid authorize_url: {e}")))?;
        let scope_str = self.scopes.join(" ");
        {
            let mut qp = url.query_pairs_mut();
            qp.append_pair("client_id", self.client_id.trim());
            qp.append_pair("response_type", "code");
            qp.append_pair("redirect_uri", redirect_uri);
            qp.append_pair("scope", &scope_str);
            qp.append_pair("state", state);
            qp.append_pair("code_challenge", &pkce.challenge);
            qp.append_pair("code_challenge_method", pkce.method());
            if let Some(hint) = login_hint.filter(|h| !h.trim().is_empty()) {
                qp.append_pair("login_hint", hint.trim());
            }
            for (k, v) in &self.extra_auth_params {
                qp.append_pair(k, v);
            }
        }
        Ok(url.to_string())
    }
}

/// Optional `openoutlook-oauth.json` config file shape (matches `docs/accounts-setup.md`).
/// Accepts both snake_case (`microsoft_client_id`) and camelCase (`microsoftClientId`) keys.
#[derive(Clone, Default, Deserialize)]
pub struct OAuthAppConfigFile {
    #[serde(default, alias = "microsoftClientId")]
    pub microsoft_client_id: Option<String>,
    #[serde(default, alias = "microsoftTenant")]
    pub microsoft_tenant: Option<String>,
    #[serde(default, alias = "googleClientId")]
    pub google_client_id: Option<String>,
    #[serde(default, alias = "googleClientSecret")]
    pub google_client_secret: Option<String>,
}

impl fmt::Debug for OAuthAppConfigFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthAppConfigFile")
            .field("microsoft_client_id", &self.microsoft_client_id)
            .field("microsoft_tenant", &self.microsoft_tenant)
            .field("google_client_id", &self.google_client_id)
            .field(
                "google_client_secret",
                &self.google_client_secret.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

impl OAuthAppConfigFile {
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)?;
        Self::from_json_str(&text)
    }

    pub fn from_json_str(text: &str) -> Result<Self> {
        Ok(serde_json::from_str(text)?)
    }

    pub fn microsoft_config(&self) -> Result<OAuthProviderConfig> {
        let client_id = self
            .microsoft_client_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| AuthError::InvalidConfig("microsoft_client_id not configured".into()))?;
        Ok(OAuthProviderConfig::microsoft_default(
            client_id,
            self.microsoft_tenant.as_deref(),
        ))
    }

    pub fn google_config(&self) -> Result<OAuthProviderConfig> {
        let client_id = self
            .google_client_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| AuthError::InvalidConfig("google_client_id not configured".into()))?;
        Ok(OAuthProviderConfig::google_default(
            client_id,
            self.google_client_secret.clone(),
        ))
    }
}

/// Stored OAuth token bundle.
///
/// SECURITY: Custom `Debug` always redacts `access_token` and `refresh_token`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenSet {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    /// Unix epoch seconds when `access_token` expires.
    pub expires_at_unix: i64,
    #[serde(default)]
    pub token_type: String,
    #[serde(default)]
    pub scope: String,
}

impl fmt::Debug for TokenSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TokenSet")
            .field("access_token", &"[REDACTED]")
            .field(
                "refresh_token",
                &self.refresh_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("expires_at_unix", &self.expires_at_unix)
            .field("token_type", &self.token_type)
            .field("scope", &self.scope)
            .finish()
    }
}

impl TokenSet {
    pub fn is_expiring_within(&self, now_unix: i64, skew_secs: i64) -> bool {
        self.access_token.is_empty() || now_unix.saturating_add(skew_secs) >= self.expires_at_unix
    }
}

#[derive(Deserialize)]
struct RawTokenResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default = "default_expires_in")]
    expires_in: i64,
    #[serde(default)]
    token_type: String,
    #[serde(default)]
    scope: String,
}

fn default_expires_in() -> i64 {
    3600
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

/// Pure-Rust TLS (`rustls`) OAuth 2.0 token HTTP client.
#[derive(Clone)]
pub struct OAuthClient {
    http: reqwest::Client,
}

impl OAuthClient {
    pub fn new() -> Result<Self> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(15))
            .build()?;
        Ok(Self { http })
    }

    pub async fn exchange_code(
        &self,
        cfg: &OAuthProviderConfig,
        code: &str,
        redirect_uri: &str,
        pkce_verifier: &str,
    ) -> Result<TokenSet> {
        let mut form: Vec<(&str, &str)> = vec![
            ("grant_type", "authorization_code"),
            ("client_id", cfg.client_id.as_str()),
            ("code", code),
            ("redirect_uri", redirect_uri),
            ("code_verifier", pkce_verifier),
        ];
        if let Some(ref secret) = cfg.client_secret {
            if !secret.is_empty() {
                form.push(("client_secret", secret.as_str()));
            }
        }

        let resp = self.http.post(&cfg.token_url).form(&form).send().await?;
        let status = resp.status();
        let body = resp.text().await?;
        if !status.is_success() {
            return Err(AuthError::TokenExchange {
                status: status.as_u16(),
                body: truncate_error_body(&body),
            });
        }
        let parsed: RawTokenResponse = serde_json::from_str(&body)?;
        Ok(TokenSet {
            access_token: parsed.access_token,
            refresh_token: parsed.refresh_token,
            expires_at_unix: now_unix_secs().saturating_add(parsed.expires_in.max(0)),
            token_type: if parsed.token_type.is_empty() {
                "Bearer".into()
            } else {
                parsed.token_type
            },
            scope: parsed.scope,
        })
    }

    pub async fn refresh_access_token(
        &self,
        cfg: &OAuthProviderConfig,
        refresh_token: &str,
    ) -> Result<TokenSet> {
        let scope_str = cfg.scopes.join(" ");
        let mut form: Vec<(&str, &str)> = vec![
            ("grant_type", "refresh_token"),
            ("client_id", cfg.client_id.as_str()),
            ("refresh_token", refresh_token),
        ];
        if !scope_str.is_empty() && cfg.provider == AccountProvider::Microsoft {
            form.push(("scope", scope_str.as_str()));
        }
        if let Some(ref secret) = cfg.client_secret {
            if !secret.is_empty() {
                form.push(("client_secret", secret.as_str()));
            }
        }

        let resp = self.http.post(&cfg.token_url).form(&form).send().await?;
        let status = resp.status();
        let body = resp.text().await?;
        if !status.is_success() {
            return Err(AuthError::TokenRefresh {
                status: status.as_u16(),
                body: truncate_error_body(&body),
            });
        }
        let parsed: RawTokenResponse = serde_json::from_str(&body)?;
        Ok(TokenSet {
            access_token: parsed.access_token,
            // Preserve existing refresh token if provider did not rotate it
            refresh_token: parsed
                .refresh_token
                .filter(|s| !s.is_empty())
                .or_else(|| Some(refresh_token.to_string())),
            expires_at_unix: now_unix_secs().saturating_add(parsed.expires_in.max(0)),
            token_type: if parsed.token_type.is_empty() {
                "Bearer".into()
            } else {
                parsed.token_type
            },
            scope: parsed.scope,
        })
    }
}

fn truncate_error_body(body: &str) -> String {
    const MAX: usize = 512;
    if body.len() <= MAX {
        return body.to_string();
    }
    let mut i = MAX;
    while i > 0 && !body.is_char_boundary(i) {
        i -= 1;
    }
    format!("{}…", &body[..i])
}

/// Manages OAuth tokens in the OS credential store with serialized per-account refresh.
pub struct TokenManager {
    store: Arc<dyn SecretStore>,
    client: OAuthClient,
    refresh_locks: StdMutex<HashMap<String, Arc<AsyncMutex<()>>>>,
    refresh_skew_secs: i64,
}

impl TokenManager {
    pub fn new(store: Arc<dyn SecretStore>, client: OAuthClient) -> Self {
        Self {
            store,
            client,
            refresh_locks: StdMutex::new(HashMap::new()),
            refresh_skew_secs: DEFAULT_REFRESH_SKEW_SECS,
        }
    }

    pub fn token_key(account_id: &str) -> String {
        format!("oauth/{account_id}")
    }

    fn account_lock(&self, account_id: &str) -> Arc<AsyncMutex<()>> {
        let mut map = self
            .refresh_locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.entry(account_id.to_string())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }

    pub async fn store_tokens(&self, account_id: &str, tokens: &TokenSet) -> Result<()> {
        let key = Self::token_key(account_id);
        let bytes = serde_json::to_vec(tokens)?;
        self.store.set_secret(&key, &bytes).await
    }

    pub async fn load_tokens(&self, account_id: &str) -> Result<Option<TokenSet>> {
        let key = Self::token_key(account_id);
        let Some(bytes) = self.store.get_secret(&key).await? else {
            return Ok(None);
        };
        let parsed: TokenSet = serde_json::from_slice(&bytes)?;
        Ok(Some(parsed))
    }

    pub async fn delete_tokens(&self, account_id: &str) -> Result<()> {
        let key = Self::token_key(account_id);
        self.store.delete_secret(&key).await
    }

    /// Returns a valid bearer access token for `account_id`, proactively refreshing and
    /// persisting rotated refresh tokens when within `refresh_skew_secs` of expiry.
    ///
    /// Concurrent callers for the same `account_id` are serialized so only one refresh runs.
    pub async fn get_valid_access_token(
        &self,
        account_id: &str,
        cfg: &OAuthProviderConfig,
    ) -> Result<String> {
        let now = now_unix_secs();
        if let Some(existing) = self.load_tokens(account_id).await? {
            if !existing.is_expiring_within(now, self.refresh_skew_secs) {
                return Ok(existing.access_token);
            }
        }

        let lock = self.account_lock(account_id);
        let _guard = lock.lock().await;

        // Re-check inside lock in case a concurrent caller already refreshed.
        let current = self
            .load_tokens(account_id)
            .await?
            .ok_or_else(|| AuthError::NotSignedIn {
                account_id: account_id.to_string(),
            })?;
        let now_after_lock = now_unix_secs();
        if !current.is_expiring_within(now_after_lock, self.refresh_skew_secs) {
            return Ok(current.access_token);
        }

        let refresh_tok = current
            .refresh_token
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| AuthError::NotSignedIn {
                account_id: account_id.to_string(),
            })?;

        let refreshed = self.client.refresh_access_token(cfg, refresh_tok).await?;
        self.store_tokens(account_id, &refreshed).await?;
        Ok(refreshed.access_token)
    }
}
