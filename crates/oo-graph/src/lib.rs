pub mod client;
pub mod error;
pub mod models;

pub use client::{
    DEFAULT_GRAPH_BASE_URL, GRAPH_MAX_ATTACHMENT_BYTES, GRAPH_MAX_IMPORT_MIME_BYTES, GRAPH_MAX_BATCH_SIZE,
    GRAPH_SIMPLE_ATTACHMENT_MAX_BYTES, GraphCalendarEventUpsert, GraphClient, GraphContactUpsert,
    GraphOutgoingAttachment, GraphOutgoingMail, PermanentDeleteGuard,
};
pub use error::{GraphError, Result};
pub use models::{
    GraphAttachment, GraphBatchRequestItem, GraphBatchResponseItem, GraphCalendar,
    GraphCalendarEvent, GraphContact, GraphContactFolder, GraphDeltaPage, GraphEmailAddress,
    GraphFollowupFlag, GraphInternetHeader, GraphItemBody, GraphMailFolder, GraphMessage,
    GraphRecipient, GraphReminder, GraphSingleValueExtProp, PR_MESSAGE_SIZE_EXT_PROP,
    parse_iso8601_unix,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn graph_message_parses_pr_message_size_and_iso_timestamps() {
        let raw = r#"{
            "id": "AAMk1",
            "subject": "Quarterly Report",
            "from": { "emailAddress": { "name": "Alice", "address": "alice@contoso.com" } },
            "receivedDateTime": "2026-12-01T15:30:00Z",
            "isRead": false,
            "importance": "high",
            "flag": { "flagStatus": "flagged" },
            "body": { "contentType": "html", "content": "<p>Hi</p>" },
            "singleValueExtendedProperties": [
                { "id": "Integer 0x0E08", "value": "98765" }
            ]
        }"#;
        let msg: GraphMessage = serde_json::from_str(raw).expect("parse graph msg");
        assert_eq!(msg.pr_message_size(), 98765);
        assert_eq!(msg.parsed_importance(), 2);
        assert_eq!(msg.parsed_flag_status(), oo_domain::FlagStatus::Flagged);

        let mirror_msg = msg.to_mirror_message();
        assert_eq!(mirror_msg.size_bytes, 98765);
        assert_eq!(mirror_msg.sender_email, "alice@contoso.com");
        assert_eq!(mirror_msg.received_unix, parse_iso8601_unix("2026-12-01T15:30:00Z").unwrap());
    }

    #[tokio::test]
    async fn permanent_delete_requires_explicit_confirmation() {
        let client = GraphClient::with_base_url("http://127.0.0.1:9").unwrap();
        let err = client
            .delete_message_permanent("tok", "msg-1", PermanentDeleteGuard::NotConfirmed)
            .await
            .unwrap_err();
        assert!(matches!(err, GraphError::PermanentDeleteRefused));
    }

    #[tokio::test]
    async fn batch_chunks_25_requests_into_20_and_5_and_retries_429() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().unwrap();
        let batch_calls = Arc::new(AtomicUsize::new(0));
        let throttle_once = Arc::new(AtomicUsize::new(0));
        let bc = Arc::clone(&batch_calls);
        let to = Arc::clone(&throttle_once);

        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let bc = Arc::clone(&bc);
                let to = Arc::clone(&to);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 32 * 1024];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);

                    // First call triggers HTTP 429 with Retry-After: 0 to verify retry logic
                    if to.fetch_add(1, Ordering::SeqCst) == 0 {
                        let resp = "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 0\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                        let _ = sock.write_all(resp.as_bytes()).await;
                        let _ = sock.shutdown().await;
                        return;
                    }

                    bc.fetch_add(1, Ordering::SeqCst);
                    let body_start = req.find("\r\n\r\n").map(|i| i + 4).unwrap_or(req.len());
                    let body_json: serde_json::Value =
                        serde_json::from_str(&req[body_start..]).unwrap_or_default();
                    let reqs = body_json["requests"].as_array().cloned().unwrap_or_default();
                    assert!(reqs.len() <= GRAPH_MAX_BATCH_SIZE);

                    let responses: Vec<serde_json::Value> = reqs
                        .iter()
                        .map(|r| serde_json::json!({ "id": r["id"], "status": 200, "body": {} }))
                        .collect();
                    let out = serde_json::json!({ "responses": responses }).to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}",
                        out.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });

        let client = GraphClient::with_base_url(format!("http://{addr}")).unwrap();
        let reqs: Vec<GraphBatchRequestItem> = (1..=25)
            .map(|i| GraphBatchRequestItem {
                id: i.to_string(),
                method: "PATCH".into(),
                url: format!("/me/messages/m-{i}"),
                headers: None,
                body: Some(serde_json::json!({ "isRead": true })),
            })
            .collect();

        let res = client.execute_batch("tok", &reqs).await.expect("execute_batch");
        assert_eq!(res.len(), 25);
        // 25 items -> exactly 2 successful $batch calls (20 + 5) after 1 initial 429 retry
        assert_eq!(batch_calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn large_attachment_uses_draft_upload_session_and_send() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().unwrap();
        let created_draft = Arc::new(AtomicUsize::new(0));
        let created_session = Arc::new(AtomicUsize::new(0));
        let put_chunks = Arc::new(AtomicUsize::new(0));
        let sent_draft = Arc::new(AtomicUsize::new(0));

        let cd = Arc::clone(&created_draft);
        let cs = Arc::clone(&created_session);
        let pc = Arc::clone(&put_chunks);
        let sd = Arc::clone(&sent_draft);

        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let cd = Arc::clone(&cd);
                let cs = Arc::clone(&cs);
                let pc = Arc::clone(&pc);
                let sd = Arc::clone(&sd);
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut buf = [0u8; 65536];
                    // Read HTTP headers first
                    let header_end = loop {
                        let n = sock.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        raw.extend_from_slice(&buf[..n]);
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos + 4;
                        }
                    };
                    let hdr_str = String::from_utf8_lossy(&raw[..header_end]).into_owned();
                    let content_len: usize = hdr_str
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            if k.eq_ignore_ascii_case("content-length") {
                                v.trim().parse().ok()
                            } else {
                                None
                            }
                        })
                        .unwrap_or(0);
                    while raw.len() < header_end + content_len {
                        let n = sock.read(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        raw.extend_from_slice(&buf[..n]);
                    }
                    let req_line = hdr_str.lines().next().unwrap_or("");
                    let (status, body) = if req_line.starts_with("POST /me/messages HTTP") {
                        cd.fetch_add(1, Ordering::SeqCst);
                        ("201 Created", r#"{"id":"draft-99"}"#.to_string())
                    } else if req_line.contains("/attachments/createUploadSession") {
                        cs.fetch_add(1, Ordering::SeqCst);
                        (
                            "200 OK",
                            format!(r#"{{"uploadUrl":"http://{addr}/upload-chunk"}}"#),
                        )
                    } else if req_line.starts_with("PUT /upload-chunk") {
                        assert!(hdr_str.to_ascii_lowercase().contains("content-range: bytes "));
                        assert!(!hdr_str.to_ascii_lowercase().contains("authorization:"));
                        pc.fetch_add(1, Ordering::SeqCst);
                        ("201 Created", r#"{}"#.to_string())
                    } else if req_line.starts_with("POST /me/messages/draft-99/send") {
                        sd.fetch_add(1, Ordering::SeqCst);
                        ("202 Accepted", String::new())
                    } else {
                        ("404 Not Found", String::new())
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });

        let client = GraphClient::with_base_url(format!("http://{addr}")).unwrap();
        // 3.5 MiB attachment -> triggers upload session with 2 chunks (3.2 MiB + 0.3 MiB)
        let big_data = vec![0xABu8; 3 * 1024 * 1024 + 512 * 1024];
        client
            .send_mail(
                "tok",
                &GraphOutgoingMail {
                    to: vec!["alice@example.com".into()],
                    cc: vec![],
                    bcc: vec!["secret@example.com".into()],
                    subject: "Big file".into(),
                    body_html: "<p>Attached</p>".into(),
                    body_content_type: "HTML".into(),
                    importance: "high".into(),
                    attachments: vec![GraphOutgoingAttachment {
                        filename: "report.pdf".into(),
                        mime_type: "application/pdf".into(),
                        content_id: None,
                        data: big_data,
                    }],
                },
            )
            .await
            .expect("send large mail");

        assert_eq!(created_draft.load(Ordering::SeqCst), 1);
        assert_eq!(created_session.load(Ordering::SeqCst), 1);
        assert_eq!(put_chunks.load(Ordering::SeqCst), 2);
        assert_eq!(sent_draft.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn import_mime_and_copy_message_work() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().unwrap();
        let saw_text_plain = Arc::new(AtomicUsize::new(0));
        let saw_patch_read = Arc::new(AtomicUsize::new(0));
        let saw_copy = Arc::new(AtomicUsize::new(0));
        let stp = Arc::clone(&saw_text_plain);
        let spr = Arc::clone(&saw_patch_read);
        let sc = Arc::clone(&saw_copy);

        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let stp = Arc::clone(&stp);
                let spr = Arc::clone(&spr);
                let sc = Arc::clone(&sc);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 32 * 1024];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let line = req.lines().next().unwrap_or("");
                    let (status, body) = if line.starts_with("POST /me/mailFolders/f1/messages ") {
                        if req.to_ascii_lowercase().contains("content-type: text/plain") {
                            stp.fetch_add(1, Ordering::SeqCst);
                        }
                        ("201 Created", r#"{"id":"imp-77"}"#)
                    } else if line.starts_with("PATCH /me/messages/imp-77 ") {
                        spr.fetch_add(1, Ordering::SeqCst);
                        ("200 OK", r#"{}"#)
                    } else if line.starts_with("POST /me/messages/imp-77/copy ") {
                        sc.fetch_add(1, Ordering::SeqCst);
                        ("201 Created", r#"{"id":"cpy-88"}"#)
                    } else {
                        ("404 Not Found", r#"{}"#)
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });

        let client = GraphClient::with_base_url(format!("http://{addr}")).unwrap();
        let id = client
            .import_mime_message("tok", "f1", b"Subject: Hi\r\n\r\nBody", true)
            .await
            .expect("import_mime_message");
        assert_eq!(id, "imp-77");
        let copy_id = client
            .copy_message("tok", "imp-77", "f2")
            .await
            .expect("copy_message");
        assert_eq!(copy_id, "cpy-88");
        assert_eq!(saw_text_plain.load(Ordering::SeqCst), 1);
        assert_eq!(saw_patch_read.load(Ordering::SeqCst), 1);
        assert_eq!(saw_copy.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn reminders_view_dismiss_and_snooze_work() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().unwrap();
        let dismissed = Arc::new(AtomicUsize::new(0));
        let snoozed = Arc::new(AtomicUsize::new(0));
        let dm = Arc::clone(&dismissed);
        let sn = Arc::clone(&snoozed);

        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let dm = Arc::clone(&dm);
                let sn = Arc::clone(&sn);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 16 * 1024];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let line = req.lines().next().unwrap_or("");
                    let (status, body) = if line.starts_with("GET /me/reminderView(") {
                        (
                            "200 OK",
                            r#"{"value":[{"eventId":"ev-42","changeKey":"ck1","eventSubject":"Dentist","eventLocation":{"displayName":"Downtown"},"eventStartTime":{"dateTime":"2026-12-03T18:00:00"},"eventEndTime":{"dateTime":"2026-12-03T19:00:00"},"reminderFireTime":{"dateTime":"2026-12-03T17:45:00"}}]}"#,
                        )
                    } else if line.starts_with("POST /me/events/ev-42/dismissReminder") {
                        dm.fetch_add(1, Ordering::SeqCst);
                        ("200 OK", "{}")
                    } else if line.starts_with("POST /me/events/ev-42/snoozeReminder") {
                        sn.fetch_add(1, Ordering::SeqCst);
                        ("200 OK", "{}")
                    } else {
                        ("404 Not Found", "{}")
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });

        let client = GraphClient::with_base_url(format!("http://{addr}")).unwrap();
        let list = client
            .list_reminders(
                "tok",
                "ms:me",
                "me@hotmail.com",
                "2026-11-03T00:00:00Z",
                "2026-12-04T00:00:00Z",
            )
            .await
            .expect("list_reminders");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].subject, "Dentist");
        assert_eq!(list[0].location, "Downtown");
        assert!(list[0].fire_time_unix > 0);

        client
            .snooze_reminder("tok", "ev-42", "2026-12-03T18:00:00Z")
            .await
            .expect("snooze");
        client
            .dismiss_reminder("tok", "ev-42")
            .await
            .expect("dismiss");
        assert_eq!(snoozed.load(Ordering::SeqCst), 1);
        assert_eq!(dismissed.load(Ordering::SeqCst), 1);
    }
}
