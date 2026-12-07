use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WebhookSettings {
    pub enabled: bool,
    pub url: Option<String>,
    pub privacy_mode: String,
    pub owner_aliases: Vec<String>,
    pub excluded_keywords: Vec<String>,
    pub timezone: String,
    pub grace_seconds: i64,
}

impl WebhookSettings {
    pub fn url_trimmed(&self) -> Option<&str> {
        self.url.as_deref().map(str::trim).filter(|u| !u.is_empty())
    }
}

pub fn validate_url(url: &str) -> Result<(), String> {
    if url.starts_with("https://") && url.len() > "https://".len() {
        return Ok(());
    }
    for prefix in ["http://localhost", "http://127.0.0.1"] {
        if let Some(rest) = url.strip_prefix(prefix) {
            if rest.is_empty() || rest.starts_with(':') || rest.starts_with('/') {
                return Ok(());
            }
        }
    }
    Err("Webhook URL must start with https:// (http:// is only allowed for localhost / 127.0.0.1)".into())
}

pub fn validate(s: &WebhookSettings) -> Result<(), String> {
    if let Some(u) = s.url_trimmed() {
        validate_url(u)?;
    }
    if s.privacy_mode != "excerpts" && s.privacy_mode != "full" {
        return Err("privacyMode must be 'excerpts' or 'full'".into());
    }
    if s.grace_seconds < 0 || s.grace_seconds > 3600 {
        return Err("graceSeconds must be between 0 and 3600".into());
    }
    Ok(())
}

type Row = (i64, Option<String>, String, String, String, String, i64);

pub async fn load(pool: &SqlitePool) -> Result<WebhookSettings, sqlx::Error> {
    let row: Row = sqlx::query_as(
        "SELECT enabled, url, privacy_mode, owner_aliases, excluded_keywords, timezone, grace_seconds \
         FROM webhook_settings WHERE id = 1",
    )
    .fetch_one(pool)
    .await?;
    Ok(WebhookSettings {
        enabled: row.0 != 0,
        url: row.1,
        privacy_mode: row.2,
        owner_aliases: serde_json::from_str(&row.3).unwrap_or_default(),
        excluded_keywords: serde_json::from_str(&row.4).unwrap_or_default(),
        timezone: row.5,
        grace_seconds: row.6,
    })
}

pub async fn save(pool: &SqlitePool, s: &WebhookSettings) -> Result<(), String> {
    validate(s)?;
    let clean = |v: &[String]| -> Vec<String> {
        v.iter().map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()
    };
    let url = s.url_trimmed().map(str::to_string);
    sqlx::query(
        "UPDATE webhook_settings SET enabled = ?, url = ?, privacy_mode = ?, owner_aliases = ?, \
         excluded_keywords = ?, timezone = ?, grace_seconds = ?, updated_at = ? WHERE id = 1",
    )
    .bind(s.enabled as i64)
    .bind(url)
    .bind(&s.privacy_mode)
    .bind(serde_json::to_string(&clean(&s.owner_aliases)).unwrap())
    .bind(serde_json::to_string(&clean(&s.excluded_keywords)).unwrap())
    .bind(s.timezone.trim())
    .bind(s.grace_seconds)
    .bind(chrono::Utc::now().to_rfc3339())
    .execute(pool)
    .await
    .map_err(|e| e.to_string())?;
    Ok(())
}
