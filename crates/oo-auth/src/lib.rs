pub mod error;
pub mod loopback;
pub mod oauth;
pub mod pkce;
pub mod secret_store;

pub use error::{AuthError, Result};
pub use loopback::LoopbackServer;
pub use oauth::{
    DEFAULT_REFRESH_SKEW_SECS, OAuthAppConfigFile, OAuthClient, OAuthProviderConfig, TokenManager,
    TokenSet,
};
pub use pkce::{PkcePair, random_oauth_state};
pub use secret_store::{
    ChunkedSecretEngine, DEFAULT_SECRET_NAMESPACE, MAX_WIN_CRED_CHUNK_BYTES, MemorySecretStore,
    OsSecretStore, RawBlobBackend, SecretStore, probe_secret_store,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use oo_domain::AccountProvider;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[derive(Default, Clone)]
    struct MockBlobBackend {
        blobs: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    }

    impl RawBlobBackend for MockBlobBackend {
        fn read_blob(&self, target: &str) -> Result<Option<Vec<u8>>> {
            Ok(self.blobs.lock().unwrap().get(target).cloned())
        }

        fn write_blob(&self, target: &str, data: &[u8]) -> Result<()> {
            assert!(
                data.len() <= MAX_WIN_CRED_CHUNK_BYTES,
                "chunk exceeded Windows 2000-byte cap: {}",
                data.len()
            );
            self.blobs
                .lock()
                .unwrap()
                .insert(target.to_string(), data.to_vec());
            Ok(())
        }

        fn delete_blob(&self, target: &str) -> Result<()> {
            self.blobs.lock().unwrap().remove(target);
            Ok(())
        }
    }

    #[test]
    fn pkce_matches_rfc7636_s256_vector_and_redacts_debug() {
        // RFC 7636 Appendix B test vector
        let pkce = PkcePair::from_verifier("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk");
        assert_eq!(pkce.challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        assert_eq!(pkce.method(), "S256");

        let dbg = format!("{pkce:?}");
        assert!(!dbg.contains("dBjftJeZ4CVP"));
        assert!(dbg.contains("[REDACTED]"));

        let generated = PkcePair::generate().expect("generate pkce");
        assert_eq!(generated.verifier.len(), 43);
        assert_eq!(generated.challenge.len(), 43);

        let cfg = OAuthProviderConfig::microsoft_default("test-client-id", Some("consumers"));
        let url = cfg
            .build_authorize_url(
                "http://127.0.0.1:43210/callback",
                &pkce,
                "state123",
                Some("user@hotmail.com"),
            )
            .expect("build url");
        assert!(url.contains("code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"));
        assert!(url.contains("code_challenge_method=S256"));
        assert!(url.contains("state=state123"));
        assert!(url.contains("login_hint=user%40hotmail.com"));
    }

    #[test]
    fn token_set_debug_redacts_secrets() {
        let ts = TokenSet {
            access_token: "eyJ_SUPER_SECRET_ACCESS".into(),
            refresh_token: Some("0.ARoA_SUPER_SECRET_REFRESH".into()),
            expires_at_unix: 1_900_000_000,
            token_type: "Bearer".into(),
            scope: "Mail.ReadWrite".into(),
        };
        let dbg = format!("{ts:?}");
        assert!(!dbg.contains("SUPER_SECRET_ACCESS"));
        assert!(!dbg.contains("SUPER_SECRET_REFRESH"));
        assert!(dbg.contains("[REDACTED]"));
    }

    #[test]
    fn oauth_app_config_accepts_camel_case_and_redacts_secret() {
        let json = r#"{
            "microsoftClientId": "11111111-2222-3333-4444-555555555555",
            "googleClientId": "123456.apps.googleusercontent.com",
            "googleClientSecret": "GOCSPX-TEST-SECRET-VALUE"
        }"#;
        let cfg = OAuthAppConfigFile::from_json_str(json).expect("parse camelCase oauth json");
        assert_eq!(
            cfg.microsoft_client_id.as_deref(),
            Some("11111111-2222-3333-4444-555555555555")
        );
        assert_eq!(
            cfg.google_client_id.as_deref(),
            Some("123456.apps.googleusercontent.com")
        );
        assert_eq!(
            cfg.google_client_secret.as_deref(),
            Some("GOCSPX-TEST-SECRET-VALUE")
        );
        let dbg = format!("{cfg:?}");
        assert!(!dbg.contains("GOCSPX-TEST-SECRET-VALUE"));
        assert!(dbg.contains("[REDACTED]"));
    }

    #[test]
    fn chunked_secret_engine_handles_multichunk_shrink_and_corruption() {
        let backend = MockBlobBackend::default();
        let engine = ChunkedSecretEngine::new("OpenOutlook", backend.clone());

        // Test 0B, 100B, exact 2000B, 2001B, and 7500B payloads (4 chunks)
        for len in [0usize, 100, 2000, 2001, 7500] {
            let payload: Vec<u8> = (0..len).map(|i| ((i * 31 + 7) % 251) as u8).collect();
            engine.write("acct1", &payload).expect("write");
            let read_back = engine.read("acct1").expect("read").expect("present");
            assert_eq!(read_back, payload);
        }
        // Currently 7500B -> 4 chunks + 1 meta = 5 blobs
        assert_eq!(backend.blobs.lock().unwrap().len(), 5);

        // Overwrite with smaller 150-byte payload -> tail chunks 1,2,3 must be cleaned up!
        let small = b"small-token-json".to_vec();
        engine.write("acct1", &small).expect("shrink write");
        assert_eq!(backend.blobs.lock().unwrap().len(), 2); // meta + chunk 0
        assert_eq!(engine.read("acct1").unwrap().unwrap(), small);

        // Tamper chunk 0 -> SHA-256 integrity check must reject!
        backend
            .blobs
            .lock()
            .unwrap()
            .insert("OpenOutlook/acct1/0".into(), b"tampered-data!!".to_vec());
        assert!(matches!(
            engine.read("acct1"),
            Err(AuthError::SecretCorrupt { .. })
        ));

        // Delete cleans up everything
        engine.delete("acct1").expect("delete");
        assert!(backend.blobs.lock().unwrap().is_empty());
        assert!(engine.read("acct1").unwrap().is_none());
    }

    #[tokio::test]
    async fn loopback_localhost_redirect_uri_has_callback_path_and_accepts_callback() {
        let server = LoopbackServer::bind_localhost("/callback")
            .await
            .expect("bind_localhost");
        let uri = server.redirect_uri();
        assert!(uri.starts_with("http://localhost:"));
        assert!(uri.ends_with("/callback"));
        let addr = server.local_addr();
        let state = random_oauth_state().expect("state");
        let state_for_client = state.clone();

        let client_task = tokio::spawn(async move {
            let http = reqwest::Client::builder().no_proxy().build().unwrap();
            let resp = http
                .get(format!(
                    "http://{addr}/callback?code=ms-auth-code&state={state_for_client}"
                ))
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status().as_u16(), 200);
        });

        let code = server
            .wait_for_code(&state, Duration::from_secs(5))
            .await
            .expect("receive code");
        assert_eq!(code, "ms-auth-code");
        client_task.await.unwrap();
    }

    #[tokio::test]
    async fn loopback_server_validates_state_ignores_favicon_and_returns_code() {
        let server = LoopbackServer::bind("/callback").await.expect("bind");
        let addr = server.local_addr();
        let state = random_oauth_state().expect("state");
        let state_for_client = state.clone();

        let client_task = tokio::spawn(async move {
            let http = reqwest::Client::builder().no_proxy().build().unwrap();
            // Browser favicon noise first -> should be ignored (404)
            let fav = http
                .get(format!("http://{addr}/favicon.ico"))
                .send()
                .await
                .unwrap();
            assert_eq!(fav.status().as_u16(), 404);

            // Real OAuth callback
            let cb = http
                .get(format!(
                    "http://{addr}/callback?code=auth_code_xyz&state={state_for_client}"
                ))
                .send()
                .await
                .unwrap();
            assert_eq!(cb.status().as_u16(), 200);
        });

        let code = server
            .wait_for_code(&state, Duration::from_secs(5))
            .await
            .expect("wait_for_code");
        client_task.await.unwrap();
        assert_eq!(code, "auth_code_xyz");
    }

    #[tokio::test]
    async fn loopback_server_rejects_mismatched_state() {
        let server = LoopbackServer::bind("/callback").await.expect("bind");
        let addr = server.local_addr();

        let client_task = tokio::spawn(async move {
            let http = reqwest::Client::builder().no_proxy().build().unwrap();
            let cb = http
                .get(format!("http://{addr}/callback?code=abc&state=WRONG_STATE"))
                .send()
                .await
                .unwrap();
            assert_eq!(cb.status().as_u16(), 400);
        });

        let err = server
            .wait_for_code("EXPECTED_STATE", Duration::from_secs(5))
            .await
            .unwrap_err();
        client_task.await.unwrap();
        assert!(matches!(err, AuthError::StateMismatch));
    }

    #[tokio::test]
    async fn token_manager_exchanges_caches_and_serializes_concurrent_refresh() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind mock oauth");
        let addr = listener.local_addr().unwrap();
        let refresh_hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = Arc::clone(&refresh_hits);

        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let hits = Arc::clone(&hits_clone);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let body = if req.contains("grant_type=refresh_token") {
                        hits.fetch_add(1, Ordering::SeqCst);
                        // Small delay so concurrent callers actually contend on the per-account lock
                        tokio::time::sleep(Duration::from_millis(60)).await;
                        r#"{"access_token":"fresh_tok_2","refresh_token":"rotated_ref_2","expires_in":3600,"token_type":"Bearer","scope":"Mail.ReadWrite"}"#
                    } else {
                        r#"{"access_token":"initial_tok_1","refresh_token":"ref_1","expires_in":3600,"token_type":"Bearer","scope":"Mail.ReadWrite"}"#
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });

        let cfg = OAuthProviderConfig {
            provider: AccountProvider::Microsoft,
            client_id: "client-123".into(),
            client_secret: None,
            authorize_url: format!("http://{addr}/authorize"),
            token_url: format!("http://{addr}/token"),
            scopes: vec!["offline_access".into(), "Mail.ReadWrite".into()],
            extra_auth_params: Vec::new(),
        };

        let store = Arc::new(MemorySecretStore::new());
        let probe_msg = probe_secret_store(store.as_ref(), "test-probe")
            .await
            .expect("probe");
        assert!(probe_msg.contains("Wrote, verified"));

        let client = OAuthClient::new().expect("client");
        let mgr = Arc::new(TokenManager::new(store.clone(), client.clone()));

        // 1. Exchange code -> store -> returns cached access token without hitting refresh
        let exchanged = client
            .exchange_code(&cfg, "code1", "http://127.0.0.1:9999/cb", "verifier1")
            .await
            .expect("exchange");
        assert_eq!(exchanged.access_token, "initial_tok_1");
        mgr.store_tokens("acct-ms", &exchanged).await.unwrap();
        let cached = mgr
            .get_valid_access_token("acct-ms", &cfg)
            .await
            .expect("cached token");
        assert_eq!(cached, "initial_tok_1");
        assert_eq!(refresh_hits.load(Ordering::SeqCst), 0);

        // 2. Force near-expiry and fire 5 concurrent callers -> only ONE refresh HTTP call!
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let expiring = TokenSet {
            access_token: "stale_tok".into(),
            refresh_token: Some("ref_1".into()),
            expires_at_unix: now + 60, // within 300s skew
            token_type: "Bearer".into(),
            scope: "Mail.ReadWrite".into(),
        };
        mgr.store_tokens("acct-ms", &expiring).await.unwrap();

        let mut tasks = Vec::new();
        for _ in 0..5 {
            let m = Arc::clone(&mgr);
            let c = cfg.clone();
            tasks.push(tokio::spawn(async move {
                m.get_valid_access_token("acct-ms", &c).await.unwrap()
            }));
        }
        for t in tasks {
            assert_eq!(t.await.unwrap(), "fresh_tok_2");
        }
        assert_eq!(refresh_hits.load(Ordering::SeqCst), 1);

        // 3. Rotated refresh token was persisted back to SecretStore
        let stored = mgr.load_tokens("acct-ms").await.unwrap().unwrap();
        assert_eq!(stored.refresh_token.as_deref(), Some("rotated_ref_2"));
    }
}
