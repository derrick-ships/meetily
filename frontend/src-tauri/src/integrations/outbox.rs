use chrono::{DateTime, Duration, SecondsFormat, Utc};
use serde::Serialize;
use sqlx::SqlitePool;

use sha2::{Digest, Sha256};

use super::payload::{self, BuildArgs};
use super::privacy::{self, Segment};
use super::settings;

pub const MAX_ATTEMPTS: i64 = 8;
pub const MAX_BACKOFF_SECS: u64 = 3600;

/// Fixed-width UTC timestamp so lexicographic comparison == chronological.
pub fn ts(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// min(base * 2^attempts, 3600).
pub fn backoff_secs(attempts: i64, base_secs: u64) -> u64 {
    let exp = attempts.clamp(0, 20) as u32;
    base_secs.saturating_mul(1u64 << exp).min(MAX_BACKOFF_SECS)
}

/// Short fingerprint of a destination URL (never the URL itself).
pub fn destination_hash(url: &str) -> String {
    let d = Sha256::digest(url.trim().as_bytes());
    d.iter().take(8).map(|b| format!("{:02x}", b)).collect()
}

#[derive(Debug, PartialEq)]
pub enum EnqueueOutcome {
    NotEnqueued,
    Duplicate,
    Skipped(&'static str),
    Queued,
}

pub async fn enqueue_meeting(
    pool: &SqlitePool,
    meeting_id: &str,
    title: &str,
    segments: &[Segment],
    now: DateTime<Utc>,
) -> Result<EnqueueOutcome, sqlx::Error> {
    let s = settings::load(pool).await?;
    if !s.enabled || s.url_trimmed().is_none() {
        return Ok(EnqueueOutcome::NotEnqueued);
    }
    let event_id = payload::event_id_for(meeting_id);
    let url = s.url_trimmed().unwrap_or_default().to_string();

    // Skipped rows never keep a transcript on disk (payload = '').
    let mut body = String::new();
    let (status, err, next, dest): (&str, Option<&str>, Option<String>, Option<String>) =
        if privacy::is_excluded(title, &s.excluded_keywords) {
            ("skipped", Some("excluded_by_keyword"), None, None)
        } else {
            let filtered = privacy::apply(&s.privacy_mode, segments, &s.owner_aliases);
            if filtered.segments.is_empty() {
                ("skipped", Some("no_commitment_candidates"), None, None)
            } else {
                let p = payload::build_budgeted(BuildArgs {
                    event: "meeting.completed",
                    event_id: event_id.clone(),
                    dry_run: false,
                    meeting_id,
                    title,
                    timezone: &s.timezone,
                    aliases: &s.owner_aliases,
                    mode: &s.privacy_mode,
                    segments_total: segments.len(),
                    truncated: filtered.truncated,
                    segments: &filtered.segments,
                    now,
                });
                body = serde_json::to_string(&p).expect("payload serializes");
                (
                    "pending",
                    None,
                    Some(ts(now + Duration::seconds(s.grace_seconds.max(0)))),
                    Some(destination_hash(&url)),
                )
            }
        };

    let res = sqlx::query(
        "INSERT OR IGNORE INTO webhook_outbox \
         (event_id, event_type, meeting_id, meeting_title, payload, status, attempts, next_attempt_at, last_error, created_at, destination_hash) \
         VALUES (?, 'meeting.completed', ?, ?, ?, ?, 0, ?, ?, ?, ?)",
    )
    .bind(&event_id)
    .bind(meeting_id)
    .bind(title)
    .bind(body)
    .bind(status)
    .bind(next)
    .bind(err)
    .bind(ts(now))
    .bind(dest)
    .execute(pool)
    .await?;

    if res.rows_affected() == 0 {
        return Ok(EnqueueOutcome::Duplicate);
    }
    Ok(match err {
        Some(e) => EnqueueOutcome::Skipped(e),
        None => EnqueueOutcome::Queued,
    })
}

#[derive(Debug, sqlx::FromRow)]
pub struct Claimed {
    pub id: i64,
    pub event_id: String,
    pub event_type: Option<String>,
    pub meeting_title: Option<String>,
    pub payload: String,
    pub attempts: i64,
    pub destination_hash: Option<String>,
}

/// Atomically flips due 'pending' rows to 'delivering' (attempts += 1).
pub async fn claim_due(pool: &SqlitePool, now: DateTime<Utc>, limit: i64) -> Result<Vec<Claimed>, sqlx::Error> {
    sqlx::query_as::<_, Claimed>(
        "UPDATE webhook_outbox SET status = 'delivering', attempts = COALESCE(attempts, 0) + 1 \
         WHERE id IN (SELECT id FROM webhook_outbox WHERE status = 'pending' \
                      AND (next_attempt_at IS NULL OR next_attempt_at <= ?) ORDER BY id LIMIT ?) \
         RETURNING id, event_id, event_type, meeting_title, payload, attempts, destination_hash",
    )
    .bind(ts(now))
    .bind(limit)
    .fetch_all(pool)
    .await
}

pub async fn reset_stale(pool: &SqlitePool) -> Result<u64, sqlx::Error> {
    Ok(sqlx::query("UPDATE webhook_outbox SET status = 'pending' WHERE status = 'delivering'")
        .execute(pool)
        .await?
        .rows_affected())
}

pub async fn mark_delivered(pool: &SqlitePool, id: i64, code: u16, now: DateTime<Utc>) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE webhook_outbox SET status = 'delivered', last_status_code = ?, last_error = NULL, \
         delivered_at = ?, next_attempt_at = NULL, payload = '' WHERE id = ?",
    )
    .bind(code as i64)
    .bind(ts(now))
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn mark_failed(pool: &SqlitePool, id: i64, code: Option<u16>, err: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE webhook_outbox SET status = 'failed', last_status_code = ?, last_error = ?, next_attempt_at = NULL WHERE id = ?",
    )
    .bind(code.map(|c| c as i64))
    .bind(err)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn mark_retry(
    pool: &SqlitePool,
    id: i64,
    code: Option<u16>,
    err: &str,
    next: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE webhook_outbox SET status = 'pending', last_status_code = ?, last_error = ?, next_attempt_at = ? WHERE id = ?",
    )
    .bind(code.map(|c| c as i64))
    .bind(err)
    .bind(ts(next))
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Put a claimed row back without counting the attempt (e.g. webhook disabled).
pub async fn release_unattempted(pool: &SqlitePool, id: i64, err: &str, next: DateTime<Utc>) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE webhook_outbox SET status = 'pending', attempts = MAX(COALESCE(attempts, 1) - 1, 0), \
         last_error = ?, next_attempt_at = ? WHERE id = ?",
    )
    .bind(err)
    .bind(ts(next))
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

