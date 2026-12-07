use chrono::{DateTime, Duration, SecondsFormat, Utc};
use serde::Serialize;
use sqlx::SqlitePool;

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
    let filtered = privacy::apply(&s.privacy_mode, segments, &s.owner_aliases);
    let p = payload::build(BuildArgs {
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
    let body = serde_json::to_string(&p).expect("payload serializes");

    let (status, err, next): (&str, Option<&str>, Option<String>) =
        if privacy::is_excluded(title, &s.excluded_keywords) {
            ("skipped", Some("excluded_by_keyword"), None)
        } else if filtered.segments.is_empty() {
            ("skipped", Some("no_commitment_candidates"), None)
        } else {
            ("pending", None, Some(ts(now + Duration::seconds(s.grace_seconds.max(0)))))
        };

    let res = sqlx::query(
        "INSERT OR IGNORE INTO webhook_outbox \
         (event_id, event_type, meeting_id, meeting_title, payload, status, attempts, next_attempt_at, last_error, created_at) \
         VALUES (?, 'meeting.completed', ?, ?, ?, ?, 0, ?, ?, ?)",
    )
    .bind(&event_id)
    .bind(meeting_id)
    .bind(title)
    .bind(body)
    .bind(status)
    .bind(next)
    .bind(err)
    .bind(ts(now))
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
    pub payload: String,
    pub attempts: i64,
}

/// Atomically flips due 'pending' rows to 'delivering' (attempts += 1).
pub async fn claim_due(pool: &SqlitePool, now: DateTime<Utc>, limit: i64) -> Result<Vec<Claimed>, sqlx::Error> {
    sqlx::query_as::<_, Claimed>(
        "UPDATE webhook_outbox SET status = 'delivering', attempts = COALESCE(attempts, 0) + 1 \
         WHERE id IN (SELECT id FROM webhook_outbox WHERE status = 'pending' \
                      AND (next_attempt_at IS NULL OR next_attempt_at <= ?) ORDER BY id LIMIT ?) \
         RETURNING id, event_id, event_type, payload, attempts",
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
         delivered_at = ?, next_attempt_at = NULL WHERE id = ?",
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

pub async fn retry(pool: &SqlitePool, id: i64) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query(
        "UPDATE webhook_outbox SET status = 'pending', attempts = 0, next_attempt_at = ?, last_error = NULL \
         WHERE id = ? AND status IN ('failed', 'skipped')",
    )
    .bind(ts(Utc::now()))
    .bind(id)
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

pub async fn skip(pool: &SqlitePool, id: i64) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query(
        "UPDATE webhook_outbox SET status = 'skipped', last_error = 'skipped_by_user', next_attempt_at = NULL \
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
        assert!(claim_due(&pool, now + Duration::hours(1), 10).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn skip_and_retry_transitions() {
        let pool = test_pool().await;
        enable(&pool, "https://example.com/hook", 60).await;
        enqueue_meeting(&pool, "m1", "Sync", &sample_segments(), Utc::now()).await.unwrap();
        let id = list(&pool, 1).await.unwrap()[0].id;
        assert!(skip(&pool, id).await.unwrap());
        assert!(!skip(&pool, id).await.unwrap());
        assert!(retry(&pool, id).await.unwrap());
        assert_eq!(list(&pool, 1).await.unwrap()[0].status, "pending");
    }
}
