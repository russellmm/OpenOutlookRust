use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

use crate::error::{AuthError, Result};

/// Maximum payload bytes stored per Windows Credential Manager entry (`CRED_MAX_CREDENTIAL_BLOB_SIZE`
/// is 2,560 bytes; 2,000 bytes matches `WindowsCredentialSecretStore.cs` with headroom).
pub const MAX_WIN_CRED_CHUNK_BYTES: usize = 2000;

/// Maximum number of chunks permitted per secret key (256 * 2000 = 512 KB cap).
pub const MAX_SECRET_CHUNKS: usize = 256;

/// Default namespace for production OpenOutlook credentials.
pub const DEFAULT_SECRET_NAMESPACE: &str = "OpenOutlook";

/// Default D-Bus timeout for Linux Secret Service operations.
#[cfg(target_os = "linux")]
const LINUX_SECRET_TIMEOUT_SECS: u64 = 10;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Object-safe async interface to an OS-backed (or in-memory test) secret store.
///
/// SECURITY INVARIANT: Implementations must never persist secrets into plaintext files.
pub trait SecretStore: Send + Sync {
    fn backend_name(&self) -> &'static str;
    fn get_secret<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<Option<Vec<u8>>>>;
    fn set_secret<'a>(&'a self, key: &'a str, secret: &'a [u8]) -> BoxFuture<'a, Result<()>>;
    fn delete_secret<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<()>>;
}

/// Runs a synthetic write -> read -> equality -> delete probe on `store` using a non-colliding
/// key, verifying the OS credential store is unlocked and working end-to-end.
pub async fn probe_secret_store(store: &dyn SecretStore, probe_key: &str) -> Result<String> {
    let nonce = format!(
        "oo-probe-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    );
    store.set_secret(probe_key, nonce.as_bytes()).await?;
    let read_back = match store.get_secret(probe_key).await {
        Ok(v) => v,
        Err(e) => {
            let _ = store.delete_secret(probe_key).await;
            return Err(e);
        }
    };
    store.delete_secret(probe_key).await?;

    match read_back {
        Some(bytes) if bytes == nonce.as_bytes() => Ok(format!(
            "Wrote, verified ({} bytes), and deleted probe key '{probe_key}' via {}.",
            nonce.len(),
            store.backend_name()
        )),
        Some(_) => Err(AuthError::SecretStore(
            "Round-trip secret mismatch during credential store probe".into(),
        )),
        None => Err(AuthError::SecretStore(
            "Probe secret was written but could not be read back".into(),
        )),
    }
}

/// In-memory `SecretStore` implementation for deterministic unit tests.
#[derive(Default)]
pub struct MemorySecretStore {
    entries: Mutex<HashMap<String, Vec<u8>>>,
}

impl MemorySecretStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl SecretStore for MemorySecretStore {
    fn backend_name(&self) -> &'static str {
        "In-Memory Secret Store (test)"
    }

    fn get_secret<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<Option<Vec<u8>>>> {
        Box::pin(async move {
            let guard = self
                .entries
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            Ok(guard.get(key).cloned())
        })
    }

    fn set_secret<'a>(&'a self, key: &'a str, secret: &'a [u8]) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let mut guard = self
                .entries
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.insert(key.to_string(), secret.to_vec());
            Ok(())
        })
    }

    fn delete_secret<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let mut guard = self
                .entries
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.remove(key);
            Ok(())
        })
    }
}

// ---------------------------------------------------------------------------
// Platform-independent 2,000-byte chunking engine (used by Windows CredMan
// and tested directly on all platforms).
// ---------------------------------------------------------------------------

/// Low-level key/blob primitive used by [`ChunkedSecretEngine`].
pub trait RawBlobBackend {
    fn read_blob(&self, target: &str) -> Result<Option<Vec<u8>>>;
    fn write_blob(&self, target: &str, data: &[u8]) -> Result<()>;
    fn delete_blob(&self, target: &str) -> Result<()>;
}

