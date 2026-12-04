use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use oo_html::{MAXIMUM_IMAGE_BYTES, is_public_ip, parse_safe_remote_image_url, validate_image};
use reqwest::header::{ACCEPT, CONTENT_LENGTH, LOCATION, USER_AGENT};
use reqwest::redirect::Policy;
use tokio::net::lookup_host;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tokio::time::{Instant, timeout, timeout_at};
use url::Url;

const ACCEPTED_IMAGE_TYPES: &str = "image/webp,image/png,image/jpeg,image/gif;q=0.9,image/*;q=0.5";
const MAX_CONCURRENT_FETCHES: usize = 8;
const PER_HOP_TIMEOUT: Duration = Duration::from_secs(6);
const PER_URL_TIMEOUT: Duration = Duration::from_secs(12);
const BATCH_TOTAL_TIMEOUT: Duration = Duration::from_secs(20);
const MAXIMUM_MESSAGE_REMOTE_BYTES: usize = 32 * 1024 * 1024;
const MAX_REDIRECTS: usize = 3;

fn browser_user_agent() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/141.0.0.0 Safari/537.36"
    }
    #[cfg(target_os = "macos")]
    {
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/141.0.0.0 Safari/537.36"
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/141.0.0.0 Safari/537.36"
    }
}

/// Fetches a single remote image safely:
/// - Validates URL scheme/host/default port
/// - Resolves DNS and rejects private/loopback/link-local/0.0.0.0 addresses (SSRF & AdGuard filter guard)
/// - Pins the resolved public IP into `reqwest::ClientBuilder::resolve` so no DNS rebinding occurs
/// - Manually validates up to 3 redirects under a shared per-URL deadline
/// - Caps response size at 8 MB (and caller's remaining aggregate byte budget) and validates image magic bytes + dimensions
pub async fn fetch_one_safe(raw_url: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    let cap = max_bytes.min(MAXIMUM_IMAGE_BYTES);
    if cap == 0 {
        return Err("Message remote image byte budget exhausted".to_string());
    }

    let deadline = Instant::now() + PER_URL_TIMEOUT;
    let mut current: Url = parse_safe_remote_image_url(raw_url)
        .ok_or_else(|| "URL rejected by Trust Center policy".to_string())?;

    for redirect_hop in 0..=MAX_REDIRECTS {
        let host = current
            .host_str()
            .ok_or_else(|| "Missing host".to_string())?
            .to_string();
        let port = current
            .port_or_known_default()
            .ok_or_else(|| "Unknown port".to_string())?;

        let addrs: Vec<SocketAddr> = timeout_at(deadline, lookup_host((host.as_str(), port)))
            .await
            .map_err(|_| "Timed out resolving host".to_string())?
            .map_err(|e| format!("DNS resolution failed: {e}"))?
            .collect();

        let public_addr = addrs
            .into_iter()
            .find(|a| is_public_ip(a.ip()))
            .ok_or_else(|| "Blocked: host resolved only to non-public/filtered IP".to_string())?;

        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("Remote image fetch timed out".to_string());
        }

        let client = reqwest::Client::builder()
            .redirect(Policy::none())
            .no_proxy()
            .timeout(PER_HOP_TIMEOUT.min(remaining))
            .resolve(&host, public_addr)
            .build()
            .map_err(|e| format!("HTTP client build failed: {e}"))?;

        let resp = timeout_at(
            deadline,
            client
                .get(current.clone())
                .header(USER_AGENT, browser_user_agent())
                .header(ACCEPT, ACCEPTED_IMAGE_TYPES)
                .send(),
        )
        .await
        .map_err(|_| "HTTP request timed out".to_string())?
        .map_err(|e| format!("HTTP fetch failed: {e}"))?;

        let status = resp.status();
        if status.is_redirection() {
            if redirect_hop == MAX_REDIRECTS {
                return Err(format!("Exceeded maximum redirects ({MAX_REDIRECTS})"));
            }
            let loc = resp
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| "Redirect missing Location header".to_string())?;
            let joined = current
                .join(loc)
                .map_err(|e| format!("Invalid redirect URL: {e}"))?;
            current = parse_safe_remote_image_url(joined.as_str())
                .ok_or_else(|| "Redirect target rejected by Trust Center policy".to_string())?;
            continue;
        }

        return read_and_validate_response(resp, cap, deadline).await;
    }

    Err("Exceeded maximum redirects".to_string())
}

async fn read_and_validate_response(
    mut resp: reqwest::Response,
    cap: usize,
    deadline: Instant,
) -> Result<Vec<u8>, String> {
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("Remote server returned HTTP {}", status.as_u16()));
    }

    if let Some(len_hdr) = resp.headers().get(CONTENT_LENGTH) {
        if let Ok(len_str) = len_hdr.to_str() {
            if let Ok(len) = len_str.parse::<usize>() {
                if len > cap {
                    return Err(format!("Remote image Content-Length exceeds {cap}-byte cap"));
                }
            }
        }
    }

    let mut bytes = Vec::new();
    while let Some(chunk) = timeout_at(deadline, resp.chunk())
        .await
        .map_err(|_| "Timed out streaming remote image".to_string())?
        .map_err(|e| format!("Stream read failed: {e}"))?
    {
        if bytes.len().saturating_add(chunk.len()) > cap {
            return Err(format!("Remote image exceeded {cap}-byte cap while streaming"));
        }
        bytes.extend_from_slice(&chunk);
    }

    validate_image(&bytes).map_err(|e| format!("Invalid image data: {e}"))?;
    Ok(bytes)
}

