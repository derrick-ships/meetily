use std::sync::{Arc, OnceLock, RwLock};
use std::time::Duration;

use chrono::Utc;
use sqlx::SqlitePool;
use tokio::sync::Notify;

use super::outbox::{self, Claimed, MAX_ATTEMPTS};
use super::privacy;
use super::settings;

#[derive(Clone)]
pub struct WorkerConfig {
    pub tick: Duration,
    pub backoff_base_secs: u64,
    pub request_timeout: Duration,
}

impl Default for WorkerConfig {
    fn default() -> Self {
        Self { tick: Duration::from_secs(10), backoff_base_secs: 30, request_timeout: Duration::from_secs(20) }
    }
}

static NOTIFIER: OnceLock<Arc<Notify>> = OnceLock::new();
static STARTED: OnceLock<()> = OnceLock::new();
/// Always the most recently registered pool (the DB pool can be re-initialised).
static POOL: RwLock<Option<SqlitePool>> = RwLock::new(None);

const MAX_BODY_BYTES: usize = 4096;

pub fn notifier() -> Arc<Notify> {
    NOTIFIER.get_or_init(|| Arc::new(Notify::new())).clone()
}

/// Idempotent; safe to call from every place the DB pool is (re)initialised.
/// Updates the pool the worker uses on every call; spawns the loop only once.
pub fn ensure_started(pool: SqlitePool) {
    if let Ok(mut g) = POOL.write() {
        *g = Some(pool);
    }
    if STARTED.set(()).is_err() {
        return;
    }
    tauri::async_runtime::spawn(run_forever(notifier(), WorkerConfig::default()));
}

pub fn build_client(timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder().timeout(timeout).build().expect("reqwest client")
}

pub struct SendResult {
    pub status: Option<u16>,
    pub body: Option<String>,
    pub error: Option<String>,
}

pub async fn send_event(client: &reqwest::Client, url: &str, event_type: &str, event_id: &str, body: String) -> SendResult {
    let resp = client
        .post(url)
        .header("Content-Type", "application/json")
        .header("User-Agent", "meetily-webhook/1")
        .header("X-Meetily-Event", event_type)
        .header("X-Meetily-Event-Id", event_id)
        .body(body)
        .send()
        .await;
    match resp {
        Ok(mut r) => {
            let status = r.status().as_u16();
            let mut buf: Vec<u8> = Vec::new();
            while buf.len() < MAX_BODY_BYTES {
                match r.chunk().await {
                    Ok(Some(c)) => buf.extend_from_slice(&c),
                    _ => break,
                }
            }
            buf.truncate(MAX_BODY_BYTES);
            SendResult { status: Some(status), body: Some(String::from_utf8_lossy(&buf).into_owned()), error: None }
        }
        // The URL embeds the secret token: never let it into last_error / the UI.
        Err(e) => SendResult { status: None, body: None, error: Some(e.without_url().to_string()) },
    }
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Delivered,
    Permanent,
    Retry,
}

pub fn classify(status: Option<u16>) -> Outcome {
    match status {
        Some(s) if (200..300).contains(&s) => Outcome::Delivered,
        Some(413 | 400 | 401 | 403 | 405 | 410) => Outcome::Permanent,
        _ => Outcome::Retry,
    }
}

async fn process_row(pool: &SqlitePool, client: &reqwest::Client, cfg: &WorkerConfig, row: &Claimed) -> Result<(), sqlx::Error> {
    let s = settings::load(pool).await?;
    let url = match (s.enabled, s.url_trimmed()) {
        (true, Some(u)) => u.to_string(),
        _ => return outbox::skip_terminal(pool, row.id, "webhook_disabled").await,
    };
    if privacy::is_excluded(row.meeting_title.as_deref().unwrap_or(""), &s.excluded_keywords) {
        return outbox::skip_terminal(pool, row.id, "excluded_by_keyword").await;
    }
    if let Some(h) = &row.destination_hash {
        if *h != outbox::destination_hash(&url) {
            return outbox::skip_terminal(pool, row.id, "destination_changed").await;
        }
    }
    if row.payload.is_empty() {
        return outbox::mark_failed(pool, row.id, None, "empty_payload").await;
    }
    let empty = serde_json::from_str::<serde_json::Value>(&row.payload)
        .ok()
        .and_then(|v| v.get("segments").and_then(|s| s.as_array().map(|a| a.is_empty())))
        .unwrap_or(false);
    if empty {
        return outbox::mark_failed(pool, row.id, None, "no_commitment_candidates").await;
    }
    let ev = row.event_type.clone().unwrap_or_else(|| "meeting.completed".into());
    let res = send_event(client, &url, &ev, &row.event_id, row.payload.clone()).await;
    match classify(res.status) {
        Outcome::Delivered => outbox::mark_delivered(pool, row.id, res.status.unwrap(), Utc::now()).await,
        Outcome::Permanent => {
            let msg = format!("http_{}", res.status.unwrap());
            outbox::mark_failed(pool, row.id, res.status, &msg).await
        }
        Outcome::Retry => {
            let msg = res.error.clone().unwrap_or_else(|| format!("http_{}", res.status.unwrap_or(0)));
            if row.attempts >= MAX_ATTEMPTS {
                outbox::mark_failed(pool, row.id, res.status, &format!("max_attempts: {}", msg)).await
            } else {
                // claim_due already incremented attempts, so the first retry is attempts == 1.
                let secs = outbox::backoff_secs(row.attempts - 1, cfg.backoff_base_secs);
                let next = Utc::now() + chrono::Duration::seconds(secs as i64);
                outbox::mark_retry(pool, row.id, res.status, &msg, next).await
            }
        }
    }
}