/// Splits arbitrarily large OAuth token payloads into `<= 2,000`-byte chunks with a SHA-256
/// manifest entry `<namespace>/<key>/meta` and cleans up trailing chunks on shrink or delete.
pub struct ChunkedSecretEngine<B> {
    namespace: String,
    backend: B,
}

impl<B: RawBlobBackend> ChunkedSecretEngine<B> {
    pub fn new(namespace: impl Into<String>, backend: B) -> Self {
        Self {
            namespace: namespace.into(),
            backend,
        }
    }

    fn meta_target(&self, key: &str) -> String {
        format!("{}/{key}/meta", self.namespace)
    }

    fn chunk_target(&self, key: &str, index: usize) -> String {
        format!("{}/{key}/{index}", self.namespace)
    }

    pub fn write(&self, key: &str, secret: &[u8]) -> Result<()> {
        let chunks: Vec<&[u8]> = if secret.is_empty() {
            Vec::new()
        } else {
            secret.chunks(MAX_WIN_CRED_CHUNK_BYTES).collect()
        };
        if chunks.len() > MAX_SECRET_CHUNKS {
            return Err(AuthError::SecretStore(format!(
                "secret payload for '{key}' exceeds maximum {} chunks",
                MAX_SECRET_CHUNKS
            )));
        }

        // Read previous chunk count so we can clean up stale tail chunks if payload shrank.
        let prev_count = self
            .read_meta(key)?
            .map(|(n, _)| n)
            .unwrap_or(0);

        // Write chunks first, then commit manifest atomically (readers check SHA-256).
        for (idx, chunk) in chunks.iter().enumerate() {
            self.backend.write_blob(&self.chunk_target(key, idx), chunk)?;
        }
        let digest_hex = sha256_hex(secret);
        let manifest = format!("v=1;chunks={};sha256={digest_hex}", chunks.len());
        self.backend
            .write_blob(&self.meta_target(key), manifest.as_bytes())?;

        // Clean up any leftover chunks from a previously larger secret.
        for idx in chunks.len()..prev_count {
            let _ = self.backend.delete_blob(&self.chunk_target(key, idx));
        }
        Ok(())
    }

    pub fn read(&self, key: &str) -> Result<Option<Vec<u8>>> {
        let Some((count, expected_sha)) = self.read_meta(key)? else {
            return Ok(None);
        };
        if count > MAX_SECRET_CHUNKS {
            return Err(AuthError::SecretCorrupt {
                key: key.to_string(),
            });
        }

        let mut out = Vec::with_capacity(count.saturating_mul(MAX_WIN_CRED_CHUNK_BYTES));
        for idx in 0..count {
            let Some(chunk) = self.backend.read_blob(&self.chunk_target(key, idx))? else {
                return Err(AuthError::SecretCorrupt {
                    key: key.to_string(),
                });
            };
            out.extend_from_slice(&chunk);
        }

        if sha256_hex(&out) != expected_sha {
            return Err(AuthError::SecretCorrupt {
                key: key.to_string(),
            });
        }
        Ok(Some(out))
    }

    pub fn delete(&self, key: &str) -> Result<()> {
        let count = self.read_meta(key)?.map(|(n, _)| n).unwrap_or(0);
        self.backend.delete_blob(&self.meta_target(key))?;
        for idx in 0..count.min(MAX_SECRET_CHUNKS) {
            let _ = self.backend.delete_blob(&self.chunk_target(key, idx));
        }
        Ok(())
    }

