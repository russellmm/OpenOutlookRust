use std::collections::BTreeSet;
use std::sync::OnceLock;

use regex::Regex;
use serde::Serialize;

use crate::config::JunkRuleOptions;
use crate::lists::{JunkKeywords, JunkLists, JunkProtectionLevel, extract_domain};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum JunkAction {
    SafeBypass,
    Keep,
    MarkJunk,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MatchedRule {
    pub id: String,
    pub description: String,
    pub weight: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JunkVerdict {
    pub action: JunkAction,
    pub score: u32,
    pub threshold: u32,
    pub matched_rules: Vec<MatchedRule>,
    pub summary: String,
}

/// Extracted email metadata fed into [`JunkEngine::evaluate_with_rules`].
#[derive(Debug, Clone, Default)]
pub struct MessageInspectInput<'a> {
    pub sender_name: &'a str,
    pub sender_email: &'a str,
    pub representing_name: Option<&'a str>,
    pub representing_email: Option<&'a str>,
    pub to: &'a str,
    pub cc: Option<&'a str>,
    pub bcc: Option<&'a str>,
    pub subject: &'a str,
    pub transport_headers: Option<&'a str>,
    pub body_preview: Option<&'a str>,
    pub importance: Option<i32>,
    pub is_flagged: Option<bool>,
    /// The signed-in account's own email address (used by `NotToMe` and `UsernameInSubject`).
    pub own_address: Option<&'a str>,
}

/// Exact 32 brands from OpenOutlook `JunkSignals.DefaultBrands`.
pub const DEFAULT_BRANDS: &[&str] = &[
    "Amazon",
    "Apple",
    "AARP",
    "AT&T",
    "Bank of America",
    "Best Buy",
    "Chase",
    "Costco",
    "DHL",
    "FedEx",
    "Geek Squad",
    "Home Depot",
    "Kroger",
    "Lowe's",
    "Macy's",
    "McAfee",
    "Medicare",
    "Microsoft",
    "Netflix",
    "Norton",
    "Omaha Steaks",
    "PayPal",
    "Sam's Club",
    "SiriusXM",
    "Target",
    "T-Mobile",
    "UPS",
    "USPS",
    "Verizon",
    "Walmart",
    "Wells Fargo",
    "Xfinity",
];

const FREE_MAIL_DOMAINS: &[&str] = &[
    "gmail.com",
    "googlemail.com",
    "yahoo.com",
    "ymail.com",
    "rocketmail.com",
    "outlook.com",
    "hotmail.com",
    "live.com",
    "msn.com",
    "aol.com",
    "icloud.com",
    "me.com",
    "mac.com",
    "mail.com",
    "gmx.com",
    "gmx.net",
    "proton.me",
    "protonmail.com",
    "yandex.com",
    "yandex.ru",
    "zoho.com",
    "mail.ru",
];

const INVITATION_PREFIXES: &[&str] = &[
    "invitation:",
    "updated invitation:",
    "invitation mise à jour:",
    "einladung:",
    "invitación:",
    "convite:",
    "invito:",
    "uitnodiging:",
    "초대장:",
    "招待:",
    "邀请:",
    "邀請:",
    "приглашение:",
];

fn random_code_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[A-Za-z0-9_#\-]{16,}").unwrap())
}

fn free_mail_cc_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(yahoo|hotmail|live|outlook)\.[a-z]{2,3}(\.[a-z]{2})?$").unwrap())
}

fn tld_alpha_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[a-z]{2,24}$").unwrap())
}

fn tld_puny_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^xn--[a-z0-9-]{2,59}$").unwrap())
}

fn bcl_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)(?:^|;)\s*BCL:(\d)").unwrap())
}

fn x_mailer_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(\S{6,}) Mailer$").unwrap())
}

fn email_in_text_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"([a-zA-Z0-9._%+\-]+@[a-zA-Z0-9.\-]+\.[a-zA-Z]{2,})").unwrap())
}

/// Evaluates messages against Safe/Blocked Senders, Safe Recipients, Contacts, Blocked TLDs,
/// OpenOutlook's exact 19 Junk Cleaner / Inbox Cleaner rules, and From-line keywords.
pub struct JunkEngine {
    pub lists: JunkLists,
    pub keywords: JunkKeywords,
}

