use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant as StdInstant};

use oo_html::{MAXIMUM_IMAGE_BYTES, is_public_ip, parse_safe_remote_image_url, validate_image};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::header::{ACCEPT, CONTENT_LENGTH, LOCATION, USER_AGENT};
use reqwest::redirect::Policy;
use tokio::net::lookup_host;
use tokio::sync::{Semaphore, watch};
use tokio::task::JoinSet;
use tokio::time::{Instant, timeout, timeout_at};
use url::Url;

const ACCEPTED_IMAGE_TYPES: &str = "image/webp,image/png,image/jpeg,image/gif;q=0.9,image/*;q=0.5";
const MAX_CONCURRENT_FETCHES: usize = 12;
const PER_HOP_TIMEOUT: Duration = Duration::from_secs(6);
const PER_URL_TIMEOUT: Duration = Duration::from_secs(12);
const BATCH_TOTAL_TIMEOUT: Duration = Duration::from_secs(20);
pub const MAXIMUM_MESSAGE_REMOTE_BYTES: usize = 32 * 1024 * 1024;
const MAX_REDIRECTS: usize = 3;

const DNS_CACHE_TTL: Duration = Duration::from_secs(60);
const MAX_DNS_CACHE_HOSTS: usize = 256;
const NEGATIVE_CACHE_TTL: Duration = Duration::from_secs(60);
const MAX_REMOTE_CACHE_ENTRIES: usize = 512;
const MAX_REMOTE_CACHE_BYTES: usize = 64 * 1024 * 1024;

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

/// Custom DNS resolver for the shared remote-image `reqwest::Client`.
///
/// Resolves via `tokio::net::lookup_host`, strips all private/loopback/link-local/0.0.0.0
/// addresses (`is_public_ip`), and caches verified public IPs briefly (60s) so multi-image
/// newsletters reuse both DNS results and HTTP/2 + TLS connections without any DNS rebinding.
struct PublicOnlyDnsResolver {
    cache: Mutex<HashMap<String, (Vec<SocketAddr>, StdInstant)>>,
}

impl PublicOnlyDnsResolver {
    fn new() -> Self {
        Self {
            cache: Mutex::new(HashMap::new()),
        }
    }
}

impl Resolve for PublicOnlyDnsResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_ascii_lowercase();
        let now = StdInstant::now();
        if let Ok(guard) = self.cache.lock() {
            if let Some((addrs, exp)) = guard.get(&host) {
                if *exp > now && !addrs.is_empty() {
                    let iter: Addrs = Box::new(addrs.clone().into_iter());
                    return Box::pin(std::future::ready(Ok(iter)));
                }
            }
        }
        Box::pin(async move {
            let resolved = timeout(Duration::from_secs(4), lookup_host((host.as_str(), 0)))
                .await
                .map_err(|_| {
                    Box::new(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "DNS lookup timed out",
                    )) as Box<dyn std::error::Error + Send + Sync>
                })??;
            let public_addrs: Vec<SocketAddr> = resolved
                .filter(|a| is_public_ip(a.ip()))
                .collect();
            if public_addrs.is_empty() {
                return Err(Box::new(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "Blocked: host resolved only to non-public/filtered IP",
                )) as Box<dyn std::error::Error + Send + Sync>);
            }
            if let Some(resolver) = SHARED_DNS.get() {
                if let Ok(mut guard) = resolver.cache.lock() {
                    if guard.len() >= MAX_DNS_CACHE_HOSTS {
                        let now2 = StdInstant::now();
                        guard.retain(|_, (_, exp)| *exp > now2);
                        if guard.len() >= MAX_DNS_CACHE_HOSTS {
                            guard.clear();
                        }
                    }
                    guard.insert(host, (public_addrs.clone(), StdInstant::now() + DNS_CACHE_TTL));
                }
            }
            let iter: Addrs = Box::new(public_addrs.into_iter());
            Ok(iter)
        })
    }
}

static SHARED_DNS: OnceLock<Arc<PublicOnlyDnsResolver>> = OnceLock::new();
static SHARED_HTTP_CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();

fn shared_http_client() -> Result<&'static reqwest::Client, String> {
    SHARED_HTTP_CLIENT
        .get_or_init(|| {
            let dns = Arc::clone(
                SHARED_DNS.get_or_init(|| Arc::new(PublicOnlyDnsResolver::new())),
            );
            reqwest::Client::builder()
                .redirect(Policy::none())
                .no_proxy()
                .dns_resolver(dns)
                .connect_timeout(Duration::from_secs(4))
                .pool_max_idle_per_host(8)
                .pool_idle_timeout(Duration::from_secs(60))
                .build()
                .map_err(|e| format!("HTTP client build failed: {e}"))
        })
        .as_ref()
        .map_err(Clone::clone)
}

#[derive(Debug, Clone)]
pub struct ValidatedRemoteImage {
    pub mime_type: &'static str,
    pub bytes: Arc<Vec<u8>>,
    pub width: u32,
    pub height: u32,
}

