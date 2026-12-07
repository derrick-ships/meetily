use serde::Serialize;
use tauri::State;

use super::outbox::{self, Delivery};
use super::payload::{self, BuildArgs};
use super::privacy;
use super::settings::{self, WebhookSettings};
use super::worker;
use crate::state::AppState;

#[tauri::command]
pub async fn webhook_get_settings(state: State<'_, AppState>) -> Result<WebhookSettings, String> {
    settings::load(state.db_manager.pool()).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn webhook_save_settings(state: State<'_, AppState>, settings: WebhookSettings) -> Result<(), String> {
    settings::save(state.db_manager.pool(), &settings).await
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TestResult {
    pub ok: bool,
    pub status_code: Option<u16>,
    pub body: Option<String>,
    pub error: Option<String>,
}

fn truncate_chars(s: String, max: usize) -> String {
    if s.chars().count() <= max {
        s
    } else {
        s.chars().take(max).collect()
    }
}

#[tauri::command]
pub async fn webhook_send_test(state: State<'_, AppState>) -> Result<TestResult, String> {
    let s = settings::load(state.db_manager.pool()).await.map_err(|e| e.to_string())?;
    let fail = |msg: &str| TestResult { ok: false, status_code: None, body: None, error: Some(msg.into()) };
    let Some(url) = s.url_trimmed().map(str::to_string) else {
        return Ok(fail("No webhook URL configured"));
    };
    if let Err(e) = settings::validate_url(&url) {
        return Ok(fail(&e));
    }
    let all = payload::sample_segments();
    let f = privacy::apply(&s.privacy_mode, &all, &s.owner_aliases);
    let event_id = uuid::Uuid::new_v4().to_string();
    let p = payload::build(BuildArgs {
        event: "meeting.test",
        event_id: event_id.clone(),
        dry_run: true,
        meeting_id: "meeting-test",
        title: "Meetily webhook test",
        timezone: &s.timezone,
        aliases: &s.owner_aliases,
        mode: &s.privacy_mode,
        segments_total: all.len(),
        truncated: f.truncated,
        segments: &f.segments,
        now: chrono::Utc::now(),
    });
    let body = serde_json::to_string(&p).map_err(|e| e.to_string())?;
    let client = worker::build_client(std::time::Duration::from_secs(20));
    let r = worker::send_event(&client, &url, "meeting.test", &event_id, body).await;
    Ok(TestResult {
        ok: matches!(worker::classify(r.status), worker::Outcome::Delivered),
        status_code: r.status,
        body: r.body.map(|b| truncate_chars(b, 2000)),
        error: r.error,
    })
}

#[tauri::command]
pub async fn webhook_list_deliveries(state: State<'_, AppState>, limit: Option<i64>) -> Result<Vec<Delivery>, String> {
    outbox::list(state.db_manager.pool(), limit.unwrap_or(20)).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn webhook_retry_delivery(state: State<'_, AppState>, id: i64) -> Result<(), String> {
    let changed = outbox::retry(state.db_manager.pool(), id).await.map_err(|e| e.to_string())?;
    if !changed {
        return Err("Only failed or skipped deliveries can be retried".into());
    }
    worker::notifier().notify_one();
    Ok(())
}

#[tauri::command]
pub async fn webhook_skip_delivery(state: State<'_, AppState>, id: i64) -> Result<(), String> {
    let changed = outbox::skip(state.db_manager.pool(), id).await.map_err(|e| e.to_string())?;
    if !changed {
        return Err("Only pending deliveries can be skipped".into());
    }
    Ok(())
}