/// Concurrently fetches up to `MAX_CONCURRENT_FETCHES` remote images under a shared total
/// deadline (`BATCH_TOTAL_TIMEOUT`) and aggregate byte cap (`MAXIMUM_MESSAGE_REMOTE_BYTES`).
pub async fn fetch_many_safe(urls: &[String]) -> (HashMap<String, Vec<u8>>, Vec<String>) {
    let mut loaded = HashMap::new();
    let mut errors = Vec::new();
    if urls.is_empty() {
        return (loaded, errors);
    }

    let sem = Arc::new(Semaphore::new(MAX_CONCURRENT_FETCHES));
    let total_bytes = Arc::new(AtomicUsize::new(0));
    let mut join_set = JoinSet::new();

    for url in urls {
        let u = url.clone();
        let sem_clone = Arc::clone(&sem);
        let total_clone = Arc::clone(&total_bytes);
        join_set.spawn(async move {
            let Ok(_permit) = sem_clone.acquire_owned().await else {
                return (u, Err("Fetch queue closed".to_string()));
            };
            let used = total_clone.load(Ordering::Relaxed);
            let remaining = MAXIMUM_MESSAGE_REMOTE_BYTES.saturating_sub(used);
            let res = fetch_one_safe(&u, remaining).await;
            if let Ok(ref bytes) = res {
                let prev = total_clone.fetch_add(bytes.len(), Ordering::Relaxed);
                if prev.saturating_add(bytes.len()) > MAXIMUM_MESSAGE_REMOTE_BYTES {
                    return (
                        u,
                        Err("Aggregate remote image byte limit exceeded for message".to_string()),
                    );
                }
            }
            (u, res)
        });
    }

    let batch_deadline = Instant::now() + BATCH_TOTAL_TIMEOUT;
    loop {
        let remaining = batch_deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            join_set.abort_all();
            errors.push("Remote image batch exceeded total 20s deadline".to_string());
            break;
        }
        match timeout(remaining, join_set.join_next()).await {
            Ok(Some(Ok((u, Ok(bytes))))) => {
                loaded.insert(u, bytes);
            }
            Ok(Some(Ok((u, Err(err))))) => {
                errors.push(format!("{u}: {err}"));
            }
            Ok(Some(Err(join_err))) => {
                errors.push(format!("Remote image worker error: {join_err}"));
            }
            Ok(None) => break,
            Err(_) => {
                join_set.abort_all();
                errors.push("Remote image batch exceeded total 20s deadline".to_string());
                break;
            }
        }
    }

    (loaded, errors)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    const PNG_1X1: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8,
        0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00,
        0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    async fn spawn_one_shot_http(raw_response: Vec<u8>) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local_addr");
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut req_buf = [0u8; 1024];
                let _ = sock.read(&mut req_buf).await;
                let _ = sock.write_all(&raw_response).await;
                let _ = sock.shutdown().await;
            }
        });
        addr
    }

    #[tokio::test]
    async fn blocks_loopback_and_private_urls_before_network() {
        let err1 = fetch_one_safe("http://127.0.0.1/img.png", MAXIMUM_IMAGE_BYTES)
            .await
            .unwrap_err();
        assert!(err1.contains("Trust Center"));

        let err2 = fetch_one_safe("http://169.254.169.254/latest/meta-data", MAXIMUM_IMAGE_BYTES)
            .await
            .unwrap_err();
        assert!(err2.contains("Trust Center"));

        let err3 = fetch_one_safe("https://localhost/logo.png", MAXIMUM_IMAGE_BYTES)
            .await
            .unwrap_err();
        assert!(err3.contains("Trust Center"));
    }

    #[tokio::test]
    async fn streaming_response_enforces_cap_and_magic_bytes() {
        // 1. Valid 1x1 PNG passes
        let mut ok_resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            PNG_1X1.len()
        )
        .into_bytes();
        ok_resp.extend_from_slice(PNG_1X1);
        let addr = spawn_one_shot_http(ok_resp).await;

        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let resp = client.get(format!("http://{addr}/ok.png")).send().await.unwrap();
        let bytes = read_and_validate_response(resp, 1024, Instant::now() + Duration::from_secs(5))
            .await
            .expect("valid png");
        assert_eq!(bytes, PNG_1X1);

        // 2. Non-image body rejected by validate_image
        let bad_resp = b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 12\r\nConnection: close\r\n\r\n<html></html>".to_vec();
        let addr2 = spawn_one_shot_http(bad_resp).await;
        let resp2 = client.get(format!("http://{addr2}/bad")).send().await.unwrap();
        let err = read_and_validate_response(resp2, 1024, Instant::now() + Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(err.contains("Invalid image data"));

        // 3. Over-cap streamed body without Content-Length rejected mid-stream
        let mut big_resp = b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nConnection: close\r\n\r\n".to_vec();
        big_resp.extend_from_slice(&vec![0x89; 2048]);
        let addr3 = spawn_one_shot_http(big_resp).await;
        let resp3 = client.get(format!("http://{addr3}/big")).send().await.unwrap();
        let err3 = read_and_validate_response(resp3, 512, Instant::now() + Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(err3.contains("exceeded 512-byte cap"));
    }
}
