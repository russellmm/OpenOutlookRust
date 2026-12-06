use std::time::Instant;

use oo_auth::{OsSecretStore, SecretStore, probe_secret_store};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct SecretProbeResult {
    pub ok: bool,
    pub backend: String,
    pub roundtrip_verified: bool,
    pub elapsed_ms: u128,
    pub detail: String,
}

/// Probes the OS credential store through `oo-auth`'s shared [`OsSecretStore`] using a
/// separate test namespace (`OpenOutlookProbe`), verifying write -> read -> equality -> delete
/// without touching production OpenOutlook credentials.
pub async fn run_secret_store_probe() -> SecretProbeResult {
    let started = Instant::now();
    let store = OsSecretStore::new("OpenOutlookProbe");
    let backend = store.backend_name().to_string();

    match probe_secret_store(&store, "self-test").await {
        Ok(detail) => SecretProbeResult {
            ok: true,
            backend,
            roundtrip_verified: true,
            elapsed_ms: started.elapsed().as_millis(),
            detail,
        },
        Err(err) => SecretProbeResult {
            ok: false,
            backend,
            roundtrip_verified: false,
            elapsed_ms: started.elapsed().as_millis(),
            detail: err.to_string(),
        },
    }
}