impl ValidatedRemoteImage {
    pub fn preview_pixels(&self) -> i64 {
        i64::from(self.width)
            .saturating_mul(i64::from(self.height))
            .max(1)
    }
}

enum RemoteCacheEntry {
    Ok(ValidatedRemoteImage),
    Failed {
        err: String,
        expires_at: StdInstant,
    },
}

#[derive(Default)]
struct RemoteCacheInner {
    lru: VecDeque<String>,
    entries: HashMap<String, RemoteCacheEntry>,
    total_bytes: usize,
    /// Maps an in-flight URL to a completion `watch` channel (`false` -> `true` on finish/drop).
    /// Using `watch::Sender<bool>` avoids the lost-wakeup race inherent in `Notify::notify_waiters`.
    in_flight: HashMap<String, watch::Sender<bool>>,
}

/// Cross-message LRU cache + in-flight deduplicator for validated remote email images.
pub struct RemoteImageCache {
    inner: Mutex<RemoteCacheInner>,
    semaphore: Arc<Semaphore>,
}

impl Default for RemoteImageCache {
    fn default() -> Self {
        Self::new()
    }
}

impl RemoteImageCache {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(RemoteCacheInner::default()),
            semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_FETCHES)),
        }
    }

    pub fn clear(&self) {
        let mut g = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        g.lru.clear();
        g.entries.clear();
        g.total_bytes = 0;
    }

    /// Fast synchronous lookup (returns `Some(Ok(..))` or `Some(Err(..))` on unexpired negative hit).
    pub fn get_cached(&self, url: &str) -> Option<Result<ValidatedRemoteImage, String>> {
        let mut g = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let res = match g.entries.get(url)? {
            RemoteCacheEntry::Ok(img) => Some(Ok(img.clone())),
            RemoteCacheEntry::Failed { err, expires_at } => {
                if *expires_at > StdInstant::now() {
                    Some(Err(err.clone()))
                } else {
                    None
                }
            }
        };
        if res.is_some() {
            if g.lru.back().map(String::as_str) != Some(url) {
                g.lru.retain(|k| k != url);
                g.lru.push_back(url.to_string());
            }
            return res;
        }
        // Expired negative entry: remove it so caller can retry.
        g.entries.remove(url);
        g.lru.retain(|k| k != url);
        None
    }

    fn insert_entry(&self, url: String, entry: RemoteCacheEntry) {
        let mut g = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let entry_bytes = match &entry {
            RemoteCacheEntry::Ok(img) => img.bytes.len(),
            RemoteCacheEntry::Failed { .. } => 0,
        };
        if let Some(old) = g.entries.remove(&url) {
            if let RemoteCacheEntry::Ok(old_img) = old {
                g.total_bytes = g.total_bytes.saturating_sub(old_img.bytes.len());
            }
            g.lru.retain(|k| k != &url);
        }
        while g.lru.len() >= MAX_REMOTE_CACHE_ENTRIES
            || (g.total_bytes.saturating_add(entry_bytes) > MAX_REMOTE_CACHE_BYTES
                && !g.lru.is_empty())
        {
            if let Some(evicted_key) = g.lru.pop_front() {
                if let Some(RemoteCacheEntry::Ok(evicted)) = g.entries.remove(&evicted_key) {
                    g.total_bytes = g.total_bytes.saturating_sub(evicted.bytes.len());
                }
            }
        }
        g.total_bytes = g.total_bytes.saturating_add(entry_bytes);
        g.lru.push_back(url.clone());
        g.entries.insert(url, entry);
    }

    /// Returns a cached validated image or fetches it once (deduplicating concurrent requests).
    pub async fn get_or_fetch(
        &self,
        url: &str,
        max_bytes: usize,
    ) -> Result<ValidatedRemoteImage, String> {
        loop {
            if let Some(hit) = self.get_cached(url) {
                return hit;
            }
            let waiter = {
                let mut g = self
                    .inner
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if let Some(existing) = g.entries.get(url) {
                    match existing {
                        RemoteCacheEntry::Ok(img) => return Ok(img.clone()),
                        RemoteCacheEntry::Failed { err, expires_at }
                            if *expires_at > StdInstant::now() =>
                        {
                            return Err(err.clone());
                        }
                        _ => {
                            g.entries.remove(url);
                            g.lru.retain(|k| k != url);
                        }
                    }
                }
                if let Some(tx) = g.in_flight.get(url) {
                    Some(tx.subscribe())
                } else {
                    let (tx, _rx) = watch::channel(false);
                    g.in_flight.insert(url.to_string(), tx);
                    None
                }
            };

            if let Some(mut rx) = waiter {
                // Returns immediately if the fetcher already sent `true` or dropped the sender.
                let _ = rx.wait_for(|done| *done).await;
                continue;
            }

            // Guard ensures `in_flight` is always cleaned up and waiters woken even on task abort.
            struct InFlightGuard<'a> {
                inner: &'a Mutex<RemoteCacheInner>,
                url: String,
            }
            impl Drop for InFlightGuard<'_> {
                fn drop(&mut self) {
                    let tx = {
                        let mut g = self
                            .inner
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        g.in_flight.remove(&self.url)
                    };
                    if let Some(tx) = tx {
                        let _ = tx.send(true);
                    }
                }
            }
            let _guard = InFlightGuard {
                inner: &self.inner,
                url: url.to_string(),
            };

            let fetch_result = async {
                let _permit = self
                    .semaphore
                    .acquire()
                    .await
                    .map_err(|_| "Remote image fetch queue closed".to_string())?;
                fetch_one_validated(url, max_bytes).await
            }
            .await;

            match &fetch_result {
                Ok(img) => {
                    self.insert_entry(url.to_string(), RemoteCacheEntry::Ok(img.clone()));
                }
                Err(err) => {
                    self.insert_entry(
                        url.to_string(),
                        RemoteCacheEntry::Failed {
                            err: err.clone(),
                            expires_at: StdInstant::now() + NEGATIVE_CACHE_TTL,
                        },
                    );
                }
            }

            drop(_guard);
            return fetch_result;
        }
    }
}

