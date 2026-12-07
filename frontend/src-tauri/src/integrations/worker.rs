use std::sync::{Arc, OnceLock};
use std::time::Duration;

use chrono::Utc;
use sqlx::SqlitePool;
use tokio::sync::Notify;

use super::outbox::{self, MAX_ATTEMPTS};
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

pub fn notifier() -> Arc<Notify> {
    NOTIFIER.get_or_init(|| Arc::new(Notify::new())).clone()
}

/// Idempotent; safe to call from every place the DB pool is (re)initialised.
pub fn ensure_started(pool: SqlitePool) {
    if STARTED.set(()).is_err() {
        return;
    }
    tauri::async_runtime::spawn(run_forever(pool, notifier(), WorkerConfig::default()));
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
        Ok(r) => {
            let status = r.status().as_u16();
            let text = r.text().await.ok();
            SendResult { status: Some(status), body: text, error: None }
        }
        Err(e) => SendResult { status: None, body: None, error: Some(e.to_string()) },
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

/// Processes all currently-due rows once. Returns number handled.
pub async fn run_once(pool: &SqlitePool, client: &reqwest::Client, cfg: &WorkerConfig) -> Result<usize, sqlx::Error> {
    let rows = outbox::claim_due(pool, Utc::now(), 10).await?;
    let n = rows.len();
    for row in rows {
        let s = settings::load(pool).await?;
        let url = match (s.enabled, s.url_trimmed()) {
            (true, Some(u)) => u.to_string(),
            _ => {
                let next = Utc::now() + chrono::Duration::seconds(60);
                outbox::release_unattempted(pool, row.id, "webhook_disabled", next).await?;
                continue;
            }
        };
        let empty = serde_json::from_str::<serde_json::Value>(&row.payload)
            .ok()
            .and_then(|v| v.get("segments").and_then(|s| s.as_array().map(|a| a.is_empty())))
            .unwrap_or(false);
        if empty {
            outbox::mark_failed(pool, row.id, None, "no_commitment_candidates").await?;
            continue;
        }
        let ev = row.event_type.clone().unwrap_or_else(|| "meeting.completed".into());
        let res = send_event(client, &url, &ev, &row.event_id, row.payload.clone()).await;
        match classify(res.status) {
            Outcome::Delivered => outbox::mark_delivered(pool, row.id, res.status.unwrap(), Utc::now()).await?,
            Outcome::Permanent => {
                let msg = format!("http_{}", res.status.unwrap());
                outbox::mark_failed(pool, row.id, res.status, &msg).await?
            }
            Outcome::Retry => {
                let msg = res.error.clone().unwrap_or_else(|| format!("http_{}", res.status.unwrap_or(0)));
                if row.attempts >= MAX_ATTEMPTS {
                    outbox::mark_failed(pool, row.id, res.status, &format!("max_attempts: {}", msg)).await?;
                } else {
                    let secs = outbox::backoff_secs(row.attempts, cfg.backoff_base_secs);
                    let next = Utc::now() + chrono::Duration::seconds(secs as i64);
                    outbox::mark_retry(pool, row.id, res.status, &msg, next).await?;
                }
            }
        }
    }
    Ok(n)
}

pub async fn run_forever(pool: SqlitePool, notify: Arc<Notify>, cfg: WorkerConfig) {
    match outbox::reset_stale(&pool).await {
        Ok(n) if n > 0 => log::info!("Webhook worker: reset {} stale delivering rows", n),
        Err(e) => log::warn!("Webhook worker: reset_stale failed: {}", e),
        _ => {}
    }
    let client = build_client(cfg.request_timeout);
    loop {
        if let Err(e) = run_once(&pool, &client, &cfg).await {
            log::warn!("Webhook worker tick failed: {}", e);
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

    #[tokio::test]
    async fn permanent_failure_and_stale_reset() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(serve(listener, vec![401]));
        let pool = test_pool().await;
        enable(&pool, &format!("http://127.0.0.1:{}/hook", port), 0).await;
        outbox::enqueue_meeting(&pool, "m1", "Sync", &sample_segments(), Utc::now()).await.unwrap();
        // Simulate crash mid-delivery, then recovery.
        outbox::claim_due(&pool, Utc::now() + chrono::Duration::seconds(1), 10).await.unwrap();
        assert_eq!(outbox::list(&pool, 1).await.unwrap()[0].status, "delivering");
        assert_eq!(outbox::reset_stale(&pool).await.unwrap(), 1);
        let cfg = WorkerConfig { tick: Duration::from_millis(50), backoff_base_secs: 0, request_timeout: Duration::from_secs(5) };
        run_once(&pool, &build_client(cfg.request_timeout), &cfg).await.unwrap();
        let row = &outbox::list(&pool, 1).await.unwrap()[0];
        assert_eq!(row.status, "failed");
        assert_eq!(row.last_status_code, Some(401));
    }
}
