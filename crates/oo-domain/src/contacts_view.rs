//! People (Contacts) filtering, sorting, A–Z jump indexing, and presentation view models
//! (moved from `people.js`).
//!
//! Uses `openpst-text::fold_str` so accent/case folding matches the mail message list.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::display::{avatar_color, avatar_initials};
use crate::models::ContactItem;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ContactSortColumn {
    #[default]
    Name,
    Company,
    Title,
    Email,
    Phone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ContactSortDir {
    #[default]
    Asc,
    Desc,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ContactsViewOptions {
    pub query: String,
    pub sort_col: ContactSortColumn,
    pub sort_dir: ContactSortDir,
}

#[derive(Debug, Clone, Serialize)]
pub struct ContactViewRow {
    pub contact: ContactItem,
    pub primary_email: String,
    pub primary_phone: String,
    pub subtitle: String,
    pub list_subtitle: String,
    pub avatar_initials: String,
    pub avatar_color: &'static str,
    pub photo_key: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ContactsView {
    pub total_count: usize,
    pub rows: Vec<ContactViewRow>,
    /// Map from A–Z jump key (`"123"`, `"a"`..=`"z"`) to the first matching `contact_id` in `rows`.
    pub alpha_jump: HashMap<String, String>,
}

pub fn primary_email(c: &ContactItem) -> String {
    c.emails
        .iter()
        .map(|s| s.trim())
        .find(|s| !s.is_empty())
        .unwrap_or("")
        .to_string()
}

pub fn primary_phone(c: &ContactItem) -> String {
    if let Some(m) = c.mobile_phone.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return m.to_string();
    }
    if let Some(p) = c
        .business_phones
        .iter()
        .map(|s| s.trim())
        .find(|s| !s.is_empty())
    {
        return p.to_string();
    }
    if let Some(p) = c
        .home_phones
        .iter()
        .map(|s| s.trim())
        .find(|s| !s.is_empty())
    {
        return p.to_string();
    }
    c.phones
        .iter()
        .map(|s| s.trim())
        .find(|s| !s.is_empty())
        .unwrap_or("")
        .to_string()
}

fn contact_matches_query(c: &ContactItem, needle_folded: &str) -> bool {
    if needle_folded.is_empty() {
        return true;
    }
    let fields = [
        c.display_name.as_str(),
        c.given_name.as_deref().unwrap_or(""),
        c.surname.as_deref().unwrap_or(""),
        c.company.as_deref().unwrap_or(""),
        c.job_title.as_deref().unwrap_or(""),
        c.mobile_phone.as_deref().unwrap_or(""),
    ];
    if fields
        .iter()
        .any(|f| !f.is_empty() && openpst_text::fold_str(f).contains(needle_folded))
    {
        return true;
    }
    let lists = [&c.emails, &c.business_phones, &c.home_phones, &c.phones];
    lists.iter().any(|list| {
        list.iter()
            .any(|v| !v.is_empty() && openpst_text::fold_str(v).contains(needle_folded))
    })
}

/// Filters, sorts (with `openpst-text` folding), and computes A–Z jump targets for `contacts`.
pub fn arrange_contacts(
    contacts: &[ContactItem],
    selected_account_id: Option<&str>,
    opts: &ContactsViewOptions,
) -> ContactsView {
    let needle_folded = openpst_text::fold_str(opts.query.trim());
    let mut keyed: Vec<(&ContactItem, (String, String))> = contacts
        .iter()
        .filter(|c| contact_matches_query(c, &needle_folded))
        .map(|c| {
            let raw = match opts.sort_col {
                ContactSortColumn::Company => c.company.clone().unwrap_or_default(),
                ContactSortColumn::Title => c.job_title.clone().unwrap_or_default(),
                ContactSortColumn::Email => primary_email(c),
                ContactSortColumn::Phone => primary_phone(c),
                ContactSortColumn::Name => {
                    if !c.display_name.trim().is_empty() {
                        c.display_name.clone()
                    } else {
                        primary_email(c)
                    }
                }
            };
            let key = (openpst_text::fold_str(&raw), raw.to_lowercase());
            (c, key)
        })
        .collect();

    keyed.sort_by(|(a, ka), (b, kb)| {
        let ord = ka
            .cmp(kb)
            .then_with(|| a.contact_id.cmp(&b.contact_id));
        match opts.sort_dir {
            ContactSortDir::Asc => ord,
            ContactSortDir::Desc => ord.reverse(),
        }
    });

    let acct_fallback = selected_account_id.unwrap_or("");
    let rows: Vec<ContactViewRow> = keyed
        .into_iter()
        .map(|(c, _)| {
            let em = primary_email(c);
            let ph = primary_phone(c);
            let jt = c.job_title.as_deref().unwrap_or("").trim();
            let co = c.company.as_deref().unwrap_or("").trim();
            let subtitle = match (jt.is_empty(), co.is_empty()) {
                (false, false) => format!("{jt} \u{00b7} {co}"),
                (false, true) => jt.to_string(),
                (true, false) => co.to_string(),
                (true, true) => String::new(),
            };
            let list_subtitle = match (jt.is_empty(), co.is_empty()) {
                (false, false) => format!("{jt}, {co}"),
                (false, true) => jt.to_string(),
                (true, false) => co.to_string(),
                (true, true) => {
                    if !em.is_empty() {
                        em.clone()
                    } else {
                        ph.clone()
                    }
                }
            };
            let seed = if !c.display_name.trim().is_empty() {
                c.display_name.as_str()
            } else {
                em.as_str()
            };
            let acct = if c.account_id.is_empty() {
                acct_fallback
            } else {
                c.account_id.as_str()
            };
            ContactViewRow {
                contact: c.clone(),
                primary_email: em.clone(),
                primary_phone: ph,
                subtitle,
                list_subtitle,
                avatar_initials: avatar_initials(&c.display_name, &em),
                avatar_color: avatar_color(seed),
                photo_key: format!("{acct}|{}", c.contact_id),
            }
        })
        .collect();

    // Precompute A-Z jump targets ("123", "a".."z")
    let mut alpha_jump: HashMap<String, String> = HashMap::new();
    let names_upper: Vec<(&str, String)> = rows
        .iter()
        .map(|r| {
            let label = if !r.contact.display_name.trim().is_empty() {
                r.contact.display_name.trim()
            } else {
                r.primary_email.trim()
            };
            (r.contact.contact_id.as_str(), openpst_text::fold_str(label).to_uppercase())
        })
        .collect();

    if let Some((cid, _)) = names_upper
        .iter()
        .find(|(_, n)| !n.chars().next().is_some_and(|c| c.is_ascii_alphabetic()))
    {
        alpha_jump.insert("123".to_string(), (*cid).to_string());
    }
    for ch in 'a'..='z' {
        let upper = ch.to_ascii_uppercase().to_string();
        let found = names_upper
            .iter()
            .find(|(_, n)| n.starts_with(&upper))
            .or_else(|| names_upper.iter().find(|(_, n)| n.as_str() >= upper.as_str()));
        if let Some((cid, _)) = found {
            alpha_jump.insert(ch.to_string(), (*cid).to_string());
        }
    }

    ContactsView {
        total_count: contacts.len(),
        rows,
        alpha_jump,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(id: &str, name: &str, email: &str, company: Option<&str>) -> ContactItem {
        ContactItem {
            account_id: "acct1".into(),
            contact_id: id.into(),
            display_name: name.into(),
            given_name: None,
            surname: None,
            emails: if email.is_empty() { vec![] } else { vec![email.into()] },
            phones: vec![],
            mobile_phone: None,
            business_phones: vec![],
            home_phones: vec![],
            company: company.map(str::to_string),
            job_title: None,
            notes: None,
            folder_id: None,
        }
    }

    #[test]
    fn filters_accent_folded_sorts_and_alpha_jumps() {
        let contacts = vec![
            mk("1", "Zoe", "z@x.com", Some("Zeta")),
            mk("2", "Émile Zola", "emile@x.com", Some("Acme")),
            mk("3", "42 Support", "sup@x.com", None),
            mk("4", "Alice Smith", "alice@x.com", Some("Beta")),
        ];
        let view = arrange_contacts(&contacts, Some("acct1"), &ContactsViewOptions::default());
        let order: Vec<&str> = view.rows.iter().map(|r| r.contact.contact_id.as_str()).collect();
        assert_eq!(order, vec!["3", "4", "2", "1"]);
        assert_eq!(view.alpha_jump.get("123").map(String::as_str), Some("3"));
        assert_eq!(view.alpha_jump.get("a").map(String::as_str), Some("4"));
        assert_eq!(view.alpha_jump.get("e").map(String::as_str), Some("2"));
        assert_eq!(view.alpha_jump.get("f").map(String::as_str), Some("1"));

        let filtered = arrange_contacts(
            &contacts,
            Some("acct1"),
            &ContactsViewOptions {
                query: "emile".into(),
                ..Default::default()
            },
        );
        assert_eq!(filtered.rows.len(), 1);
        assert_eq!(filtered.rows[0].contact.contact_id, "2");
        assert_eq!(filtered.rows[0].avatar_initials, "ÉZ");
    }
}
