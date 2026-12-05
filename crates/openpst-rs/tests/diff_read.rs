//! Differential read test: the C engine (crate `openpst`) and the Rust engine read the same PST and must agree on everything.
//! Run with `OPST_DIFF_PST=<copy of a test PST> cargo test -p openpst-rs --release --test diff_read -- --nocapture`.
//! Optional: OPST_DIFF_MAX_MSGS (messages opened per folder, default all).

use std::path::Path;

fn hash(b: &[u8]) -> u64 {
    // FNV-1a
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &x in b {
        h ^= x as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}

#[test]
fn read_matches_c_engine() {
    let Ok(path) = std::env::var("OPST_DIFF_PST") else {
        eprintln!("OPST_DIFF_PST not set; skipped");
        return;
    };
    let max_msgs: usize = std::env::var("OPST_DIFF_MAX_MSGS").ok().and_then(|v| v.parse().ok()).unwrap_or(usize::MAX);
    let c = openpst::Pst::open(Path::new(&path), false).expect("C open");
    let r = openpst_rs::Pst::open(&path, false).expect("Rust open");
    assert_eq!(c.display_name(), r.display_name());
    assert_eq!(c.root_folder(), r.root_folder());
    assert_eq!(c.ipm_root(), r.ipm_root());
    assert_eq!(c.deleted_items(), r.deleted_items());

    let (cv, ctext) = c.verify().expect("C verify");
    let rv = r.verify().expect("Rust verify");
    assert_eq!((cv.blocks, cv.crc_errors, cv.problems), (rv.blocks, rv.crc_errors, rv.problems));
    assert_eq!(ctext, rv.text.chars().take(ctext.chars().count()).collect::<String>());

    let mut stack = vec![c.root_folder()];
    let (mut nfolders, mut nmsgs, mut nopened, mut natts) = (0usize, 0usize, 0usize, 0usize);
    while let Some(f) = stack.pop() {
        nfolders += 1;
        let ck = c.folder_children(f).expect("C children");
        let rk = r.folder_children(f).expect("Rust children");
        assert_eq!(ck.len(), rk.len(), "children of 0x{f:x}");
        for (a, b) in ck.iter().zip(&rk) {
            assert_eq!(
                (a.nid, a.parent, &a.name, a.content_count, a.unread_count, a.has_subfolders),
                (b.nid, b.parent, &b.name, b.content_count, b.unread_count, b.has_subfolders),
                "folder 0x{:x}",
                a.nid
            );
            stack.push(a.nid);
        }
        let ci = c.folder_info(f).expect("C info");
        let ri = r.folder_info(f).expect("Rust info");
        assert_eq!((ci.nid, ci.parent, &ci.name), (ri.nid, ri.parent, &ri.name));

        for assoc in [false, true] {
            let cm = if assoc { c.assoc_messages(f) } else { c.messages(f) }.expect("C rows");
            let rm = if assoc { r.assoc_messages(f) } else { r.messages(f) }.expect("Rust rows");
            assert_eq!(cm.len(), rm.len(), "rows of 0x{f:x}");
            for (a, b) in cm.iter().zip(&rm) {
                let ka = (a.nid, a.flags, a.sent, a.received, a.size, a.importance, a.has_attachments, a.flag_status);
                let kb = (b.nid, b.flags, b.sent, b.received, b.size, b.importance, b.has_attachments, b.flag_status);
                assert_eq!(ka, kb, "row 0x{:x}", a.nid);
                assert_eq!(
                    (&a.subject, &a.sender, &a.to, &a.cc, &a.topic, &a.message_class, &a.sent_iso),
                    (&b.subject, &b.sender, &b.to, &b.cc, &b.topic, &b.message_class, &b.sent_iso),
                    "row 0x{:x}",
                    a.nid
                );
            }
            nmsgs += cm.len();
            for a in cm.iter().take(max_msgs) {
                let mc = match c.open_message(a.nid) {
                    Ok(m) => m,
                    Err(_) => {
                        assert!(r.open_message(a.nid).is_err(), "only C failed to open 0x{:x}", a.nid);
                        continue;
                    }
                };
                let mr = r.open_message(a.nid).expect("Rust open message");
                nopened += 1;
                let n = a.nid;
                assert_eq!(mc.subject(), mr.subject(), "0x{n:x}");
                assert_eq!(mc.sender_name(), mr.sender_name(), "0x{n:x}");
                assert_eq!(mc.sender_email(), mr.sender_email(), "0x{n:x}");
                assert_eq!((mc.to(), mc.cc(), mc.bcc()), (mr.to(), mr.cc(), mr.bcc()), "0x{n:x}");
                assert_eq!(mc.transport_headers(), mr.transport_headers(), "0x{n:x}");
                assert_eq!((mc.message_class(), mc.topic()), (mr.message_class(), mr.topic()), "0x{n:x}");
                assert_eq!((mc.sent(), mc.received()), (mr.sent(), mr.received()), "0x{n:x}");
                assert_eq!(mc.available_bodies(), mr.available_bodies(), "0x{n:x}");
                for (kc, kr) in [
                    (openpst::BodyKind::Text, openpst_rs::BodyKind::Text),
                    (openpst::BodyKind::Html, openpst_rs::BodyKind::Html),
                    (openpst::BodyKind::Rtf, openpst_rs::BodyKind::Rtf),
                ] {
                    let bc = mc.raw_body(kc);
                    let br = mr.raw_body(kr);
                    assert_eq!(bc.as_deref().map(hash), br.as_deref().map(hash), "body {kc:?} of 0x{n:x}");
                }
                assert_eq!(mc.text_body().as_deref().map(|s| hash(s.as_bytes())), mr.text_body().as_deref().map(|s| hash(s.as_bytes())), "text of 0x{n:x}");
                let (hc, hr) = (mc.html_body(), mr.html_body());
                if hc != hr {
                    let (a, b) = (hc.unwrap_or_default(), hr.unwrap_or_default());
                    let at = a.bytes().zip(b.bytes()).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
                    panic!(
                        "html of 0x{n:x} differs at {at} (len {} vs {}):\nC:    {:?}\nRust: {:?}",
                        a.len(),
                        b.len(),
                        &a[a.floor_char_boundary(at.saturating_sub(80))..a.floor_char_boundary((at + 80).min(a.len()))],
                        &b[b.floor_char_boundary(at.saturating_sub(80))..b.floor_char_boundary((at + 80).min(b.len()))]
                    );
                }
                let rc = mc.recipients().expect("C recipients");
                let rr = mr.recipients().expect("Rust recipients");
                assert_eq!(
                    rc.iter().map(|x| (&x.name, &x.email, x.kind)).collect::<Vec<_>>(),
                    rr.iter().map(|x| (&x.name, &x.email, x.kind)).collect::<Vec<_>>(),
                    "recipients of 0x{n:x}"
                );
                let ac = mc.attachments().expect("C attachments");
                let ar = mr.attachments().expect("Rust attachments");
                assert_eq!(ac.len(), ar.len(), "attachments of 0x{n:x}");
                for (x, y) in ac.iter().zip(&ar) {
                    assert_eq!(
                        (x.index, x.nid, &x.filename, &x.mime, &x.cid, x.size, x.method, x.hidden),
                        (y.index, y.nid, &y.filename, &y.mime, &y.cid, y.size, y.method, y.hidden),
                        "attachment of 0x{n:x}"
                    );
                    let dc = mc.attachment_data(x.index).ok();
                    let dr = mr.attachment_data(y.index).ok();
                    assert_eq!(dc.as_deref().map(hash), dr.as_deref().map(hash), "attachment data of 0x{n:x}");
                    natts += 1;
                }
                for pid in [0x0E1Bu16, 0x0E07, 0x0E08, 0x3007, 0x3008, 0x0E17, 0x1090, 0x8000, 0x0FFF] {
                    let pc = mc.raw_prop(pid).ok().map(|p| (p.ptype, p.data));
                    let pr = mr.raw_prop(pid).ok().map(|p| (p.ptype, p.data));
                    assert_eq!(pc, pr, "prop 0x{pid:04x} of 0x{n:x}");
                }
            }
        }
    }
    for q in ["the", "from:microsoft", "has:attachment", "is:unread", "after:2020-01-01 before:2024-01-01", "\"thank you\" -order", "folder:inbox", "subject:re"] {
        let hc = c.search(q, &openpst::SearchOptions::default()).expect("C search");
        let hr = r.search(q, &openpst_rs::SearchOptions::default()).expect("Rust search");
        assert_eq!(
            hc.iter().map(|h| (h.nid, h.folder, &h.folder_path, &h.subject, &h.sender, &h.to, h.size)).collect::<Vec<_>>(),
            hr.iter().map(|h| (h.nid, h.folder, &h.folder_path, &h.subject, &h.sender, &h.to, h.size)).collect::<Vec<_>>(),
            "search {q}"
        );
        eprintln!("search {q:?}: {} hits", hc.len());
    }
    let q = "invoice";
    let o = openpst::SearchOptions { search_body: true, limit: 50, ..Default::default() };
    let o2 = openpst_rs::SearchOptions { search_body: true, limit: 50, ..Default::default() };
    let hc = c.search(q, &o).expect("C body search");
    let hr = r.search(q, &o2).expect("Rust body search");
    assert_eq!(hc.iter().map(|h| h.nid).collect::<Vec<_>>(), hr.iter().map(|h| h.nid).collect::<Vec<_>>());
    eprintln!("{nfolders} folders, {nmsgs} rows, {nopened} messages opened, {natts} attachments: C and Rust agree");
}
