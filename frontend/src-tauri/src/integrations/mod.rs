//! Outbound webhook integration: posts a privacy-filtered `meeting.completed`
//! event to a user-configured URL via a durable SQLite outbox.

pub mod commands;
pub mod outbox;
pub mod payload;
pub mod privacy;
pub mod settings;
pub mod worker;

use sqlx::SqlitePool;

/// Called after a transcript is saved. Never fails the caller; errors are logged.
pub async fn on_transcript_saved(
    pool: &SqlitePool,
    meeting_id: &str,
    title: &str,
    segments: Vec<privacy::Segment>,
) {
    match outbox::enqueue_meeting(pool, meeting_id, title, &segments, chrono::Utc::now()).await {
        Ok(outcome) => {
            log::info!("Webhook enqueue for {}: {:?}", meeting_id, outcome);
            if matches!(outcome, outbox::EnqueueOutcome::Queued) {
                worker::notifier().notify_one();
            }
        }
        Err(e) => log::warn!("Webhook enqueue failed for {}: {}", meeting_id, e),
    }
}