/// Fetches a single remote image safely and returns validated bytes + metadata:
/// - Validates URL scheme/host/default port before any network/DNS touch
/// - Resolves DNS through [`PublicOnlyDnsResolver`] which rejects private/loopback/link-local/0.0.0.0
///   addresses (SSRF & AdGuard filter guard) and pins the resolved IP inside reqwest
/// - Reuses the shared pooled `reqwest::Client` (HTTP/2 + TLS keep-alive)
/// - Manually validates up to 3 redirects under a shared per-URL deadline
/// - Caps response size at 8 MB (and caller's remaining aggregate byte budget) and validates image magic bytes + dimensions
pub async fn fetch_one_validated(
    raw_url: &str,
    max_bytes: usize,
) -> Result<ValidatedRemoteImage, String> {
    let cap = max_bytes.min(MAXIMUM_IMAGE_BYTES);
    if cap == 0 {
        return Err("Message remote image byte budget exhausted".to_string());
    }

    let deadline = Instant::now() + PER_URL_TIMEOUT;
    let mut current: Url = parse_safe_remote_image_url(raw_url)
        .ok_or_else(|| "URL rejected by Trust Center policy".to_string())?;
    let client = shared_http_client()?;

    for redirect_hop in 0..=MAX_REDIRECTS {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("Remote image fetch timed out".to_string());
        }

        let resp = timeout_at(
            deadline,
            client
                .get(current.clone())
                .timeout(PER_HOP_TIMEOUT.min(remaining))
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

        let (bytes, info) = read_and_validate_response(resp, cap, deadline).await?;
        return Ok(ValidatedRemoteImage {
            mime_type: info.mime_type,
            bytes: Arc::new(bytes),
            width: info.width,
            height: info.height,
        });
    }

    Err("Exceeded maximum redirects".to_string())
}

#[allow(dead_code)]
pub async fn fetch_one_safe(raw_url: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    let img = fetch_one_validated(raw_url, max_bytes).await?;
    Ok((*img.bytes).clone())
}

async fn read_and_validate_response(
    mut resp: reqwest::Response,
    cap: usize,
    deadline: Instant,
) -> Result<(Vec<u8>, oo_html::ImageInfo), String> {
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

    let info = validate_image(&bytes).map_err(|e| format!("Invalid image data: {e}"))?;
    Ok((bytes, info))
}

/// Concurrently fetches up to `MAX_CONCURRENT_FETCHES` remote images under a shared total
/// deadline (`BATCH_TOTAL_TIMEOUT`) and aggregate byte cap (`MAXIMUM_MESSAGE_REMOTE_BYTES`).
#[allow(dead_code)]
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
        let (bytes, _info) =
            read_and_validate_response(resp, 1024, Instant::now() + Duration::from_secs(5))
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

    #[tokio::test]
    async fn concurrent_in_flight_dedup_never_loses_wakeup() {
        let cache = Arc::new(RemoteImageCache::new());
        // Spawn 16 concurrent callers requesting the same blocked URL simultaneously;
        // every waiter must observe completion promptly without hanging.
        let mut set = JoinSet::new();
        for _ in 0..16 {
            let c = Arc::clone(&cache);
            set.spawn(async move {
                c.get_or_fetch("http://127.0.0.1/dup-test.png", MAXIMUM_IMAGE_BYTES)
                    .await
            });
        }
        let finished = timeout(Duration::from_secs(3), async {
            let mut errs = 0usize;
            while let Some(res) = set.join_next().await {
                assert!(res.expect("task joined").is_err());
                errs += 1;
            }
            errs
        })
        .await
        .expect("concurrent waiters must not hang on lost wakeup");
        assert_eq!(finished, 16);
    }
}
