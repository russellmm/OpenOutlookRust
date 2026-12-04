use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::time::{Instant, timeout_at};
use url::Url;

use crate::error::{AuthError, Result};

const MAX_CALLBACK_REQUEST_BYTES: usize = 16 * 1024;

/// Localhost-only ephemeral HTTP callback server for desktop OAuth 2.0 PKCE redirects
/// (RFC 8252 §7.3 loopback interface redirection).
///
/// Supports both `127.0.0.1` (Google desktop default) and `localhost` with dual IPv4/IPv6
/// listening (Microsoft Entra ID "Mobile and desktop applications" `http://localhost` default).
pub struct LoopbackServer {
    listener_v4: TcpListener,
    listener_v6: Option<TcpListener>,
    addr: SocketAddr,
    redirect_host: String,
    callback_path: String,
}

impl LoopbackServer {
    /// Binds an OS-assigned ephemeral port on `127.0.0.1:0`.
    pub async fn bind(callback_path: impl Into<String>) -> Result<Self> {
        Self::bind_with_host("127.0.0.1", callback_path).await
    }

    /// Binds an ephemeral port advertising `http://localhost:<port><path>` (for Microsoft Entra ID).
    /// Listens on both `127.0.0.1:<port>` and (best-effort) `[::1]:<port>` so browser redirects
    /// succeed regardless of whether `localhost` resolves to IPv4 or IPv6.
    pub async fn bind_localhost(callback_path: impl Into<String>) -> Result<Self> {
        Self::bind_with_host("localhost", callback_path).await
    }

    async fn bind_with_host(
        redirect_host: &str,
        callback_path: impl Into<String>,
    ) -> Result<Self> {
        let mut path = callback_path.into();
        if !path.starts_with('/') {
            path.insert(0, '/');
        }
        let listener_v4 = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener_v4.local_addr()?;
        let listener_v6 = if redirect_host == "localhost" {
            TcpListener::bind((std::net::Ipv6Addr::LOCALHOST, addr.port()))
                .await
                .ok()
        } else {
            None
        };
        Ok(Self {
            listener_v4,
            listener_v6,
            addr,
            redirect_host: redirect_host.to_string(),
            callback_path: path,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn redirect_uri(&self) -> String {
        format!(
            "http://{}:{}{}",
            self.redirect_host,
            self.addr.port(),
            self.callback_path
        )
    }

    async fn accept_next(&self) -> std::io::Result<tokio::net::TcpStream> {
        if let Some(ref v6) = self.listener_v6 {
            tokio::select! {
                res = self.listener_v4.accept() => res.map(|(s, _)| s),
                res = v6.accept() => res.map(|(s, _)| s),
            }
        } else {
            self.listener_v4.accept().await.map(|(s, _)| s)
        }
    }

    /// Waits for the browser redirect carrying `?code=...&state=...` until `wait_timeout`.
    ///
    /// Ignores stray browser requests (such as `/favicon.ico`) until the callback path arrives.
    pub async fn wait_for_code(
        self,
        expected_state: &str,
        wait_timeout: Duration,
    ) -> Result<String> {
        let deadline = Instant::now() + wait_timeout;
        loop {
            let mut socket = timeout_at(deadline, self.accept_next())
                .await
                .map_err(|_| AuthError::LoopbackTimeout {
                    seconds: wait_timeout.as_secs(),
                })??;

            let mut buf = vec![0u8; MAX_CALLBACK_REQUEST_BYTES];
            let n = timeout_at(deadline, socket.read(&mut buf))
                .await
                .map_err(|_| AuthError::LoopbackTimeout {
                    seconds: wait_timeout.as_secs(),
                })??;
            if n == 0 {
                continue;
            }

            let req_text = String::from_utf8_lossy(&buf[..n]);
            let Some(request_line) = req_text.lines().next() else {
                write_http_response(&mut socket, 400, "Bad Request", "Invalid OAuth callback.")
                    .await;
                continue;
            };
            let mut parts = request_line.split_whitespace();
            let method = parts.next().unwrap_or("");
            let target = parts.next().unwrap_or("");
            if method != "GET" {
                write_http_response(&mut socket, 405, "Method Not Allowed", "GET required.").await;
                continue;
            }

            let full = format!("http://127.0.0.1{target}");
            let Ok(parsed) = Url::parse(&full) else {
                write_http_response(&mut socket, 400, "Bad Request", "Malformed URL.").await;
                continue;
            };

            if parsed.path() != self.callback_path {
                write_http_response(&mut socket, 404, "Not Found", "Not found.").await;
                continue;
            }

            let params: HashMap<String, String> = parsed
                .query_pairs()
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect();

            if let Some(err) = params.get("error") {
                let desc = params
                    .get("error_description")
                    .cloned()
                    .unwrap_or_else(|| "Authorization was cancelled or denied.".to_string());
                let safe_err = escape_html(err);
                let safe_desc = escape_html(&desc);
                write_http_response(
                    &mut socket,
                    200,
                    "OK",
                    &format!("Sign-in failed ({safe_err}): {safe_desc}. You may close this browser tab and return to OpenOutlook."),
                )
                .await;
                return Err(AuthError::OAuthDenied {
                    error: err.clone(),
                    description: desc,
                });
            }

            let got_state = params.get("state").map(String::as_str).unwrap_or("");
            if !constant_time_eq(got_state.as_bytes(), expected_state.as_bytes()) {
                write_http_response(
                    &mut socket,
                    400,
                    "Bad Request",
                    "OAuth state mismatch. Please restart sign-in from OpenOutlook.",
                )
                .await;
                return Err(AuthError::StateMismatch);
            }

            let Some(code) = params.get("code").filter(|c| !c.is_empty()) else {
                write_http_response(
                    &mut socket,
                    400,
                    "Bad Request",
                    "Missing authorization code in callback.",
                )
                .await;
                return Err(AuthError::OAuthDenied {
                    error: "missing_code".into(),
                    description: "OAuth callback did not contain a code parameter".into(),
                });
            };

            write_http_response(
                &mut socket,
                200,
                "OK",
                "Sign-in complete! You may close this browser tab and return to OpenOutlook.",
            )
            .await;
            return Ok(code.clone());
        }
    }
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

async fn write_http_response(
    socket: &mut tokio::net::TcpStream,
    status: u16,
    reason: &str,
    message: &str,
) {
    let body = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>OpenOutlook Sign-In</title>\
         <style>body{{font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;\
         margin:48px auto;max-width:480px;color:#201f1e;line-height:1.5;text-align:center}}</style>\
         </head><body><h2>OpenOutlook</h2><p>{message}</p></body></html>"
    );
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\n\
         Cache-Control: no-store\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = socket.write_all(resp.as_bytes()).await;
    let _ = socket.shutdown().await;
}