#[derive(Debug, Serialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct Delivery {
    pub id: i64,
    pub event_id: String,
    pub event_type: Option<String>,
    pub meeting_id: Option<String>,
    pub meeting_title: Option<String>,
    pub status: String,
    pub attempts: Option<i64>,
    pub next_attempt_at: Option<String>,
    pub last_error: Option<String>,
    pub last_status_code: Option<i64>,
    pub created_at: Option<String>,
    pub delivered_at: Option<String>,
}

pub async fn list(pool: &SqlitePool, limit: i64) -> Result<Vec<Delivery>, sqlx::Error> {
    sqlx::query_as::<_, Delivery>(
        "SELECT id, event_id, event_type, meeting_id, meeting_title, status, attempts, next_attempt_at, \
         last_error, last_status_code, created_at, delivered_at FROM webhook_outbox ORDER BY id DESC LIMIT ?",
    )
    .bind(limit.clamp(1, 500))
    .fetch_all(pool)
    .await
}

/// Terminal skip by the worker (any non-terminal state); drops the stored transcript.
pub async fn skip_terminal(pool: &SqlitePool, id: i64, reason: &str) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE webhook_outbox SET status = 'skipped', last_error = ?, next_attempt_at = NULL, payload = '' WHERE id = ?")
        .bind(reason)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn retry(pool: &SqlitePool, id: i64) -> Result<(), String> {
    let row: Option<(String, Option<String>, String)> =
        sqlx::query_as("SELECT status, last_error, payload FROM webhook_outbox WHERE id = ?")
            .bind(id)
            .fetch_optional(pool)
            .await
            .map_err(|e| e.to_string())?;
    let Some((status, last_error, payload)) = row else {
        return Err("Delivery not found".into());
    };
    if last_error.as_deref() == Some("excluded_by_keyword") {
        return Err("excluded by keyword \u{2014} edit the keyword list to allow it".into());
    }
    if payload.is_empty() {
        return Err("No transcript is retained for this delivery, so it cannot be retried".into());
    }
    if status != "failed" && status != "skipped" {
        return Err("Only failed or skipped deliveries can be retried".into());
    }
    sqlx::query(
        "UPDATE webhook_outbox SET status = 'pending', attempts = 0, next_attempt_at = ?, last_error = NULL \
         WHERE id = ? AND status IN ('failed', 'skipped')",
    )
    .bind(ts(Utc::now()))
    .bind(id)
    .execute(pool)
    .await
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub async fn skip(pool: &SqlitePool, id: i64) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query(
        "UPDATE webhook_outbox SET status = 'skipped', last_error = 'skipped_by_user', next_attempt_at = NULL, payload = '' \
         WHERE id = ? AND status = 'pending'",
    )
    .bind(id)
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::integrations::payload::sample_segments;

    pub async fn test_pool() -> SqlitePool {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        pool
    }

    pub async fn enable(pool: &SqlitePool, url: &str, grace: i64) {
        let mut s = settings::load(pool).await.unwrap();
        s.enabled = true;
        s.url = Some(url.into());
        s.grace_seconds = grace;
        settings::save(pool, &s).await.unwrap();
    }

    #[test]
    fn backoff_schedule() {
        assert_eq!(backoff_secs(0, 30), 30);
        assert_eq!(backoff_secs(1, 30), 60);
        assert_eq!(backoff_secs(2, 30), 120);
        assert_eq!(backoff_secs(6, 30), 1920);
        assert_eq!(backoff_secs(7, 30), 3600);
        assert_eq!(backoff_secs(50, 30), 3600);
        assert_eq!(backoff_secs(3, 0), 0);
    }

    #[tokio::test]
    async fn disabled_or_no_url_does_not_enqueue() {
        let pool = test_pool().await;
        let o = enqueue_meeting(&pool, "m1", "Sync", &sample_segments(), Utc::now()).await.unwrap();
        assert_eq!(o, EnqueueOutcome::NotEnqueued);
        assert!(list(&pool, 20).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn enqueue_is_idempotent_and_applies_grace() {
        let pool = test_pool().await;
        enable(&pool, "https://example.com/hook", 60).await;
        let now = Utc::now();
        assert_eq!(enqueue_meeting(&pool, "m1", "Sync", &sample_segments(), now).await.unwrap(), EnqueueOutcome::Queued);
        assert_eq!(enqueue_meeting(&pool, "m1", "Sync", &sample_segments(), now).await.unwrap(), EnqueueOutcome::Duplicate);
        let rows = list(&pool, 20).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].status, "pending");
        assert_eq!(rows[0].event_id, payload::event_id_for("m1"));
        // Not due during grace period.
        assert!(claim_due(&pool, now, 10).await.unwrap().is_empty());
        assert_eq!(claim_due(&pool, now + Duration::seconds(61), 10).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn keyword_and_no_candidates_are_skipped() {
        let pool = test_pool().await;
        enable(&pool, "https://example.com/hook", 0).await;
        let now = Utc::now();
        let o = enqueue_meeting(&pool, "m1", "Confidential board call", &sample_segments(), now).await.unwrap();
        assert_eq!(o, EnqueueOutcome::Skipped("excluded_by_keyword"));
        let small = vec![Segment { idx: 0, speaker: None, start: None, end: None, text: "nice weather".into() }];
        let o = enqueue_meeting(&pool, "m2", "Chat", &small, now).await.unwrap();
        assert_eq!(o, EnqueueOutcome::Skipped("no_commitment_candidates"));
        let rows = list(&pool, 20).await.unwrap();
        assert!(rows.iter().all(|r| r.status == "skipped"));
        assert_eq!(rows[1].last_error.as_deref(), Some("excluded_by_keyword"));
        // No transcript retained for skipped rows, and excluded rows cannot be retried.
        for r in &rows {
            assert_eq!(payload_of(&pool, r.id).await, "");
        }
        let err = retry(&pool, rows[1].id).await.unwrap_err();
        assert!(err.contains("excluded by keyword"), "{}", err);
        assert!(retry(&pool, rows[0].id).await.is_err());
        assert!(claim_due(&pool, now + Duration::hours(1), 10).await.unwrap().is_empty());
    }

    async fn payload_of(pool: &SqlitePool, id: i64) -> String {
        sqlx::query_scalar("SELECT payload FROM webhook_outbox WHERE id = ?").bind(id).fetch_one(pool).await.unwrap()
    }

    #[tokio::test]
    async fn skip_clears_payload_and_retry_needs_payload() {
        let pool = test_pool().await;
        enable(&pool, "https://example.com/hook", 60).await;
        enqueue_meeting(&pool, "m1", "Sync", &sample_segments(), Utc::now()).await.unwrap();
        let id = list(&pool, 1).await.unwrap()[0].id;
        assert!(!payload_of(&pool, id).await.is_empty());
        assert!(skip(&pool, id).await.unwrap());
        assert!(!skip(&pool, id).await.unwrap());
        assert_eq!(payload_of(&pool, id).await, "");
        assert!(retry(&pool, id).await.is_err());
    }

    #[tokio::test]
    async fn failed_rows_are_retryable() {
        let pool = test_pool().await;
        enable(&pool, "https://example.com/hook", 60).await;
        enqueue_meeting(&pool, "m1", "Sync", &sample_segments(), Utc::now()).await.unwrap();
        let id = list(&pool, 1).await.unwrap()[0].id;
        mark_failed(&pool, id, Some(500), "x").await.unwrap();
        retry(&pool, id).await.unwrap();
        assert_eq!(list(&pool, 1).await.unwrap()[0].status, "pending");
    }
}