    fn read_meta(&self, key: &str) -> Result<Option<(usize, String)>> {
        let Some(raw) = self.backend.read_blob(&self.meta_target(key))? else {
            return Ok(None);
        };
        let text = String::from_utf8(raw).map_err(|_| AuthError::SecretCorrupt {
            key: key.to_string(),
        })?;
        let mut chunks = None;
        let mut sha = None;
        for part in text.split(';') {
            if let Some(v) = part.strip_prefix("chunks=") {
                chunks = v.parse::<usize>().ok();
            } else if let Some(v) = part.strip_prefix("sha256=") {
                sha = Some(v.to_string());
            }
        }
        match (chunks, sha) {
            (Some(c), Some(s)) if s.len() == 64 => Ok(Some((c, s))),
            _ => Err(AuthError::SecretCorrupt {
                key: key.to_string(),
            }),
        }
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

// ---------------------------------------------------------------------------
// OS Secret Store (Windows Credential Manager / Linux Secret Service oo7)
// ---------------------------------------------------------------------------

/// Production cross-platform OS credential store.
///
/// - **Windows:** Credential Manager (`advapi32` `CredWriteW`/`CredReadW`/`CredDeleteW`)
///   with 2,000-byte chunking via [`ChunkedSecretEngine`].
/// - **Linux:** Freedesktop Secret Service D-Bus (`oo7` with `native_crypto`, zero OpenSSL),
///   enforcing an unlocked persistent default keyring with a 10-second D-Bus timeout.
#[derive(Debug, Clone)]
pub struct OsSecretStore {
    namespace: String,
}

impl OsSecretStore {
    pub fn new(namespace: impl Into<String>) -> Self {
        Self {
            namespace: namespace.into(),
        }
    }

    pub fn for_openoutlook() -> Self {
        Self::new(DEFAULT_SECRET_NAMESPACE)
    }

    pub fn namespace(&self) -> &str {
        &self.namespace
    }
}

impl Default for OsSecretStore {
    fn default() -> Self {
        Self::for_openoutlook()
    }
}

impl SecretStore for OsSecretStore {
    fn backend_name(&self) -> &'static str {
        #[cfg(target_os = "windows")]
        {
            "Windows Credential Manager (advapi32, 2000B chunked)"
        }
        #[cfg(target_os = "linux")]
        {
            "Linux Secret Service (D-Bus / oo7 native_crypto)"
        }
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        {
            "Unsupported OS Secret Store"
        }
    }

    fn get_secret<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<Option<Vec<u8>>>> {
        Box::pin(async move {
            #[cfg(target_os = "windows")]
            {
                let ns = self.namespace.clone();
                let k = key.to_string();
                tokio::task::spawn_blocking(move || {
                    ChunkedSecretEngine::new(ns, windows_backend::WinCredBackend).read(&k)
                })
                .await
                .map_err(|e| AuthError::SecretStore(format!("worker panicked: {e}")))?
            }

            #[cfg(target_os = "linux")]
            {
                linux_backend::get_secret(&self.namespace, key).await
            }

            #[cfg(not(any(target_os = "windows", target_os = "linux")))]
            {
                let _ = key;
                Err(AuthError::SecretStore(
                    "OS secret store is only implemented for Windows and Linux".into(),
                ))
            }
        })
    }

    fn set_secret<'a>(&'a self, key: &'a str, secret: &'a [u8]) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            #[cfg(target_os = "windows")]
            {
                let ns = self.namespace.clone();
                let k = key.to_string();
                let data = secret.to_vec();
                tokio::task::spawn_blocking(move || {
                    ChunkedSecretEngine::new(ns, windows_backend::WinCredBackend).write(&k, &data)
                })
                .await
                .map_err(|e| AuthError::SecretStore(format!("worker panicked: {e}")))?
            }

            #[cfg(target_os = "linux")]
            {
                linux_backend::set_secret(&self.namespace, key, secret).await
            }

            #[cfg(not(any(target_os = "windows", target_os = "linux")))]
            {
                let _ = (key, secret);
                Err(AuthError::SecretStore(
                    "OS secret store is only implemented for Windows and Linux".into(),
                ))
            }
        })
    }

    fn delete_secret<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            #[cfg(target_os = "windows")]
            {
                let ns = self.namespace.clone();
                let k = key.to_string();
                tokio::task::spawn_blocking(move || {
                    ChunkedSecretEngine::new(ns, windows_backend::WinCredBackend).delete(&k)
                })
                .await
                .map_err(|e| AuthError::SecretStore(format!("worker panicked: {e}")))?
            }

            #[cfg(target_os = "linux")]
            {
                linux_backend::delete_secret(&self.namespace, key).await
            }

            #[cfg(not(any(target_os = "windows", target_os = "linux")))]
            {
                let _ = key;
                Err(AuthError::SecretStore(
                    "OS secret store is only implemented for Windows and Linux".into(),
                ))
            }
        })
    }
}

