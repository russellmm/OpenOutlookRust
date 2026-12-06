use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use openpst_rs::{ImportAttachment, ImportMessage, ImportRecipient, Pst};

/// Builds a valid uncompressed RGBA PNG of `(width, height)` with a simple geometric gradient/stripe pattern.
/// Used for self-contained inline `cid:` test images without external binary assets.
fn make_test_png(width: u32, height: u32, start_rgb: [u8; 3], end_rgb: [u8; 3]) -> Vec<u8> {
    let [r0, g0, b0] = start_rgb;
    let [r1, g1, b1] = end_rgb;
    let mut raw = Vec::with_capacity((height as usize) * (1 + (width as usize) * 4));
    for y in 0..height {
        raw.push(0); // filter type 0 (None)
        for x in 0..width {
            let t = (x as f32) / (width.max(1) as f32);
            let stripe = ((x / 16 + y / 16) % 2) as f32 * 0.08;
            let f = (t + stripe).clamp(0.0, 1.0);
            let r = (r0 as f32 * (1.0 - f) + r1 as f32 * f) as u8;
            let g = (g0 as f32 * (1.0 - f) + g1 as f32 * f) as u8;
            let b = (b0 as f32 * (1.0 - f) + b1 as f32 * f) as u8;
            // Subtle white frame border
            let border = x < 2 || y < 2 || x + 2 >= width || y + 2 >= height;
            if border {
                raw.extend_from_slice(&[255, 255, 255, 255]);
            } else {
                raw.extend_from_slice(&[r, g, b, 255]);
            }
        }
    }

    let zlib_data = zlib_store(&raw);
    let mut png = Vec::new();
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
    push_png_chunk(&mut png, b"IHDR", &ihdr);
    push_png_chunk(&mut png, b"IDAT", &zlib_data);
    push_png_chunk(&mut png, b"IEND", &[]);
    png
}

fn push_png_chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(tag);
    out.extend_from_slice(data);
    let mut crc_input = Vec::with_capacity(4 + data.len());
    crc_input.extend_from_slice(tag);
    crc_input.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Valid zlib wrapper using stored (uncompressed) deflate blocks so we need zero compression crates.
fn zlib_store(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 32);
    out.push(0x78); // CMF: deflate, 32K window
    out.push(0x01); // FLG: FCHECK so (0x7801 % 31 == 0)

    let mut offset = 0;
    while offset < data.len() {
        let chunk_len = (data.len() - offset).min(65535);
        let is_last = offset + chunk_len >= data.len();
        out.push(if is_last { 0x01 } else { 0x00 });
        let len = chunk_len as u16;
        let nlen = !len;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&nlen.to_le_bytes());
        out.extend_from_slice(&data[offset..offset + chunk_len]);
        offset += chunk_len;
    }
    if data.is_empty() {
        out.extend_from_slice(&[0x01, 0x00, 0x00, 0xFF, 0xFF]);
    }

    // Adler-32 checksum
    let mut s1: u32 = 1;
    let mut s2: u32 = 0;
    for &b in data {
        s1 = (s1 + b as u32) % 65521;
        s2 = (s2 + s1) % 65521;
    }
    let adler = (s2 << 16) | s1;
    out.extend_from_slice(&adler.to_be_bytes());
    out
}