impl JunkEngine {
    pub fn new(lists: JunkLists, keywords: JunkKeywords) -> Self {
        Self { lists, keywords }
    }

    /// Evaluates using default Junk Cleaner rules and keywords.
    pub fn evaluate(&self, msg: &MessageInspectInput<'_>) -> JunkVerdict {
        self.evaluate_with_rules(msg, &JunkRuleOptions::default_junk_rules(), true, None, None)
    }

    /// Evaluates using an explicit [`JunkRuleOptions`] set (Junk Cleaner OR Inbox Cleaner),
    /// optional keyword toggle, optional custom brand list, and optional Contacts set.
    pub fn evaluate_with_rules(
        &self,
        msg: &MessageInspectInput<'_>,
        rules: &JunkRuleOptions,
        use_keywords: bool,
        custom_brands: Option<&[String]>,
        contact_emails: Option<&BTreeSet<String>>,
    ) -> JunkVerdict {
        let sender_email = msg.sender_email.trim().to_ascii_lowercase();

        // 1. Safe Senders / Domains always bypass every rule
        if self.lists.is_safe(&sender_email) {
            return JunkVerdict {
                action: JunkAction::SafeBypass,
                score: 0,
                threshold: 1,
                matched_rules: Vec::new(),
                summary: format!("Trusted via Safe Senders list ({sender_email})"),
            };
        }

        // 1b. Safe Recipients (mailing lists / groups in To/Cc)
        let to_and_cc = match msg.cc {
            Some(cc) if !cc.trim().is_empty() => format!("{}, {cc}", msg.to),
            _ => msg.to.to_string(),
        };
        if self.lists.is_safe_recipient(&to_and_cc) {
            return JunkVerdict {
                action: JunkAction::SafeBypass,
                score: 0,
                threshold: 1,
                matched_rules: Vec::new(),
                summary: "Trusted via Safe Recipients list".to_string(),
            };
        }

        // 1c. Trusted Contacts
        if self.lists.trust_contacts
            && !sender_email.is_empty()
            && contact_emails.is_some_and(|c| c.contains(&sender_email))
        {
            return JunkVerdict {
                action: JunkAction::SafeBypass,
                score: 0,
                threshold: 1,
                matched_rules: Vec::new(),
                summary: format!("Trusted via Contacts ({sender_email})"),
            };
        }

        // 2. Blocked Senders / Domains immediately mark as Junk
        if self.lists.is_blocked(&sender_email) {
            return JunkVerdict {
                action: JunkAction::MarkJunk,
                score: 100,
                threshold: 1,
                matched_rules: vec![MatchedRule {
                    id: "BlockedSender".into(),
                    description: format!("Blocked sender ({sender_email})"),
                    weight: 100,
                }],
                summary: format!("Blocked sender ({sender_email})"),
            };
        }

        // 2b. Blocked International TLDs
        if self.lists.is_blocked_tld(&sender_email) {
            return JunkVerdict {
                action: JunkAction::MarkJunk,
                score: 100,
                threshold: 1,
                matched_rules: vec![MatchedRule {
                    id: "BlockedTld".into(),
                    description: format!("Blocked top-level domain ({sender_email})"),
                    weight: 100,
                }],
                summary: format!("Blocked top-level domain ({sender_email})"),
            };
        }

        // 2c. Safe Lists Only mode
        if self.lists.protection_level == JunkProtectionLevel::SafeListsOnly {
            return JunkVerdict {
                action: JunkAction::MarkJunk,
                score: 100,
                threshold: 1,
                matched_rules: vec![MatchedRule {
                    id: "SafeListsOnly".into(),
                    description: "Sender not on Safe Senders, Safe Recipients, or Contacts".into(),
                    weight: 100,
                }],
                summary: "Not on Safe Senders, Safe Recipients, or Contacts".to_string(),
            };
        }

        // 2d. No Automatic Filtering mode: only Blocked Senders / Blocked TLDs match
        if self.lists.protection_level == JunkProtectionLevel::NoAutoFilter {
            return JunkVerdict {
                action: JunkAction::Keep,
                score: 0,
                threshold: 1,
                matched_rules: Vec::new(),
                summary: "Clean (automatic filtering disabled)".to_string(),
            };
        }

        let headers = parse_headers(msg.transport_headers.unwrap_or(""));
        let from_header = first_header_value(&headers, "From");
        let to_header = first_header_value(&headers, "To");
        let cc_header = first_header_value(&headers, "Cc");
        let bcc_header = first_header_value(&headers, "Bcc");

        let mut matched: Vec<MatchedRule> = Vec::new();

        // --- From-line Keywords (exact OpenOutlook JunkMatcher semantics) ---
        if use_keywords {
            let from_haystack = build_from_haystack(msg, from_header).to_ascii_lowercase();
            for kw in &self.keywords.keywords {
                let term = kw.phrase.trim();
                if term.is_empty() {
                    continue;
                }
                if from_haystack.contains(&term.to_ascii_lowercase()) {
                    push_rule(
                        &mut matched,
                        "Keyword",
                        &format!("From contains: {term}"),
                        kw.weight,
                    );
                }
            }
        }

        // --- 6 Core JunkMatcher Rules ---
        // 1. High importance
        if rules.delete_high_importance && msg.importance == Some(2) {
            push_rule(&mut matched, "HighImportance", "High importance", 100);
        }

        // Collect To addresses from MAPI `to` property and/or `To:` transport header
        let effective_to_raw = if !msg.to.trim().is_empty() {
            msg.to
        } else {
            to_header.unwrap_or("")
        };
        let to_addrs = extract_emails(effective_to_raw);
        let has_to = !effective_to_raw.trim().is_empty();

        // 2. No To address
        if rules.delete_missing_to && !has_to {
            push_rule(&mut matched, "MissingTo", "No To address", 100);
        }

        // 3. On behalf of
        if rules.delete_on_behalf_of && looks_like_on_behalf_of(msg, from_header) {
            push_rule(&mut matched, "OnBehalfOf", "On behalf of", 100);
        }

        // 4. Flagged
        if rules.delete_flagged && msg.is_flagged == Some(true) {
            push_rule(&mut matched, "Flagged", "Flagged", 100);
        }

        // 5. Bcc recipients (a received message with anyone in Bcc is a mass mailing)
        let has_bcc = msg.bcc.is_some_and(|b| !b.trim().is_empty())
            || bcc_header.is_some_and(|b| !b.trim().is_empty());
        if rules.delete_with_bcc && has_bcc {
            push_rule(&mut matched, "WithBcc", "Bcc recipients", 100);
        }

        // 6. Not addressed to you (account's own address is NOT on the To line)
        if rules.delete_not_to_me {
            if let Some(own) = msg.own_address.map(str::trim).filter(|s| s.contains('@')) {
                let own_lower = own.to_ascii_lowercase();
                let addressed_to_me = if !to_addrs.is_empty() {
                    to_addrs.iter().any(|a| a == &own_lower)
                } else {
                    effective_to_raw.to_ascii_lowercase().contains(&own_lower)
                };
                if !addressed_to_me {
                    push_rule(&mut matched, "NotToMe", "Not addressed to you", 100);
                }
            }
        }

        // --- 13 Header & Subject Rules (exact OpenOutlook JunkSignals) ---
        let display_name = effective_display_name(msg.sender_name, from_header);
        let from_addr_owned = if !sender_email.is_empty() {
            sender_email.clone()
        } else {
            from_header
                .and_then(|h| email_in_text_re().captures(h).map(|c| c[1].to_ascii_lowercase()))
                .unwrap_or_default()
        };

        // 7. Sender not verified (Authentication-Results compauth / dmarc / spf+dkim)
        if rules.delete_unauthenticated && is_unauthenticated(&headers) {
            push_rule(&mut matched, "Unauthenticated", "Sender not verified", 100);
        }

        // 8. Fake sender address
        if rules.delete_fake_sender_address && is_fake_address(&from_addr_owned) {
            push_rule(&mut matched, "FakeSenderAddress", "Fake sender address", 100);
        }

        // 9. Pretends to be a company (32 DefaultBrands or custom brands)
        if rules.delete_impersonation {
            let custom_refs: Vec<&str> = custom_brands
                .map(|b| b.iter().map(String::as_str).collect())
                .unwrap_or_default();
            let brand_list: &[&str] = if custom_refs.is_empty() {
                DEFAULT_BRANDS
            } else {
                &custom_refs
            };
            if let Some(brand) = impersonated_brand(display_name.as_deref(), &from_addr_owned, brand_list) {
                push_rule(
                    &mut matched,
                    "Impersonation",
                    &format!("Pretends to be {brand}"),
                    100,
                );
            }
        }

        // 10. Hidden characters in subject
        if rules.delete_hidden_text && has_hidden_characters(msg.subject) {
            push_rule(
                &mut matched,
                "HiddenText",
                "Hidden characters in subject",
                100,
            );
        }

        // 11. Calendar invitation
        if rules.delete_invitations && is_invitation(msg.subject, &headers) {
            push_rule(&mut matched, "Invitations", "Calendar invitation", 100);
        }

        // 12. Sent to a crowd (To + Cc >= crowd_size)
        if rules.delete_crowd {
            let effective_cc = msg
                .cc
                .filter(|s| !s.trim().is_empty())
                .or(cc_header)
                .unwrap_or("");
            let recip_count = count_recipients(effective_to_raw) + count_recipients(effective_cc);
            if recip_count >= rules.effective_crowd_size() {
                push_rule(
                    &mut matched,
                    "Crowd",
                    &format!("Sent to {recip_count} people"),
                    100,
                );
            }
        }

        // 13. Subject in another alphabet
        if rules.delete_foreign_script && has_other_alphabet(msg.subject) {
            push_rule(
                &mut matched,
                "ForeignScript",
                "Subject in another alphabet",
                100,
            );
        }

        // 14. Uses your username
        if rules.delete_username_in_subject
            && uses_username(msg.subject, display_name.as_deref(), msg.own_address)
        {
            push_rule(&mut matched, "UsernameInSubject", "Uses your username", 100);
        }

        // 15. Emoji subject
        if rules.delete_emoji_subject && starts_with_emoji(msg.subject) {
            push_rule(&mut matched, "EmojiSubject", "Emoji subject", 100);
        }

        // 16. Bulk rating (X-Microsoft-Antispam BCL >= bulk_level)
        if rules.delete_bulk {
            if let Some(bcl) = bulk_level(&headers) {
                if bcl >= rules.effective_bulk_level() {
                    push_rule(&mut matched, "Bulk", &format!("Bulk rating {bcl}"), 100);
                }
            }
        }

        // 16b. Microsoft rated as spam (SCL >= 5)
        if rules.delete_spam_score {
            if let Some(scl) = spam_confidence_level(&headers) {
                if scl >= SPAM_SCL_THRESHOLD {
                    push_rule(&mut matched, "SpamScore", &format!("Microsoft rated as spam (SCL {scl})"), 100);
                }
            }
        }

        // 17. Free email address
        if rules.delete_free_mail && is_free_mail(&from_addr_owned) {
            push_rule(&mut matched, "FreeMail", "Free email address", 100);
        }

        // 18. Random code in subject
        if rules.delete_random_code && has_random_code(msg.subject) {
            push_rule(&mut matched, "RandomCode", "Random code in subject", 100);
        }

        // 19. Random mailer name (`X-Mailer: <random domain label> Mailer`)
        if rules.delete_random_mailer && has_random_mailer(&headers, &from_addr_owned) {
            push_rule(
                &mut matched,
                "RandomMailer",
                "Mailer named after a random domain",
                100,
            );
        }

        let is_junk = !matched.is_empty();
        let score: u32 = if is_junk {
            matched.iter().map(|r| r.weight).sum()
        } else {
            0
        };
        let action = if is_junk {
            JunkAction::MarkJunk
        } else {
            JunkAction::Keep
        };
        let summary = if matched.is_empty() {
            "Clean (no junk rules triggered)".to_string()
        } else {
            matched
                .iter()
                .map(|r| r.description.as_str())
                .collect::<Vec<_>>()
                .join("; ")
        };

        JunkVerdict {
            action,
            score,
            threshold: 1,
            matched_rules: matched,
            summary,
        }
    }
}