#[cfg(target_os = "windows")]
mod windows_backend {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, GetLastError};
    use windows_sys::Win32::Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree,
        CredReadW, CredWriteW,
    };

    use super::RawBlobBackend;
    use crate::error::{AuthError, Result};

    pub struct WinCredBackend;

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    impl RawBlobBackend for WinCredBackend {
        fn read_blob(&self, target: &str) -> Result<Option<Vec<u8>>> {
            let wide = to_wide(target);
            let mut out_ptr: *mut CREDENTIALW = ptr::null_mut();
            // SAFETY: wide is NUL-terminated UTF-16; out_ptr is a valid out-pointer.
            let ok = unsafe { CredReadW(wide.as_ptr(), CRED_TYPE_GENERIC, 0, &mut out_ptr) };
            if ok == 0 {
                let err = unsafe { GetLastError() };
                if err == ERROR_NOT_FOUND {
                    return Ok(None);
                }
                return Err(AuthError::SecretStore(format!(
                    "CredReadW('{target}') failed (Win32 error {err})"
                )));
            }
            if out_ptr.is_null() {
                return Ok(None);
            }
            // SAFETY: CredReadW succeeded with non-null out_ptr; copy blob before CredFree.
            let bytes = unsafe {
                let cred = &*out_ptr;
                let data = if cred.CredentialBlob.is_null() || cred.CredentialBlobSize == 0 {
                    Vec::new()
                } else {
                    std::slice::from_raw_parts(
                        cred.CredentialBlob,
                        cred.CredentialBlobSize as usize,
                    )
                    .to_vec()
                };
                CredFree(out_ptr as *const _);
                data
            };
            Ok(Some(bytes))
        }

        fn write_blob(&self, target: &str, data: &[u8]) -> Result<()> {
            let wide_target = to_wide(target);
            let wide_user = to_wide("openoutlook");
            let mut blob = data.to_vec();
            let mut cred = CREDENTIALW {
                Flags: 0,
                Type: CRED_TYPE_GENERIC,
                TargetName: wide_target.as_ptr() as *mut u16,
                Comment: ptr::null_mut(),
                LastWritten: unsafe { std::mem::zeroed() },
                CredentialBlobSize: blob.len() as u32,
                CredentialBlob: blob.as_mut_ptr(),
                Persist: CRED_PERSIST_LOCAL_MACHINE,
                AttributeCount: 0,
                Attributes: ptr::null_mut(),
                TargetAlias: ptr::null_mut(),
                UserName: wide_user.as_ptr() as *mut u16,
            };
            // SAFETY: cred pointers remain valid for the duration of CredWriteW.
            let ok = unsafe { CredWriteW(&mut cred, 0) };
            if ok == 0 {
                let err = unsafe { GetLastError() };
                return Err(AuthError::SecretStore(format!(
                    "CredWriteW('{target}') failed (Win32 error {err})"
                )));
            }
            Ok(())
        }

        fn delete_blob(&self, target: &str) -> Result<()> {
            let wide = to_wide(target);
            // SAFETY: wide is NUL-terminated UTF-16.
            let ok = unsafe { CredDeleteW(wide.as_ptr(), CRED_TYPE_GENERIC, 0) };
            if ok == 0 {
                let err = unsafe { GetLastError() };
                if err == ERROR_NOT_FOUND {
                    return Ok(());
                }
                return Err(AuthError::SecretStore(format!(
                    "CredDeleteW('{target}') failed (Win32 error {err})"
                )));
            }
            Ok(())
        }
    }
}

#[cfg(target_os = "linux")]
mod linux_backend {
    use std::collections::HashMap;
    use std::time::Duration;

    use tokio::time::timeout;

    use super::LINUX_SECRET_TIMEOUT_SECS;
    use crate::error::{AuthError, Result};

