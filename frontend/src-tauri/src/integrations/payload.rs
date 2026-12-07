use chrono::{DateTime, Duration, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::privacy::{self, Segment};

#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct Payload {
    pub schema_version: u32,
    pub event: String,
    pub event_id: String,
    pub dry_run: bool,
    pub sent_by: String,
    pub meeting: MeetingInfo,
    pub owner: OwnerInfo,
    pub privacy: PrivacyInfo,
    pub segments: Vec<PayloadSegment>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct MeetingInfo {
    pub id: String,
    pub title: String,
    pub started_at: String,
    pub ended_at: String,
    pub duration_seconds: u64,
    pub timezone: String,
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct OwnerInfo {
    pub aliases: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct PrivacyInfo {
    pub mode: String,
    pub segments_total: usize,
    pub segments_included: usize,
    pub truncated: bool,
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct PayloadSegment {
    pub idx: usize,
    pub speaker: Option<String>,
    pub start: Option<f64>,
    pub end: Option<f64>,
    pub text: String,
}

/// Deterministic: first 32 hex chars of sha256("meeting.completed:" + meeting_id).
pub fn event_id_for(meeting_id: &str) -> String {
    let digest = Sha256::digest(format!("meeting.completed:{}", meeting_id).as_bytes());
    let mut s = String::with_capacity(64);
    for b in digest.iter() {
        s.push_str(&format!("{:02x}", b));
    }
    s.truncate(32);
    s
}

#[derive(Clone)]
pub struct BuildArgs<'a> {
    pub event: &'a str,
    pub event_id: String,
    pub dry_run: bool,
    pub meeting_id: &'a str,
    pub title: &'a str,
    pub timezone: &'a str,
    pub aliases: &'a [String],
    pub mode: &'a str,
    pub segments_total: usize,
    pub truncated: bool,
    pub segments: &'a [Segment],
    pub now: DateTime<Utc>,
}

pub fn build(a: BuildArgs) -> Payload {
    let max_end = a
        .segments
        .iter()
        .filter_map(|s| s.end)
        .fold(0.0_f64, f64::max);
    let duration = max_end.max(0.0).round() as u64;
    let started = a.now - Duration::seconds(duration as i64);
    Payload {
        schema_version: 1,
        event: a.event.to_string(),
        event_id: a.event_id,
        dry_run: a.dry_run,
        sent_by: format!("meetily-fork/{}", env!("CARGO_PKG_VERSION")),
        meeting: MeetingInfo {
            id: a.meeting_id.to_string(),
            title: a.title.to_string(),
            started_at: started.to_rfc3339_opts(SecondsFormat::Secs, true),
            ended_at: a.now.to_rfc3339_opts(SecondsFormat::Secs, true),
            duration_seconds: duration,
            timezone: a.timezone.to_string(),
        },
        owner: OwnerInfo { aliases: a.aliases.to_vec() },
        privacy: PrivacyInfo {
            mode: a.mode.to_string(),
            segments_total: a.segments_total,
            segments_included: a.segments.len(),
            truncated: a.truncated,
        },
        segments: a
            .segments
            .iter()
            .map(|s| PayloadSegment {
                idx: s.idx,
                speaker: s.speaker.clone(),
                start: s.start,
                end: s.end,
                text: s.text.clone(),
            })
            .collect(),
    }
}

pub const MAX_PAYLOAD_BYTES: usize = 48_000;
pub const MAX_TITLE_CHARS: usize = 200;

/// Like `build`, but caps the title and drops lowest-priority segments (non-cue first, from the
/// end) until the SERIALIZED payload is at most `MAX_PAYLOAD_BYTES`.
pub fn build_budgeted(a: BuildArgs) -> Payload {
    let title: String = a.title.chars().take(MAX_TITLE_CHARS).collect();
    let mut segs: Vec<Segment> = a.segments.to_vec();
    let mut truncated = a.truncated;
    loop {
        let mut cur = a.clone();
        cur.title = &title;
        cur.segments = &segs;
        cur.truncated = truncated;
        let p = build(cur);
        let size = serde_json::to_vec(&p).map(|v| v.len()).unwrap_or(0);
        if size <= MAX_PAYLOAD_BYTES || segs.is_empty() {
            return p;
        }
        let victim = (0..segs.len())
            .rev()
            .find(|&i| !(privacy::has_commitment_cue(&segs[i].text) || privacy::mentions_alias(&segs[i].text, a.aliases)))
            .unwrap_or(segs.len() - 1);
        segs.remove(victim);
        truncated = true;
    }
}

/// Built-in EN/ES sample used by the "send test" command and the fixture test.
pub fn sample_segments() -> Vec<Segment> {
    let lines = [
        ("Vanessa: Derrick, can you prepare the senator's energy tariffs video by Wednesday?", 0.0, 6.0),
        ("Derrick: Yes. I'll also send Daniel the script tomorrow.", 6.0, 11.0),
        ("Vanessa: I'll handle publication.", 11.0, 14.0),
    ];
    lines
        .iter()
        .enumerate()
        .map(|(i, (t, s, e))| Segment {
            idx: i,
            speaker: None,
            start: Some(*s),
            end: Some(*e),
            text: t.to_string(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::integrations::privacy;

    #[test]
    fn event_id_is_deterministic_32_hex() {
        let a = event_id_for("meeting-1");
        assert_eq!(a, event_id_for("meeting-1"));
        assert_ne!(a, event_id_for("meeting-2"));
        assert_eq!(a.len(), 32);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
    }

    pub fn sample_payload() -> Payload {
        let aliases: Vec<String> = vec!["Derrick".into(), "Serna".into(), "Derrick Serna".into()];
        let all = sample_segments();
        let f = privacy::apply("excerpts", &all, &aliases);
        build(BuildArgs {
            event: "meeting.completed",
            event_id: event_id_for("meeting-sample"),
            dry_run: false,
            meeting_id: "meeting-sample",
            title: "Energy tariffs video sync",
            timezone: "America/Bogota",
            aliases: &aliases,
            mode: "excerpts",
            segments_total: all.len(),
            truncated: f.truncated,
            segments: &f.segments,
            now: DateTime::parse_from_rfc3339("2026-12-07T15:00:00Z").unwrap().with_timezone(&Utc),
        })
    }

    fn spanish_transcript() -> Vec<Segment> {
        (0..300)
            .map(|i| Segment {
                idx: i,
                speaker: None,
                start: Some(i as f64),
                end: Some(i as f64 + 1.0),
                text: format!("Te envío el guion mañana, ¿está bien? áéíóú ñÑ {} ", "ción ".repeat(60)),
            })
            .collect()
    }

    #[test]
    fn budget_holds_for_large_multibyte_transcripts_in_both_modes() {
        let aliases: Vec<String> = vec!["Derrick".into()];
        let all = spanish_transcript();
        let title = "ñ".repeat(300);
        for mode in ["full", "excerpts"] {
            let f = privacy::apply(mode, &all, &aliases);
            let p = build_budgeted(BuildArgs {
                event: "meeting.completed",
                event_id: event_id_for("big"),
                dry_run: false,
                meeting_id: "big",
                title: &title,
                timezone: "America/Bogota",
                aliases: &aliases,
                mode,
                segments_total: all.len(),
                truncated: f.truncated,
                segments: &f.segments,
                now: Utc::now(),
            });
            let len = serde_json::to_vec(&p).unwrap().len();
            assert!(len <= MAX_PAYLOAD_BYTES, "{} mode: {} bytes", mode, len);
            assert!(p.privacy.truncated, "{} mode should be flagged truncated", mode);
            assert!(!p.segments.is_empty());
            assert_eq!(p.meeting.title.chars().count(), MAX_TITLE_CHARS);
        }
    }

    #[test]
    fn budget_noop_for_small_payload() {
        let p = sample_payload();
        assert!(!p.privacy.truncated);
        assert_eq!(p.segments.len(), 3);
    }

    #[test]
    fn fixture_matches_serde_output() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/meeting_completed_sample.json");
        let mut json = serde_json::to_string_pretty(&sample_payload()).unwrap();
        json.push('\n');
        if std::env::var("UPDATE_FIXTURE").is_ok() {
            std::fs::write(path, &json).unwrap();
        }
        let on_disk = std::fs::read_to_string(path).expect("fixture missing; run with UPDATE_FIXTURE=1");
        assert_eq!(on_disk, json);
        let v: serde_json::Value = serde_json::from_str(&on_disk).unwrap();
        assert_eq!(v["schema_version"], 1);
        assert_eq!(v["meeting"]["started_at"], "2026-12-07T14:59:46Z");
    }
}
