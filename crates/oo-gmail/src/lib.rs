pub mod client;
pub mod error;
pub mod mime;

pub use client::{
    DEFAULT_GMAIL_BASE_URL, GmailClient, GmailHeader, GmailHistoryMessageEvent, GmailHistoryPage,
    GmailAttachmentPart, GmailHistoryRecord, GmailLabel, GmailMessage, GmailMessageListPage, GmailMessageStub,
    GmailPartBody, GmailPayloadPart, decode_gmail_b64url,
};
pub use error::{GmailError, Result};
pub use mime::{GMAIL_MAX_MIME_BYTES, MimeAttachment, OutgoingMimeMessage, build_rfc2822_mime, ensure_gmail_size};

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn mime_builder_handles_inline_cid_attachments_header_injection_and_25mb_cap() {
        let msg = OutgoingMimeMessage {
            from: "Alice <alice@example.com>".into(),
            to: vec!["friend@example.com".into()],
            cc: vec![],
            bcc: vec![],
            subject: "Hello — UTF-8 Subject".into(),
            in_reply_to: None,
            references: None,
            body_text: Some("Plain body".into()),
            body_html: Some("<p>HTML <img src=\"cid:pic1@oo\"></p>".into()),
            attachments: vec![
                MimeAttachment {
                    filename: "pic1.png".into(),
                    mime_type: "image/png".into(),
                    content_id: Some("pic1@oo".into()),
                    data: vec![0x89, 0x50, 0x4E, 0x47],
                },
                MimeAttachment {
                    filename: "report.pdf".into(),
                    mime_type: "application/pdf".into(),
                    content_id: None,
                    data: b"%PDF-1.4".to_vec(),
                },
            ],
        };

        let raw = build_rfc2822_mime(&msg).expect("build mime");
        let text = String::from_utf8(raw).expect("ascii mime");
        assert!(text.contains("MIME-Version: 1.0"));
        assert!(text.contains("Subject: =?UTF-8?B?"));
        assert!(text.contains("multipart/mixed"));
        assert!(text.contains("multipart/related"));
        assert!(text.contains("multipart/alternative"));
        assert!(text.contains("Content-ID: <pic1@oo>"));
        assert!(text.contains("Content-Disposition: attachment; filename=\"report.pdf\""));

        // Header injection rejected
        let mut injected = msg.clone();
        injected.subject = "Evil\r\nBcc: attacker@evil.test".into();
        assert!(matches!(
            build_rfc2822_mime(&injected),
            Err(GmailError::HeaderInjection)
        ));

        // building has no size cap (EML export, PST transfers); Gmail uploads check the 25 MB limit
        let mut huge = msg;
        huge.attachments = vec![MimeAttachment {
            filename: "huge.bin".into(),
            mime_type: "application/octet-stream".into(),
            content_id: None,
            data: vec![0u8; 20 * 1024 * 1024], // base64 expands > 26 MB -> exceeds 25 MB limit!
        }];
        let raw = build_rfc2822_mime(&huge).expect("large messages build");
        assert!(raw.len() > GMAIL_MAX_MIME_BYTES);
        assert!(matches!(ensure_gmail_size(&raw), Err(GmailError::MessageTooLarge { .. })));
        assert!(ensure_gmail_size(&raw[..1024]).is_ok());
    }

    #[test]
    fn gmail_message_converts_to_mirror_message() {
        let html_b64 = URL_SAFE_NO_PAD.encode("<p>Hello Gmail</p>");
        let raw = format!(
            r#"{{
                "id": "gm-1",
                "threadId": "th-1",
                "labelIds": ["INBOX", "STARRED"],
                "internalDate": "1767225600000",
                "sizeEstimate": 4321,
                "payload": {{
                    "mimeType": "multipart/alternative",
                    "headers": [
                        {{ "name": "From", "value": "Bob <bob@gmail.com>" }},
                        {{ "name": "To", "value": "alice@example.com" }},
                        {{ "name": "Subject", "value": "Test Gmail Sync" }},
                        {{ "name": "Message-ID", "value": "<gm-1@mail.gmail.com>" }}
                    ],
                    "parts": [
                        {{ "mimeType": "text/html", "body": {{ "data": "{html_b64}" }} }}
                    ]
                }}
            }}"#
        );
        let msg: GmailMessage = serde_json::from_str(&raw).expect("parse gmail msg");
        let m = msg.to_mirror_message();
        assert_eq!(m.remote_id, "gm-1");
        assert_eq!(m.sender_name, "Bob");
        assert_eq!(m.sender_email, "bob@gmail.com");
        assert_eq!(m.subject, "Test Gmail Sync");
        assert!(m.is_read);
        assert_eq!(m.flag_status, oo_domain::FlagStatus::Flagged);
        assert_eq!(m.body_html.as_deref(), Some("<p>Hello Gmail</p>"));
        assert_eq!(m.received_unix, 1_767_225_600);
    }

    #[test]
    fn gmail_attachment_parts_and_history_labels_parse() {
        let raw = r#"{
            "id": "m1", "labelIds": ["INBOX"], "internalDate": "1767225600000",
            "payload": { "mimeType": "multipart/mixed", "parts": [
                { "mimeType": "multipart/related", "parts": [
                    { "mimeType": "text/html", "body": { "data": "PHA-aGk8L3A-" } },
                    { "mimeType": "image/png", "filename": "",
                      "headers": [{ "name": "Content-ID", "value": "<logo@x>" },
                                  { "name": "Content-Disposition", "value": "inline" }],
                      "body": { "data": "AQID" } } ] },
                { "mimeType": "application/pdf", "filename": "report.pdf",
                  "headers": [{ "name": "Content-Disposition", "value": "attachment; filename=report.pdf" }],
                  "body": { "attachmentId": "att-9", "size": 99999 } } ] }
        }"#;
        let msg: GmailMessage = serde_json::from_str(raw).unwrap();
        let parts = msg.attachment_parts();
        assert_eq!(parts.len(), 2);
        assert!(parts[0].inline);
        assert_eq!(parts[0].content_id.as_deref(), Some("logo@x"));
        assert_eq!(parts[0].data.as_deref(), Some(&[1u8, 2, 3][..]));
        assert_eq!(parts[0].filename, "attachment.png");
        assert!(!parts[1].inline);
        assert_eq!(parts[1].filename, "report.pdf");
        assert_eq!(parts[1].attachment_id.as_deref(), Some("att-9"));
        assert_eq!(msg.internal_unix(), Some(1_767_225_600));

        let hist: GmailHistoryPage = serde_json::from_str(
            r#"{"history":[{"id":"5","labelsAdded":[{"message":{"id":"a"},"labelIds":["STARRED"]}],
                "labelsRemoved":[{"message":{"id":"b"},"labelIds":["INBOX"]}],
                "messagesDeleted":[{"message":{"id":"c"}}]}],"historyId":"7"}"#,
        )
        .unwrap();
        let ids: Vec<&str> = hist.history[0].message_ids().collect();
        assert_eq!(ids, ["c", "a", "b"]);
    }

    #[tokio::test]
    async fn gmail_client_sends_encoded_raw_message() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().unwrap();

        tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = vec![0u8; 16 * 1024];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                assert!(req.contains("POST /users/me/messages/send"));
                assert!(req.contains("\"raw\""));
                let body = r#"{"id":"sent-42","threadId":"th-42"}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.shutdown().await;
            }
        });

        let client = GmailClient::with_base_url(format!("http://{addr}")).unwrap();
        let stub = client
            .send_message(
                "tok",
                &OutgoingMimeMessage {
                    from: "me@gmail.com".into(),
                    to: vec!["you@example.com".into()],
                    subject: "Hello".into(),
                    body_text: Some("Hi there".into()),
                    ..Default::default()
                },
            )
            .await
            .expect("send_message");
        assert_eq!(stub.id, "sent-42");
    }

    #[tokio::test]
    async fn gmail_client_imports_mime_with_unread_label() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().unwrap();

        tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = vec![0u8; 16 * 1024];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                assert!(req.contains("POST /users/me/messages/import?internalDateSource=dateHeader&neverMarkSpam=true"));
                assert!(req.contains("\"UNREAD\""));
                let body = r#"{"id":"imp-gm-1","threadId":"th-gm-1"}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.shutdown().await;
            }
        });

        let client = GmailClient::with_base_url(format!("http://{addr}")).unwrap();
        let stub = client
            .import_mime_message("tok", b"Subject: Archived\r\n\r\nHello", &["Label_1"], false)
            .await
            .expect("import_mime_message");
        assert_eq!(stub.id, "imp-gm-1");
    }
}