/// Processes all currently-due rows once. Returns number handled.
/// Single sequential worker, so resetting stale 'delivering' rows here is safe.
pub async fn run_once(pool: &SqlitePool, client: &reqwest::Client, cfg: &WorkerConfig) -> Result<usize, sqlx::Error> {
    let reset = outbox::reset_stale(pool).await?;
    if reset > 0 {
        log::info!("Webhook worker: reset {} stale delivering rows", reset);
    }
    let rows = outbox::claim_due(pool, Utc::now(), 10).await?;
    let n = rows.len();
    for row in rows {
        if let Err(e) = process_row(pool, client, cfg, &row).await {
            log::warn!("Webhook worker: row {} failed: {}", row.id, e);
            let next = Utc::now() + chrono::Duration::seconds(60);
            if let Err(e2) = outbox::release_unattempted(pool, row.id, "worker_error", next).await {
                log::warn!("Webhook worker: could not release row {}: {}", row.id, e2);
            }
        }
    }
    Ok(n)
}

pub async fn run_forever(notify: Arc<Notify>, cfg: WorkerConfig) {
    let client = build_client(cfg.request_timeout);
    loop {
        let pool = POOL.read().ok().and_then(|g| g.clone());
        if let Some(pool) = pool {
            if let Err(e) = run_once(&pool, &client, &cfg).await {
                log::warn!("Webhook worker tick failed: {}", e);
            }
        }
        tokio::select! {
            _ = tokio::time::sleep(cfg.tick) => {}
            _ = notify.notified() => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::integrations::outbox::tests::{enable, test_pool};
    use crate::integrations::payload::sample_segments;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn classification() {
        assert_eq!(classify(Some(200)), Outcome::Delivered);
        assert_eq!(classify(Some(204)), Outcome::Delivered);
        for c in [400, 401, 403, 405, 410, 413] {
            assert_eq!(classify(Some(c)), Outcome::Permanent);
        }
        for c in [404, 408, 429, 500, 503] {
            assert_eq!(classify(Some(c)), Outcome::Retry);
        }
        assert_eq!(classify(None), Outcome::Retry);
    }

    async fn serve(listener: TcpListener, codes: Vec<u16>) {
        for code in codes {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            loop {
                let n = sock.read(&mut tmp).await.unwrap();
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buf[..pos]).to_lowercase();
                    let cl = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap()))
                        .unwrap_or(0);
                    if buf.len() >= pos + 4 + cl {
                        break;
                    }
                }
            }
            let resp = format!("HTTP/1.1 {} X\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok", code);
            sock.write_all(resp.as_bytes()).await.unwrap();
            let _ = sock.shutdown().await;
        }
    }

    #[tokio::test]
    async fn retries_500_then_delivers() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(serve(listener, vec![500, 200]));

        let pool = test_pool().await;
        enable(&pool, &format!("http://127.0.0.1:{}/hook", port), 0).await;
        outbox::enqueue_meeting(&pool, "m1", "Sync", &sample_segments(), Utc::now()).await.unwrap();

        let cfg = WorkerConfig { tick: Duration::from_millis(50), backoff_base_secs: 0, request_timeout: Duration::from_secs(5) };
        let client = build_client(cfg.request_timeout);
        let deadline = std::time::Instant::now() + Duration::from_secs(4);
        loop {
            run_once(&pool, &client, &cfg).await.unwrap();
            let row = &outbox::list(&pool, 1).await.unwrap()[0];
            if row.status == "delivered" {
                assert_eq!(row.attempts, Some(2));
                assert_eq!(row.last_status_code, Some(200));
                assert!(row.delivered_at.is_some());
                break;
            }
            assert!(std::time::Instant::now() < deadline, "not delivered: {:?}", row);
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    fn fast_cfg(base: u64) -> WorkerConfig {
        WorkerConfig { tick: Duration::from_millis(50), backoff_base_secs: base, request_timeout: Duration::from_secs(5) }
    }

    async fn payload_of(pool: &SqlitePool, id: i64) -> String {
        sqlx::query_scalar("SELECT payload FROM webhook_outbox WHERE id = ?").bind(id).fetch_one(pool).await.unwrap()
    }

    #[tokio::test]
    async fn permanent_failure_and_stale_reset() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(serve(listener, vec![401]));
        let pool = test_pool().await;
        enable(&pool, &format!("http://127.0.0.1:{}/hook", port), 0).await;
        outbox::enqueue_meeting(&pool, "m1", "Sync", &sample_segments(), Utc::now()).await.unwrap();
        // Simulate crash mid-delivery; run_once itself must recover the stale row.
        outbox::claim_due(&pool, Utc::now() + chrono::Duration::seconds(1), 10).await.unwrap();
        assert_eq!(outbox::list(&pool, 1).await.unwrap()[0].status, "delivering");
        let cfg = fast_cfg(0);
        run_once(&pool, &build_client(cfg.request_timeout), &cfg).await.unwrap();
        let row = &outbox::list(&pool, 1).await.unwrap()[0];
        assert_eq!(row.status, "failed");
        assert_eq!(row.last_status_code, Some(401));
    }

    #[tokio::test]
    async fn delivered_row_has_payload_cleared() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(serve(listener, vec![200]));
        let pool = test_pool().await;
        enable(&pool, &format!("http://127.0.0.1:{}/hook", port), 0).await;
        outbox::enqueue_meeting(&pool, "m1", "Sync", &sample_segments(), Utc::now()).await.unwrap();
        let cfg = fast_cfg(0);
        run_once(&pool, &build_client(cfg.request_timeout), &cfg).await.unwrap();
        let row = &outbox::list(&pool, 1).await.unwrap()[0];
        assert_eq!(row.status, "delivered");
        assert_eq!(payload_of(&pool, row.id).await, "");
    }

    #[tokio::test]
    async fn error_text_never_contains_the_url_and_first_backoff_equals_base() {
        // Port 1 on loopback: connection refused. The path stands in for the secret token.
        let pool = test_pool().await;
        enable(&pool, "http://127.0.0.1:1/hook/SECRETTOKEN123", 0).await;
        outbox::enqueue_meeting(&pool, "m1", "Sync", &sample_segments(), Utc::now()).await.unwrap();
        let cfg = fast_cfg(30);
        let before = Utc::now();
        run_once(&pool, &build_client(cfg.request_timeout), &cfg).await.unwrap();
        let row = &outbox::list(&pool, 1).await.unwrap()[0];
        assert_eq!(row.status, "pending");
        let err = row.last_error.clone().unwrap();
        assert!(!err.contains("SECRETTOKEN123") && !err.contains("127.0.0.1"), "leaked: {}", err);
        let next = chrono::DateTime::parse_from_rfc3339(row.next_attempt_at.as_deref().unwrap()).unwrap().with_timezone(&Utc);
        let delay = (next - before).num_seconds();
        assert!((28..=33).contains(&delay), "first retry delay was {}s", delay);
    }

    #[tokio::test]
    async fn send_time_rechecks_skip_rows() {
        let cfg = fast_cfg(0);
        let client = build_client(cfg.request_timeout);

        // Webhook disabled after enqueue.
        let pool = test_pool().await;
        enable(&pool, "https://example.com/hook", 0).await;
        outbox::enqueue_meeting(&pool, "m1", "Sync", &sample_segments(), Utc::now()).await.unwrap();
        let mut s = settings::load(&pool).await.unwrap();
        s.enabled = false;
        settings::save(&pool, &s).await.unwrap();
        run_once(&pool, &client, &cfg).await.unwrap();
        let row = &outbox::list(&pool, 1).await.unwrap()[0];
        assert_eq!((row.status.as_str(), row.last_error.as_deref()), ("skipped", Some("webhook_disabled")));
        assert_eq!(payload_of(&pool, row.id).await, "");

        // Keyword added after enqueue.
        let pool = test_pool().await;
        enable(&pool, "https://example.com/hook", 0).await;
        outbox::enqueue_meeting(&pool, "m1", "Quarterly sync", &sample_segments(), Utc::now()).await.unwrap();
        let mut s = settings::load(&pool).await.unwrap();
        s.excluded_keywords.push("quarterly".into());
        settings::save(&pool, &s).await.unwrap();
        run_once(&pool, &client, &cfg).await.unwrap();
        let row = &outbox::list(&pool, 1).await.unwrap()[0];
        assert_eq!((row.status.as_str(), row.last_error.as_deref()), ("skipped", Some("excluded_by_keyword")));
        assert_eq!(payload_of(&pool, row.id).await, "");

        // Destination changed after enqueue.
        let pool = test_pool().await;
        enable(&pool, "https://example.com/hook-a", 0).await;
        outbox::enqueue_meeting(&pool, "m1", "Sync", &sample_segments(), Utc::now()).await.unwrap();
        enable(&pool, "https://example.com/hook-b", 0).await;
        run_once(&pool, &client, &cfg).await.unwrap();
        let row = &outbox::list(&pool, 1).await.unwrap()[0];
        assert_eq!((row.status.as_str(), row.last_error.as_deref()), ("skipped", Some("destination_changed")));
        assert_eq!(payload_of(&pool, row.id).await, "");
    }
}
