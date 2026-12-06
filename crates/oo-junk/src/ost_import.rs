use std::path::Path;

use openpst_rs::Pst;

use crate::lists::{JunkLists, Result, normalize_domain};

/// Well-known MAPI binary property IDs inside Outlook's Inbox FAI `"Junk E-mail Rule"`
/// (`IPM.ExtendedRule.Message`) that store Safe Senders, Safe Domains, Blocked Senders,
/// and Blocked Domains as multi-valued / UTF-16LE entries.
const PID_JUNK_SAFE_SENDERS: u16 = 0x0419;
const PID_JUNK_BLOCKED_SENDERS: u16 = 0x041A;
const PID_JUNK_TRUSTED_DOMAINS: u16 = 0x041B;
const PID_JUNK_BLOCKED_DOMAINS: u16 = 0x041C;

/// Imports Safe/Blocked Senders and Domains strictly **READ-ONLY** from an Outlook desktop
/// `.ost` or `.pst` file's Inbox associated (`FAI`) `"Junk E-mail Rule"` message.
///
/// The source file is opened with `writable = false` and is never modified.
pub fn import_junk_lists_from_ost_readonly(path: &Path) -> Result<JunkLists> {
    let pst = Pst::open(path, false)?;
    let ipm = if pst.ipm_root() != 0 {
        pst.ipm_root()
    } else {
        pst.root_folder()
    };
    let inbox = pst.folder_find(ipm, "Inbox")?;
    let fai_rows = pst.assoc_messages(inbox)?;

    let mut lists = JunkLists::default();
    for row in fai_rows {
        let is_junk_rule = row.message_class.eq_ignore_ascii_case("IPM.ExtendedRule.Message")
            || row.subject.to_ascii_lowercase().contains("junk");
        if !is_junk_rule {
            continue;
        }
        let Ok(msg) = pst.open_message(row.nid) else {
            continue;
        };
        if let Ok(prop) = msg.raw_prop(PID_JUNK_SAFE_SENDERS) {
            for entry in extract_address_tokens(&prop.data) {
                if entry.contains('@') {
                    lists.add_safe_sender(&entry);
                } else {
                    lists.add_safe_domain(&entry);
                }
            }
        }
        if let Ok(prop) = msg.raw_prop(PID_JUNK_TRUSTED_DOMAINS) {
            for entry in extract_address_tokens(&prop.data) {
                lists.add_safe_domain(&normalize_domain(&entry));
            }
        }
        if let Ok(prop) = msg.raw_prop(PID_JUNK_BLOCKED_SENDERS) {
            for entry in extract_address_tokens(&prop.data) {
                if entry.contains('@') {
                    lists.add_blocked_sender(&entry);
                } else {
                    lists.add_blocked_domain(&entry);
                }
            }
        }
        if let Ok(prop) = msg.raw_prop(PID_JUNK_BLOCKED_DOMAINS) {
            for entry in extract_address_tokens(&prop.data) {
                lists.add_blocked_domain(&normalize_domain(&entry));
            }
        }
    }

    Ok(lists)
}

/// Extracts printable ASCII/UTF-16LE email/domain tokens from raw MAPI multi-string binary blobs.
pub(crate) fn extract_address_tokens(bytes: &[u8]) -> Vec<String> {
    let mut tokens = Vec::new();

    // Try UTF-16LE NUL-separated strings first (standard MAPI PT_MV_UNICODE layout)
    if bytes.len() >= 4 && bytes.len().is_multiple_of(2) {
        let mut current = String::new();
        for pair in bytes.as_chunks::<2>().0 {
            let u = u16::from_le_bytes(*pair);
            if u == 0 {
                push_if_domain_or_email(&mut tokens, &current);
                current.clear();
            } else if let Some(c) = char::from_u32(u as u32) {
                if c.is_ascii_graphic() {
                    current.push(c);
                } else {
                    push_if_domain_or_email(&mut tokens, &current);
                    current.clear();
                }
            }
        }
        push_if_domain_or_email(&mut tokens, &current);
    }

    // Also scan UTF-8 / ASCII runs in case of PT_MV_STRING8
    let mut current = String::new();
    for &b in bytes {
        if b.is_ascii_graphic() {
            current.push(b as char);
        } else {
            push_if_domain_or_email(&mut tokens, &current);
            current.clear();
        }
    }
    push_if_domain_or_email(&mut tokens, &current);

    tokens.sort();
    tokens.dedup();
    tokens
}

fn push_if_domain_or_email(out: &mut Vec<String>, candidate: &str) {
    let s = candidate.trim().to_ascii_lowercase();
    if s.len() < 4 || s.len() > 254 {
        return;
    }
    if s.contains('@') {
        let parts: Vec<&str> = s.split('@').collect();
        if parts.len() == 2 && !parts[0].is_empty() && parts[1].contains('.') {
            out.push(s);
        }
    } else if s.contains('.') && !s.starts_with('.') && !s.ends_with('.') {
        out.push(s);
    }
}
