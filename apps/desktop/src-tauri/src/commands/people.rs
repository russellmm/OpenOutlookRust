use crate::*;

#[tauri::command]
pub fn get_contacts(state: State<'_, AppState>) -> Vec<ContactItem> {
    lock_recover(&state.contacts).clone()
}


#[derive(Debug, Deserialize)]
pub struct ContactInputDto {
    #[serde(default)]
    given_name: String,
    #[serde(default)]
    surname: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    company_name: String,
    #[serde(default)]
    job_title: String,
    #[serde(default)]
    emails: Vec<String>,
    #[serde(default)]
    mobile_phone: String,
    #[serde(default)]
    business_phones: Vec<String>,
    #[serde(default)]
    home_phones: Vec<String>,
    #[serde(default)]
    personal_notes: String,
}


#[tauri::command]
pub async fn list_contact_folders(
    account_id: Option<String>,
    state: State<'_, AppState>,
) -> Result<Vec<ContactFolderSummary>, String> {
    let (account, token) = get_microsoft_account_and_token(&state, account_id.as_deref()).await?;
    let graph = GraphClient::new().map_err(|e| e.to_string())?;
    graph
        .list_contact_folders(&token, &account.id)
        .await
        .map_err(|e| format!("Failed listing contact folders: {e}"))
}

#[tauri::command]
pub async fn fetch_contacts(
    account_id: Option<String>,
    folder_id: Option<String>,
    state: State<'_, AppState>,
) -> Result<Vec<ContactItem>, String> {
    let (account, token) = get_microsoft_account_and_token(&state, account_id.as_deref()).await?;
    let graph = GraphClient::new().map_err(|e| e.to_string())?;
    let mut contacts = graph
        .list_contacts_in_folder(&token, &account.id, folder_id.as_deref())
        .await
        .map_err(|e| format!("Failed fetching contacts: {e}"))?;
    contacts.sort_by_key(|c| c.display_name.to_ascii_lowercase());
    let is_default_folder = folder_id
        .as_deref()
        .is_none_or(|f| f.trim().is_empty() || f == "default");
    if is_default_folder {
        let mut cache = lock_recover(&state.contacts);
        cache.retain(|c| c.account_id != account.id);
        cache.extend(contacts.clone());
        cache.sort_by_key(|c| c.display_name.to_ascii_lowercase());
    }
    Ok(contacts)
}

#[tauri::command]
pub async fn save_contact(
    account_id: Option<String>,
    folder_id: Option<String>,
    contact_id: Option<String>,
    input: ContactInputDto,
    state: State<'_, AppState>,
) -> Result<ContactItem, String> {
    let display = if !input.display_name.trim().is_empty() {
        input.display_name.trim().to_string()
    } else {
        format!("{} {}", input.given_name.trim(), input.surname.trim())
            .trim()
            .to_string()
    };
    if display.is_empty() && input.emails.iter().all(|e| e.trim().is_empty()) {
        return Err("Enter a name or email address for the contact.".into());
    }
    let (account, token) = get_microsoft_account_and_token(&state, account_id.as_deref()).await?;
    let graph = GraphClient::new().map_err(|e| e.to_string())?;
    let upsert = GraphContactUpsert {
        given_name: input.given_name.trim().to_string(),
        surname: input.surname.trim().to_string(),
        display_name: if display.is_empty() {
            input
                .emails
                .iter()
                .find(|e| !e.trim().is_empty())
                .cloned()
                .unwrap_or_default()
        } else {
            display
        },
        company_name: input.company_name.trim().to_string(),
        job_title: input.job_title.trim().to_string(),
        emails: input
            .emails
            .into_iter()
            .map(|e| e.trim().to_string())
            .filter(|e| !e.is_empty())
            .collect(),
        mobile_phone: input.mobile_phone.trim().to_string(),
        business_phones: input
            .business_phones
            .into_iter()
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect(),
        home_phones: input
            .home_phones
            .into_iter()
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect(),
        personal_notes: input.personal_notes,
    };
    let saved = match contact_id.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(cid) => graph
            .update_contact(&token, &account.id, cid, folder_id.as_deref(), &upsert)
            .await
            .map_err(|e| format!("Failed updating contact: {e}"))?,
        None => graph
            .create_contact(&token, &account.id, folder_id.as_deref(), &upsert)
            .await
            .map_err(|e| format!("Failed creating contact: {e}"))?,
    };
    {
        let mut cache = lock_recover(&state.contacts);
        cache.retain(|c| !(c.account_id == account.id && c.contact_id == saved.contact_id));
        cache.push(saved.clone());
        cache.sort_by_key(|c| c.display_name.to_ascii_lowercase());
    }
    Ok(saved)
}

