//! Pure privacy filtering: decides which transcript segments may leave the device.

pub const MAX_SEGMENT_BYTES: usize = 60_000;

#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub idx: usize,
    pub speaker: Option<String>,
    pub start: Option<f64>,
    pub end: Option<f64>,
    pub text: String,
}

const CUES: &[&str] = &[
    "i'll", "i will", "i can", "i'm going to", "im going to", "will do", "on it", "can you",
    "could you", "please", "deadline", "send", "deliver", "follow up", "follow-up", "voy a",
    "te envío", "te envio", "me encargo", "lo hago", "yo hago", "dale", "listo", "cuenta con",
    "puedes", "podrías", "podrias", "mañana", "antes del", "la próxima semana",
    "la proxima semana", "enviar", "mandar", "preparar", "entregar",
];
const BY_WORDS: &[&str] = &[
    "monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday", "mon", "tue",
    "wed", "thu", "fri", "sat", "sun", "tomorrow", "end of", "next",
];
const PARA_EL: &[&str] = &[
    "lunes", "martes", "miércoles", "miercoles", "jueves", "viernes", "sábado", "sabado",
    "domingo",
];

fn norm(s: &str) -> String {
    s.replace(['\u{2019}', '\u{2018}'], "'").to_lowercase()
}

pub fn has_commitment_cue(text: &str) -> bool {
    let t = norm(text);
    if CUES.iter().any(|c| t.contains(c)) {
        return true;
    }
    if BY_WORDS.iter().any(|w| t.contains(&format!("by {}", w))) {
        return true;
    }
    PARA_EL.iter().any(|d| t.contains(&format!("para el {}", d)))
}

pub fn mentions_alias(text: &str, aliases: &[String]) -> bool {
    let t = norm(text);
    aliases
        .iter()
        .map(|a| norm(a.trim()))
        .filter(|a| !a.is_empty())
        .any(|a| t.contains(&a))
}

pub fn is_excluded(title: &str, keywords: &[String]) -> bool {
    let t = norm(title);
    keywords
        .iter()
        .map(|k| norm(k.trim()))
        .filter(|k| !k.is_empty())
        .any(|k| t.contains(&k))
}

/// Positions (into `segs`) of cue/alias matches plus one neighbour on each side, in order.
pub fn select_excerpt_positions(segs: &[Segment], aliases: &[String]) -> Vec<usize> {
    let mut keep = vec![false; segs.len()];
    for (i, s) in segs.iter().enumerate() {
        if has_commitment_cue(&s.text) || mentions_alias(&s.text, aliases) {
            keep[i] = true;
            if i > 0 {
                keep[i - 1] = true;
            }
            if i + 1 < segs.len() {
                keep[i + 1] = true;
            }
        }
    }
    keep.iter().enumerate().filter(|(_, k)| **k).map(|(i, _)| i).collect()
}

pub struct Filtered {
    pub segments: Vec<Segment>,
    pub truncated: bool,
}

pub fn apply(mode: &str, segs: &[Segment], aliases: &[String]) -> Filtered {
    if mode == "full" {
        let total: usize = segs.iter().map(|s| s.text.len()).sum();
        if total <= MAX_SEGMENT_BYTES {
            return Filtered { segments: segs.to_vec(), truncated: false };
        }
        let mut chosen = vec![false; segs.len()];
        let mut used = 0usize;
        let priority = select_excerpt_positions(segs, aliases);
        let rest = (0..segs.len()).filter(|i| !priority.contains(i));
        for i in priority.iter().copied().chain(rest) {
            let l = segs[i].text.len();
            if used + l <= MAX_SEGMENT_BYTES {
                chosen[i] = true;
                used += l;
            }
        }
        let segments = segs.iter().zip(chosen).filter(|(_, c)| *c).map(|(s, _)| s.clone()).collect();
        return Filtered { segments, truncated: true };
    }
    let segments = select_excerpt_positions(segs, aliases)
        .into_iter()
        .map(|i| segs[i].clone())
        .collect();
    Filtered { segments, truncated: false }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn seg(idx: usize, text: &str) -> Segment {
        Segment { idx, speaker: None, start: Some(idx as f64), end: Some(idx as f64 + 1.0), text: text.into() }
    }
    fn aliases() -> Vec<String> {
        vec!["Derrick".into(), "Serna".into()]
    }

    #[test]
    fn vanessa_sample_keeps_all_three() {
        let r = apply("excerpts", &crate::integrations::payload::sample_segments(), &aliases());
        assert_eq!(r.segments.len(), 3);
    }

    #[test]
    fn small_talk_selects_nothing() {
        let s = vec![seg(0, "How was the weekend?"), seg(1, "Great, the weather was nice."), seg(2, "Yeah, loved the beach.")];
        assert!(apply("excerpts", &s, &aliases()).segments.is_empty());
    }

    #[test]
    fn spanish_cue_kept_with_neighbours_and_idx() {
        let s = vec![
            seg(0, "Hola, qué tal"), seg(1, "Todo bien"), seg(2, "Te envío el guion mañana"),
            seg(3, "Perfecto"), seg(4, "Hablamos del clima"), seg(5, "Sí claro"),
        ];
        let r = apply("excerpts", &s, &aliases());
        let idxs: Vec<usize> = r.segments.iter().map(|s| s.idx).collect();
        assert_eq!(idxs, vec![1, 2, 3]);
    }

    #[test]
    fn alias_match_kept() {
        let s = vec![seg(0, "ok"), seg(1, "ok"), seg(2, "ok"), seg(3, "thanks derrick"), seg(4, "ok"), seg(5, "ok")];
        let idxs: Vec<usize> = apply("excerpts", &s, &aliases()).segments.iter().map(|s| s.idx).collect();
        assert_eq!(idxs, vec![2, 3, 4]);
    }

    #[test]
    fn by_and_para_el_cues() {
        assert!(has_commitment_cue("Need it by Friday"));
        assert!(has_commitment_cue("Es para el lunes"));
        assert!(has_commitment_cue("I\u{2019}ll check"));
        assert!(!has_commitment_cue("nice weather today"));
    }

    #[test]
    fn keyword_exclusion() {
        let kw = vec!["confidential".to_string(), "[private]".to_string()];
        assert!(is_excluded("Board CONFIDENTIAL sync", &kw));
        assert!(is_excluded("1:1 [Private]", &kw));
        assert!(!is_excluded("Weekly sync", &kw));
    }

    #[test]
    fn full_mode_truncates_and_prioritises_excerpts() {
        let big = "x".repeat(30_000);
        let s = vec![seg(0, &big), seg(1, &big), seg(2, "I'll send the file"), seg(3, &big)];
        let r = apply("full", &s, &aliases());
        assert!(r.truncated);
        let total: usize = r.segments.iter().map(|s| s.text.len()).sum();
        assert!(total <= MAX_SEGMENT_BYTES);
        assert!(r.segments.iter().any(|s| s.idx == 2));
        let idxs: Vec<usize> = r.segments.iter().map(|s| s.idx).collect();
        assert!(idxs.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn full_mode_small_not_truncated() {
        let s = vec![seg(0, "hello"), seg(1, "world")];
        let r = apply("full", &s, &aliases());
        assert!(!r.truncated);
        assert_eq!(r.segments.len(), 2);
    }
}