fn push_rule(matched: &mut Vec<MatchedRule>, id: &str, desc: &str, weight: u32) {
    matched.push(MatchedRule {
        id: id.to_string(),
        description: desc.to_string(),
        weight,
    });
}

fn parse_headers(raw: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in raw.lines() {
        let trimmed_end = line.trim_end_matches('\r');
        if trimmed_end.is_empty() {
            continue;
        }
        if (trimmed_end.starts_with(' ') || trimmed_end.starts_with('\t')) && !out.is_empty() {
            if let Some(last) = out.last_mut() {
                last.1.push(' ');
                last.1.push_str(trimmed_end.trim());
            }
            continue;
        }
        if let Some((k, v)) = trimmed_end.split_once(':') {
            out.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    out
}

fn header_values<'a>(headers: &'a [(String, String)], name: &str) -> Vec<&'a str> {
    headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
        .collect()
}

fn first_header_value<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

fn build_from_haystack(msg: &MessageInspectInput<'_>, from_header: Option<&str>) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for p in [
        Some(msg.sender_name),
        Some(msg.sender_email),
        msg.representing_name,
        msg.representing_email,
        from_header,
    ]
    .into_iter()
    .flatten()
    {
        let t = p.trim();
        if !t.is_empty() {
            parts.push(t);
        }
    }
    parts.join(" ")
}