    async fn open_persistent_default_collection<'a>(
        service: &'a oo7::dbus::Service<'a>,
    ) -> Result<oo7::dbus::Collection<'a>> {
        let collection = service
            .default_collection()
            .await
            .map_err(|e| AuthError::SecretStore(format!("No default Secret Service collection: {e}")))?;

        let label = collection
            .label()
            .await
            .unwrap_or_else(|_| "<unknown>".to_string());

        // Reject ephemeral session-only keyrings so OAuth tokens persist across reboots.
        let lower = label.trim().to_ascii_lowercase();
        if lower == "session" || lower == "temporary" {
            return Err(AuthError::KeyringNotPersistent { label });
        }

        let locked = collection
            .is_locked()
            .await
            .map_err(|e| AuthError::SecretStore(format!("Failed checking keyring lock state: {e}")))?;
        if locked {
            return Err(AuthError::KeyringLocked { label });
        }

        Ok(collection)
    }

    pub async fn get_secret(namespace: &str, key: &str) -> Result<Option<Vec<u8>>> {
        timeout(Duration::from_secs(LINUX_SECRET_TIMEOUT_SECS), async {
            let service = oo7::dbus::Service::new().await.map_err(|e| {
                AuthError::SecretStore(format!("Secret Service D-Bus connect failed: {e}"))
            })?;
            let collection = open_persistent_default_collection(&service).await?;
            let attrs = HashMap::from([("app", namespace), ("account_key", key)]);
            let items = collection.search_items(&attrs).await.map_err(|e| {
                AuthError::SecretStore(format!("Secret Service search failed: {e}"))
            })?;
            let Some(item) = items.into_iter().next() else {
                return Ok(None);
            };
            let secret = item.secret().await.map_err(|e| {
                AuthError::SecretStore(format!("Secret Service read failed: {e}"))
            })?;
            Ok(Some(secret.to_vec()))
        })
        .await
        .map_err(|_| AuthError::SecretStoreTimeout {
            seconds: LINUX_SECRET_TIMEOUT_SECS,
        })?
    }

    pub async fn set_secret(namespace: &str, key: &str, secret: &[u8]) -> Result<()> {
        timeout(Duration::from_secs(LINUX_SECRET_TIMEOUT_SECS), async {
            let service = oo7::dbus::Service::new().await.map_err(|e| {
                AuthError::SecretStore(format!("Secret Service D-Bus connect failed: {e}"))
            })?;
            let collection = open_persistent_default_collection(&service).await?;
            let attrs = HashMap::from([("app", namespace), ("account_key", key)]);
            let label = format!("{namespace}: {key}");
            collection
                .create_item(&label, &attrs, secret, true, None)
                .await
                .map_err(|e| {
                    AuthError::SecretStore(format!("Secret Service write failed: {e}"))
                })?;
            Ok(())
        })
        .await
        .map_err(|_| AuthError::SecretStoreTimeout {
            seconds: LINUX_SECRET_TIMEOUT_SECS,
        })?
    }

    pub async fn delete_secret(namespace: &str, key: &str) -> Result<()> {
        timeout(Duration::from_secs(LINUX_SECRET_TIMEOUT_SECS), async {
            let service = oo7::dbus::Service::new().await.map_err(|e| {
                AuthError::SecretStore(format!("Secret Service D-Bus connect failed: {e}"))
            })?;
            let collection = open_persistent_default_collection(&service).await?;
            let attrs = HashMap::from([("app", namespace), ("account_key", key)]);
            let items = collection.search_items(&attrs).await.map_err(|e| {
                AuthError::SecretStore(format!("Secret Service search failed: {e}"))
            })?;
            for item in items {
                item.delete(None).await.map_err(|e| {
                    AuthError::SecretStore(format!("Secret Service delete failed: {e}"))
                })?;
            }
            Ok(())
        })
        .await
        .map_err(|_| AuthError::SecretStoreTimeout {
            seconds: LINUX_SECRET_TIMEOUT_SECS,
        })?
    }
}