/// Creates a fresh temporary PST file inside a private `0700` per-user directory with a
/// cryptographically random suffix, populated with HTML newsletter, Trust Center,
/// HiDPI scroll stress, and plain-text validation messages.
pub fn create_sample_pst_file() -> Result<(PathBuf, Pst), openpst_rs::Error> {
    let base_dir = oo_domain::AppPaths::resolve()
        .map(|p| p.state_dir.join("sample"))
        .unwrap_or_else(|_| std::env::temp_dir().join(format!("openoutlook-sample-{}", std::process::id())));
    oo_domain::ensure_private_dir(&base_dir).map_err(|e| {
        openpst_rs::Error::new(
            openpst_rs::Kind::Io,
            format!("failed creating private sample directory '{}': {e}", base_dir.display()),
        )
    })?;

    let mut rand_bytes = [0u8; 8];
    let _ = getrandom::getrandom(&mut rand_bytes);
    let rand_hex: String = rand_bytes.iter().map(|b| format!("{b:02x}")).collect();
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let path = base_dir.join(format!("sample_{ts}_{rand_hex}.pst"));
    let _ = std::fs::remove_file(&path);

    let mut pst = Pst::create_ex(
        &path,
        "OpenOutlookRust Sample Mailbox",
        Some("Top of Outlook data file"),
    )?;
    let ipm = pst.ipm_root();
    let inbox = pst.folder_create(ipm, "Inbox", Some("IPF.Note"))?;
    let newsletters = pst.folder_create(ipm, "Newsletters", Some("IPF.Note"))?;
    let _archive = pst.folder_create(ipm, "Archive", Some("IPF.Note"))?;
    let _drafts = pst.folder_create(ipm, "Drafts", Some("IPF.Note"))?;
    let _junk = pst.folder_create(ipm, "Junk Email", Some("IPF.Note"))?;

    let banner_png = make_test_png(480, 96, [0, 120, 212], [92, 45, 145]);
    let badge_png = make_test_png(48, 48, [16, 124, 16], [0, 178, 148]);

    // Message 1: Rich HTML Newsletter + Inline CID + Table Copy + XSS Sanitization Test
    let newsletter_html = r#"<!doctype html>
<html>
<head>
<style>
  .wrapper { max-width: 680px; margin: 0 auto; font-family: 'Segoe UI', system-ui, sans-serif; color: #201f1e; }
  .card { border: 1px solid #d2d0ce; border-radius: 10px; overflow: hidden; box-shadow: 0 2px 8px rgba(0,0,0,0.06); }
  .hero { background-color: #f3f2f1; padding: 16px; border-bottom: 1px solid #edebe9; }
  .pill { display: inline-block; padding: 3px 10px; border-radius: 12px; background: #0078d4; color: #fff; font-size: 12px; font-weight: 600; }
  table.metrics { width: 100%; border-collapse: collapse; margin: 14px 0; font-size: 13px; }
  table.metrics th { background: #eff6fc; color: #004578; text-align: left; padding: 8px 10px; border: 1px solid #c7e0f4; }
  table.metrics td { padding: 8px 10px; border: 1px solid #edebe9; }
  .swatch { display: inline-block; width: 22px; height: 22px; border-radius: 4px; vertical-align: middle; margin-right: 6px; border: 1px solid rgba(0,0,0,0.15); }
  @media screen and (max-width: 520px) { .wrapper { padding: 4px; } }
</style>
</head>
<body onload="alert('onload-xss')">
<script>document.body.innerHTML = 'XSS EXECUTED';</script>
<div class="wrapper">
  <div class="card">
    <div class="hero">
      <span class="pill">Sample message</span>
      <h2 style="margin:10px 0 6px 0;color:#004578;">OpenOutlookRust HTML Fidelity &amp; CID Verification</h2>
      <p style="margin:0;color:#605e5c;font-size:13px;">Served through the Rust <code>openpst-rs</code> engine + <code>oo-html</code> + custom <code>oo-img</code> URI scheme.</p>
    </div>
    <div style="padding:16px;">
      <p><img src="cid:hero-banner@openoutlook.sample" width="480" height="96" alt="Inline CID Banner" style="max-width:100%;height:auto;border-radius:6px;display:block;"></p>
      <p><strong>Table Selection &amp; Copy Check:</strong> Select rows below and copy (Ctrl+C) into a spreadsheet or notepad to confirm tab-separated table selection works on both WebView2 and WebKitGTK:</p>
      <table class="metrics">
        <thead>
          <tr><th>Gate</th><th>Engine</th><th>Status Target</th><th>Notes</th></tr>
        </thead>
        <tbody>
          <tr><td>PST Engine</td><td>Rust <code>openpst-rs</code></td><td>Zero loose DLL/SO</td><td>SCANPST-clean R1–R14</td></tr>
          <tr><td>HTML Reading</td><td>WebView2 / WebKitGTK</td><td>Exact CSS + CSP</td><td>No 270MB headless Chromium</td></tr>
          <tr><td>Inline Media</td><td>Custom <code>oo-img</code> protocol</td><td>Magic-byte &amp; pixel caps</td><td>64 MP message budget</td></tr>
        </tbody>
      </table>
      <p><strong>sRGB Swatch Verification:</strong>
        <span class="swatch" style="background:#0078D4;"></span>#0078D4
        <span class="swatch" style="background:#D83B01;margin-left:12px;"></span>#D83B01
        <span class="swatch" style="background:#107C10;margin-left:12px;"></span>#107C10
        <span class="swatch" style="background:#5C2D91;margin-left:12px;"></span>#5C2D91
      </p>
      <p>
        <img src="cid:badge@openoutlook.sample" width="32" height="32" style="vertical-align:middle;border-radius:6px;margin-right:8px;">
        <a href="https://tauri.app" onclick="alert('click-xss')">Safe HTTPS link (tauri.app)</a> &bull;
        <a href="javascript:alert('js-link')">Stripped javascript: link</a>
      </p>
    </div>
  </div>
</div>
</body>
</html>"#;

    pst.import_message(
        inbox,
        &ImportMessage {
            message_class: Some("IPM.Note"),
            subject: "1. HTML Newsletter + Inline CID + Table Copy & XSS Test",
            sender_name: "OpenOutlook Design",
            sender_email: "newsletter@example.com",
            body_text: Some("OpenOutlookRust HTML fidelity & CID verification message."),
            body_html: Some(newsletter_html),
            importance: 2,
            read: false,
            recipients: vec![ImportRecipient {
                name: "Alex",
                email: "user@example.com",
                kind: 1,
            }],
            attachments: vec![
                ImportAttachment {
                    filename: "hero-banner.png",
                    mime: Some("image/png"),
                    content_id: Some("hero-banner@openoutlook.sample"),
                    data: &banner_png,
                    hidden: true,
                    modified: 0,
                },
                ImportAttachment {
                    filename: "badge.png",
                    mime: Some("image/png"),
                    content_id: Some("badge@openoutlook.sample"),
                    data: &badge_png,
                    hidden: true,
                    modified: 0,
                },
            ],
            ..Default::default()
        },
    )?;

    // Message 2: Trust Center External Image + Tracking Pixel + CSS Beacon Filter Test
    let trust_html = r#"<!doctype html>
<html>
<head>
<style>
  @media print { body { background-image: url('https://tracker.invalid/print-beacon.png'); } }
  #_two50 { background-image: url('https://tracker.invalid/amex-empty-div-beacon.png'); }
  .box { border: 1px solid #e1dfdd; border-radius: 8px; padding: 16px; max-width: 640px; }
</style>
</head>
<body>
  <div id="_two50"></div>
  <div class="box">
    <h2 style="margin-top:0;color:#8a1c1c;">Trust Center &amp; Tracking Beacon Filter Test</h2>
    <p>This message deliberately contains:</p>
    <ul>
      <li>A <code>1x1</code> tracking pixel (should be silently stripped and NOT counted as a blocked image).</li>
      <li>A <code>2x6</code> CSS-sized beacon (should be silently stripped).</li>
      <li>An <code>@media print</code> CSS beacon and an empty <code>&lt;div id="_two50"&gt;&lt;/div&gt;</code> CSS beacon (both should be filtered out).</li>
      <li><strong>One legitimate external HTTPS image</strong> below — blocked by default until you click <em>Show External Images</em> in the Trust Center banner above.</li>
    </ul>
    <img src="https://tracker.invalid/open-pixel.gif" width="1" height="1" alt="">
    <img src="https://tracker.invalid/imp.gif" style="width:2px;height:6px;" alt="">
    <div style="margin-top:14px;padding:12px;background:#faf9f8;border:1px solid #edebe9;border-radius:6px;">
      <p style="margin:0 0 8px 0;font-size:12px;color:#605e5c;">External HTTPS image (proxied via Rust SSRF-safe fetcher on opt-in):</p>
      <img src="https://www.google.com/images/branding/googlelogo/2x/googlelogo_color_92x30dp.png" width="184" height="60" alt="External logo (blocked by Trust Center)">
    </div>
  </div>
</body>
</html>"#;

    pst.import_message(
        inbox,
        &ImportMessage {
            message_class: Some("IPM.Note"),
            subject: "2. Trust Center External Images + Tracking Pixel & CSS Beacon Test",
            sender_name: "Privacy Probe",
            sender_email: "privacy@example.com",
            body_text: Some("Trust Center external image and beacon filtering test."),
            body_html: Some(trust_html),
            importance: 1,
            read: false,
            recipients: vec![ImportRecipient {
                name: "Alex",
                email: "user@example.com",
                kind: 1,
            }],
            ..Default::default()
        },
    )?;

    // Message 3: Long Scroll + HiDPI Sharpness Stress Test
    let mut cards = String::new();
    for i in 1..=50 {
        let bg = if i % 2 == 0 { "#ffffff" } else { "#faf9f8" };
        cards.push_str(&format!(
            r#"<div style="background:{bg};border:1px solid #e1dfdd;border-radius:6px;padding:10px 14px;margin-bottom:8px;">
                <div style="font-weight:600;color:#004578;font-size:14px;">Digest Item #{i:02} — Wayland Smooth Scroll &amp; HiDPI Check</div>
                <div style="font-size:13px;color:#323130;margin-top:4px;line-height:1.45;">
                    Verifying 60fps+ compositor scrolling, crisp subpixel/HiDPI font rendering, and DMA-BUF stability in WebKitGTK (Ubuntu 26.04 Wayland) and WebView2 (Windows 11).
                    <span style="font-family:monospace;background:#eff6fc;padding:1px 5px;border-radius:3px;">row_id={i:03}</span>
                </div>
            </div>"#
        ));
    }
    let scroll_html = format!(
        r#"<!doctype html><html><body>
        <div style="max-width:700px;margin:0 auto;">
            <h2 style="margin-top:0;">Long Newsletter Scroll &amp; HiDPI Stress Test (50 Cards)</h2>
            <p style="color:#605e5c;">Scroll rapidly up and down with trackpad/wheel/scrollbar on Wayland and Windows to verify zero flickering, tearing, or blurry tiles.</p>
            {cards}
        </div></body></html>"#
    );

    pst.import_message(
        newsletters,
        &ImportMessage {
            message_class: Some("IPM.Note"),
            subject: "3. Long Scroll & HiDPI Sharpness Stress Test (50 Cards)",
            sender_name: "Daily Digest",
            sender_email: "digest@example.com",
            body_text: Some("50-card scroll stress test."),
            body_html: Some(&scroll_html),
            importance: 1,
            read: true,
            recipients: vec![ImportRecipient {
                name: "Alex",
                email: "user@example.com",
                kind: 1,
            }],
            ..Default::default()
        },
    )?;

    // Message 4: Plain-Text Fallback
    pst.import_message(
        inbox,
        &ImportMessage {
            message_class: Some("IPM.Note"),
            subject: "4. Plain-Text Only Message (Drag Me Onto Archive!)",
            sender_name: "Plain Text Sender",
            sender_email: "plain@example.com",
            body_text: Some(
                "Hello!\n\nThis message has only a plain-text body (no HTML).\n\nTry dragging this row from the message list onto the 'Archive' or 'Newsletters' folder on the left to test internal drag-and-drop backed by the PST engine's atomic message move!\n\nAlso try dragging any file from your OS file manager onto this window to verify native OS drag-and-drop events.",
            ),
            body_html: None,
            importance: 1,
            read: true,
            recipients: vec![ImportRecipient {
                name: "Alex",
                email: "user@example.com",
                kind: 1,
            }],
            ..Default::default()
        },
    )?;

    // Message 5: Simulated Phishing / Spam Message for Hotmail Junk Cleaner (`oo-junk`) Verification
    pst.import_message(
        inbox,
        &ImportMessage {
            message_class: Some("IPM.Note"),
            subject: "5. URGENT: ACCOUNT SUSPENDED — VERIFY YOUR ACCOUNT!!!",
            sender_name: "security@microsoft.com",
            sender_email: "alert@xn--mcrosoft-9xa.xyz",
            body_text: Some(
                "Simulated phishing/junk test message for oo-junk.\n\nClick 'Scan Folder Junk' or inspect the Junk Verdict bar above to see R01/R02/R03/R04/R06/R07/R08/R09/R11/R12/R13/KW fire!",
            ),
            body_html: Some(
                "<!doctype html><html><body><h3>Simulated Phishing / Junk Test</h3><p>Please verify your banking details immediately or your account will be closed.</p><p style=\"color:#605e5c;font-size:12px;\"><em>Synthetic test sample for OpenOutlookRust's <code>oo-junk</code> 19-rule Hotmail Junk Cleaner.</em></p></body></html>",
            ),
            transport_headers: Some(
                "Authentication-Results: spf=fail dkim=fail dmarc=fail\r\nX-Forefront-Antispam-Report: SCL:7\r\nReply-To: scammer@gmail.com\r\n",
            ),
            importance: 2,
            read: false,
            recipients: vec![ImportRecipient {
                name: "Alex",
                email: "user@example.com",
                kind: 1,
            }],
            ..Default::default()
        },
    )?;

    Ok((path, pst))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FileCleanup(PathBuf);
    impl Drop for FileCleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[test]
    fn sample_pst_builds_cleanly_and_passes_check() {
        let (path, pst) = create_sample_pst_file().expect("create sample pst");
        let _cleanup = FileCleanup(path);
        let (rep, text) = pst.check().expect("check sample pst");
        assert_eq!(rep.problems, 0, "sample PST check problems:\n{text}");

        let ipm = pst.ipm_root();
        let inbox = pst.folder_find(ipm, "Inbox").expect("find Inbox");
        let msgs = pst.messages(inbox).expect("list Inbox");
        assert_eq!(msgs.len(), 4);

        // Verify inline cid PNGs validate cleanly through oo_html::validate_image
        let m0 = pst.open_message(msgs[0].nid).expect("open msg 0");
        let atts = m0.attachments().expect("attachments");
        assert_eq!(atts.len(), 2);
        for a in atts {
            let bytes = m0.attachment_data(a.index).expect("attachment data");
            let info = oo_html::validate_image(&bytes).expect("valid PNG");
            assert_eq!(info.mime_type, "image/png");
        }

        drop(m0);
        drop(pst);
    }
}