#[tauri::command]
pub async fn delete_contact(
    account_id: Option<String>,
    contact_id: String,
    state: State<'_, AppState>,
) -> Result<bool, String> {
    if contact_id.trim().is_empty() {
        return Err("Missing contact_id.".into());
    }
    let (account, token) = get_microsoft_account_and_token(&state, account_id.as_deref()).await?;
    let graph = GraphClient::new().map_err(|e| e.to_string())?;
    graph
        .delete_contact(&token, &contact_id)
        .await
        .map_err(|e| format!("Failed deleting contact: {e}"))?;
    {
        let mut cache = lock_recover(&state.contacts);
        cache.retain(|c| !(c.account_id == account.id && c.contact_id == contact_id));
    }
    lock_recover(&state.contact_photos).remove(&format!("{}|{contact_id}", account.id));
    Ok(true)
}

#[tauri::command]
pub async fn get_contact_photo(
    account_id: Option<String>,
    contact_id: String,
    state: State<'_, AppState>,
) -> Result<Option<String>, String> {
    if contact_id.trim().is_empty() {
        return Ok(None);
    }
    let (account, token) = get_microsoft_account_and_token(&state, account_id.as_deref()).await?;
    let cache_key = format!("{}|{contact_id}", account.id);
    if let Some(cached) = lock_recover(&state.contact_photos).get(&cache_key).cloned() {
        return Ok(cached);
    }
    let graph = GraphClient::new().map_err(|e| e.to_string())?;
    let data_url = match graph.get_contact_photo(&token, &contact_id).await {
        Ok(Some((_ct, bytes))) => {
            if let Ok(info) = validate_image(&bytes) {
                let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                Some(format!("data:{};base64,{b64}", info.mime_type))
            } else {
                None
            }
        }
        _ => None,
    };
    lock_recover(&state.contact_photos).insert(cache_key, data_url.clone());
    Ok(data_url)
}

#[tauri::command]
pub async fn upload_contact_photo(
    account_id: Option<String>,
    contact_id: String,
    path: String,
    state: State<'_, AppState>,
) -> Result<String, String> {
    if contact_id.trim().is_empty() {
        return Err("Save the contact first before setting a photo.".into());
    }
    let trimmed_path = path.trim();
    if trimmed_path.is_empty() {
        return Err("No photo file selected.".into());
    }
    let bytes = std::fs::read(trimmed_path)
        .map_err(|e| format!("Failed reading photo file: {e}"))?;
    if bytes.is_empty() || bytes.len() > 4 * 1024 * 1024 {
        return Err("Contact photo must be 4 MB or smaller.".into());
    }
    let info = validate_image(&bytes)
        .map_err(|e| format!("Unsupported or invalid image file: {e}"))?;
    if !matches!(info.mime_type, "image/jpeg" | "image/png" | "image/gif") {
        return Err(format!(
            "Microsoft Graph requires JPEG, PNG, or GIF for contact photos (got {}).",
            info.mime_type
        ));
    }
    let (account, token) = get_microsoft_account_and_token(&state, account_id.as_deref()).await?;
    let graph = GraphClient::new().map_err(|e| e.to_string())?;
    graph
        .upload_contact_photo(&token, &contact_id, info.mime_type, &bytes)
        .await
        .map_err(|e| format!("Failed uploading contact photo: {e}"))?;

    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    let data_url = format!("data:{};base64,{b64}", info.mime_type);
    let cache_key = format!("{}|{contact_id}", account.id);
    lock_recover(&state.contact_photos).insert(cache_key, Some(data_url.clone()));
    Ok(data_url)
}