fn looks_like_on_behalf_of(msg: &MessageInspectInput<'_>, from_header: Option<&str>) -> bool {
    if build_from_haystack(msg, from_header)
        .to_ascii_lowercase()
        .contains("on behalf of")
    {
        return true;
    }
    let representing = msg
        .representing_name
        .or(msg.representing_email)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let sender = [msg.sender_name, msg.sender_email]
        .into_iter()
        .map(str::trim)
        .find(|s| !s.is_empty());
    match (representing, sender) {
        (Some(rep), Some(snd)) => !rep.eq_ignore_ascii_case(snd),
        _ => false,
    }
}

fn extract_emails(raw: &str) -> Vec<String> {
    email_in_text_re()
        .captures_iter(raw)
        .map(|c| c[1].to_ascii_lowercase())
        .collect()
}

fn count_recipients(raw: &str) -> usize {
    let emails = extract_emails(raw);
    if !emails.is_empty() {
        return emails.len();
    }
    raw.split([',', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .count()
}

fn effective_display_name(sender_name: &str, from_header: Option<&str>) -> Option<String> {
    if let Some(hdr) = from_header {
        if let Some(lt) = hdr.find('<') {
            if lt > 0 {
                let name = hdr[..lt].trim().trim_matches('"').trim();
                if !name.is_empty() {
                    return Some(name.to_string());
                }
            }
        }
    }
    let clean = sender_name.trim().trim_matches('"').trim();
    if clean.is_empty() || (clean.contains('@') && !clean.contains(' ')) {
        None
    } else {
        Some(clean.to_string())
    }
}

fn auth_method_result(text: &str, method: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let needle = format!("{method}=");
    let mut search_from = 0usize;
    while let Some(pos) = lower[search_from..].find(&needle) {
        let abs = search_from + pos;
        let boundary_ok = abs == 0
            || matches!(
                lower.as_bytes()[abs - 1],
                b' ' | b'\t' | b';' | b'\r' | b'\n'
            );
        if boundary_ok {
            let val_start = abs + needle.len();
            let val: String = lower[val_start..]
                .chars()
                .take_while(|c| c.is_ascii_alphabetic())
                .collect();
            if !val.is_empty() {
                return Some(val);
            }
        }
        search_from = abs + needle.len();
    }
    None
}

/// Exact port of `JunkSignals.IsUnauthenticated`.
pub fn is_unauthenticated(headers: &[(String, String)]) -> bool {
    let results = header_values(headers, "Authentication-Results");
    if results.is_empty() {
        return false;
    }
    if let Some(with_compauth) = results
        .iter()
        .find(|r| r.to_ascii_lowercase().contains("compauth="))
    {
        return !matches!(
            auth_method_result(with_compauth, "compauth").as_deref(),
            Some("pass" | "softpass")
        );
    }
    let all = results.join(";");
    if auth_method_result(&all, "dmarc").as_deref() == Some("fail") {
        return true;
    }
    auth_method_result(&all, "spf").as_deref() != Some("pass")
        && auth_method_result(&all, "dkim").as_deref() != Some("pass")
}

/// Exact port of `JunkSignals.IsFakeAddress`.
pub fn is_fake_address(address: &str) -> bool {
    let trimmed = address.trim();
    if trimmed.is_empty() {
        return false;
    }
    let Some(at) = trimmed.rfind('@') else {
        return true;
    };
    if at == 0 || at == trimmed.len() - 1 {
        return true;
    }
    let dom = trimmed[at + 1..].trim_end_matches('.');
    let labels: Vec<&str> = dom.split('.').collect();
    if labels.len() < 2
        || labels
            .iter()
            .any(|l| l.is_empty() || l.starts_with('-') || l.ends_with('-'))
    {
        return true;
    }
    let tld = labels[labels.len() - 1].to_ascii_lowercase();
    !(tld_alpha_re().is_match(&tld) || tld_puny_re().is_match(&tld))
}

fn compact_alnum(s: &str) -> String {
    s.to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

fn contains_whole_word_brand(haystack: &str, brand: &str) -> bool {
    let norm_hay: String = haystack
        .chars()
        .map(|c| if c == '’' { '\'' } else { c })
        .collect::<String>()
        .to_lowercase();
    let norm_brand: String = brand
        .trim()
        .chars()
        .map(|c| if c == '’' { '\'' } else { c })
        .collect::<String>()
        .to_lowercase();
    if norm_brand.len() < 2 {
        return false;
    }
    let mut start = 0usize;
    while let Some(pos) = norm_hay[start..].find(&norm_brand) {
        let abs = start + pos;
        let end = abs + norm_brand.len();
        let left_ok = norm_hay[..abs]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric());
        let right_ok = norm_hay[end..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric());
        if left_ok && right_ok {
            return true;
        }
        start = abs + norm_brand.len();
    }
    false
}

/// Exact port of `JunkSignals.ImpersonatedBrand`.
pub fn impersonated_brand(
    display_name: Option<&str>,
    from_address: &str,
    brands: &[&str],
) -> Option<String> {
    let name = display_name.map(str::trim).filter(|s| !s.is_empty())?;
    let domain = compact_alnum(extract_domain(from_address).unwrap_or(""));
    for &brand in brands {
        let b = brand.trim();
        if b.len() < 2 {
            continue;
        }
        if contains_whole_word_brand(name, b) && !domain.contains(&compact_alnum(b)) {
            return Some(b.to_string());
        }
    }
    None
}

fn is_unicode_format_char(c: char) -> bool {
    let v = c as u32;
    matches!(
        v,
        0x00AD
            | 0x0600..=0x0605
            | 0x061C
            | 0x06DD
            | 0x070F
            | 0x0890..=0x0891
            | 0x08E2
            | 0x180E
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x206F
            | 0xFEFF
            | 0xFFF9..=0xFFFB
    )
}

/// Exact port of `JunkSignals.HasHiddenCharacters` (allows ZWJ `0x200D` and emoji tag block).
pub fn has_hidden_characters(subject: &str) -> bool {
    subject
        .chars()
        .any(|c| is_unicode_format_char(c) && c != '\u{200D}')
}

/// Exact port of `JunkSignals.IsInvitation`.
pub fn is_invitation(subject: &str, headers: &[(String, String)]) -> bool {
    let lower = subject.trim_start().to_lowercase();
    INVITATION_PREFIXES.iter().any(|p| lower.starts_with(p))
        || header_values(headers, "Content-Type")
            .iter()
            .any(|v| v.to_ascii_lowercase().contains("text/calendar"))
}

fn is_other_alphabet_char(c: char) -> bool {
    let v = c as u32;
    matches!(
        v,
        0x0370..=0x052F
            | 0x0530..=0x08FF
            | 0x0900..=0x0DFF
            | 0x0E00..=0x0FFF
            | 0x10A0..=0x11FF
            | 0x2E80..=0xA4CF
            | 0xAC00..=0xD7AF
            | 0x20000..=0x3FFFF
    )
}

/// Exact port of `JunkSignals.HasOtherAlphabet` (>= 3 non-Latin letters).
pub fn has_other_alphabet(subject: &str) -> bool {
    subject
        .chars()
        .filter(|c| c.is_alphabetic() && is_other_alphabet_char(*c))
        .count()
        >= 3
}

/// Exact port of `JunkSignals.UsesUsername`.
pub fn uses_username(subject: &str, display_name: Option<&str>, own_address: Option<&str>) -> bool {
    let Some(own) = own_address else {
        return false;
    };
    let Some(at) = own.find('@') else {
        return false;
    };
    let user = own[..at].trim().to_ascii_lowercase();
    if user.len() < 4 {
        return false;
    }
    subject.to_ascii_lowercase().contains(&user)
        || display_name
            .is_some_and(|n| n.to_ascii_lowercase().contains(&user))
}

/// Exact port of `JunkSignals.StartsWithEmoji`.
pub fn starts_with_emoji(subject: &str) -> bool {
    for c in subject.trim_start().chars() {
        if is_unicode_format_char(c) {
            continue;
        }
        let v = c as u32;
        return (0x1F000..=0x1FAFF).contains(&v)
            || (0x2600..=0x27BF).contains(&v)
            || (0x2300..=0x23FF).contains(&v);
    }
    false
}

/// Exact port of `JunkSignals.BulkLevel` (BCL 0-9 in `X-Microsoft-Antispam`).
pub fn bulk_level(headers: &[(String, String)]) -> Option<u32> {
    for val in header_values(headers, "X-Microsoft-Antispam") {
        if let Some(caps) = bcl_re().captures(val) {
            if let Ok(n) = caps[1].parse::<u32>() {
                return Some(n);
            }
        }
    }
    None
}

/// Microsoft's spam verdict threshold: SCL 5 and 6 are "spam", 9 is "high confidence spam".
pub const SPAM_SCL_THRESHOLD: i32 = 5;

/// Microsoft Spam Confidence Level from `X-MS-Exchange-Organization-SCL`, falling back to the
/// `SCL:` field of `X-Forefront-Antispam-Report`. `-1` (trusted / bypassed) is returned as-is.
pub fn spam_confidence_level(headers: &[(String, String)]) -> Option<i32> {
    for val in header_values(headers, "X-MS-Exchange-Organization-SCL") {
        if let Ok(n) = val.trim().parse::<i32>() {
            return Some(n);
        }
    }
    for val in header_values(headers, "X-Forefront-Antispam-Report") {
        for part in val.split(';') {
            if let Some((k, v)) = part.split_once(':') {
                if k.trim().eq_ignore_ascii_case("SCL") {
                    if let Ok(n) = v.trim().parse::<i32>() {
                        return Some(n);
                    }
                }
            }
        }
    }
    None
}

/// Exact port of `JunkSignals.IsFreeMail`.
pub fn is_free_mail(address: &str) -> bool {
    let Some(dom) = extract_domain(address) else {
        return false;
    };
    let dom = dom.to_ascii_lowercase();
    FREE_MAIL_DOMAINS.contains(&dom.as_str()) || free_mail_cc_re().is_match(&dom)
}

/// Exact port of `JunkSignals.HasRandomCode`.
pub fn has_random_code(subject: &str) -> bool {
    random_code_re().find_iter(subject).any(|m| {
        let s = m.as_str();
        let digits = s.chars().filter(|c| c.is_ascii_digit()).count();
        let letters = s.chars().filter(|c| c.is_ascii_alphabetic()).count();
        let has_upper = s.chars().any(|c| c.is_ascii_uppercase());
        digits >= 4 && letters >= 4 && has_upper
    })
}

/// Exact port of `JunkSignals.HasRandomMailer`.
pub fn has_random_mailer(headers: &[(String, String)], from_address: &str) -> bool {
    let Some(dom) = extract_domain(from_address) else {
        return false;
    };
    let labels: Vec<&str> = dom.split('.').collect();
    header_values(headers, "X-Mailer").iter().any(|v| {
        let Some(caps) = x_mailer_re().captures(v.trim()) else {
            return false;
        };
        let word = &caps[1];
        let looks_random = word.chars().any(|c| c.is_ascii_digit())
            || word.chars().skip(1).any(|c| c.is_ascii_uppercase());
        looks_random && labels.iter().any(|l| l.eq_ignore_ascii_case(word))
    })
}
