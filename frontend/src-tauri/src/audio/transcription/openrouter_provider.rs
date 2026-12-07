// audio/transcription/openrouter_provider.rs
//
// Cloud transcription via OpenRouter's speech-to-text endpoint
// (POST https://openrouter.ai/api/v1/audio/transcriptions). Fork feature:
// audio leaves the machine, so it is opt-in from Settings → Transcription.
//
// Each VAD speech chunk (16 kHz mono f32) is encoded as 16-bit PCM WAV and
// sent as base64 `input_audio`. Default model: microsoft/mai-transcribe-2.5.

use super::provider::{TranscriptionError, TranscriptionProvider, TranscriptResult};
use async_trait::async_trait;
use base64::Engine as _;
use std::time::Duration;

pub const OPENROUTER_STT_URL: &str = "https://openrouter.ai/api/v1/audio/transcriptions";
pub const DEFAULT_OPENROUTER_STT_MODEL: &str = "microsoft/mai-transcribe-2.5";
const SAMPLE_RATE: u32 = 16_000;
/// Chunks shorter than this (0.3 s) are skipped rather than billed.
const MIN_SAMPLES: usize = 4_800;
const MAX_ATTEMPTS: usize = 3;

pub struct OpenRouterProvider {
    client: reqwest::Client,
    api_key: String,
    model: String,
}

impl OpenRouterProvider {
    pub fn new(api_key: String, model: String) -> Self {
        let model = if model.trim().is_empty() {
            DEFAULT_OPENROUTER_STT_MODEL.to_string()
        } else {
            model.trim().to_string()
        };
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(90))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self { client, api_key, model }
    }
}

/// Encode 16 kHz mono f32 samples as a 16-bit PCM WAV file.
pub fn encode_wav_pcm16(samples: &[f32]) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    out.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes()); // byte rate
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        let v = (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// Only pass a concrete ISO-639-1 hint; "auto"/empty lets the model detect
/// (MAI-Transcribe handles mixed Spanish/English speech).
fn language_hint(language: Option<String>) -> Option<String> {
    language
        .map(|l| l.trim().to_lowercase())
        .filter(|l| l.len() == 2 && l.chars().all(|c| c.is_ascii_alphabetic()))
}

#[async_trait]
impl TranscriptionProvider for OpenRouterProvider {
    async fn transcribe(
        &self,
        audio: Vec<f32>,
        language: Option<String>,
    ) -> std::result::Result<TranscriptResult, TranscriptionError> {
        if audio.len() < MIN_SAMPLES {
            return Err(TranscriptionError::AudioTooShort {
                samples: audio.len(),
                minimum: MIN_SAMPLES,
            });
        }

        let wav = encode_wav_pcm16(&audio);
        let mut body = serde_json::json!({
            "model": self.model,
            "input_audio": {
                "data": base64::engine::general_purpose::STANDARD.encode(&wav),
                "format": "wav"
            }
        });
        if let Some(lang) = language_hint(language) {
            body["language"] = serde_json::Value::String(lang);
        }

        let mut last_err = String::new();
        for attempt in 1..=MAX_ATTEMPTS {
            let resp = self
                .client
                .post(OPENROUTER_STT_URL)
                .bearer_auth(&self.api_key)
                .header("X-Title", "Meetily")
                .json(&body)
                .send()
                .await;

            match resp {
                Ok(r) => {
                    let status = r.status();
                    let text = r.text().await.unwrap_or_default();
                    if status.is_success() {
                        let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| {
                            TranscriptionError::EngineFailed(format!("OpenRouter: bad JSON: {}", e))
                        })?;
                        let out = v
                            .get("text")
                            .and_then(|t| t.as_str())
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        return Ok(TranscriptResult {
                            text: out,
                            confidence: None,
                            is_partial: false,
                        });
                    }
                    let snippet: String = text.chars().take(300).collect();
                    last_err = format!("OpenRouter HTTP {}: {}", status.as_u16(), snippet);
                    let retryable = status.as_u16() == 429 || status.is_server_error();
                    if !retryable {
                        break;
                    }
                }
                // without_url(): never log request URLs/headers.
                Err(e) => last_err = format!("OpenRouter request failed: {}", e.without_url()),
            }
            if attempt < MAX_ATTEMPTS {
                tokio::time::sleep(Duration::from_millis(800 * attempt as u64)).await;
            }
        }
        Err(TranscriptionError::EngineFailed(last_err))
    }

    async fn is_model_loaded(&self) -> bool {
        !self.api_key.trim().is_empty()
    }

    async fn get_current_model(&self) -> Option<String> {
        Some(self.model.clone())
    }

    fn provider_name(&self) -> &'static str {
        "OpenRouter"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_header_is_valid() {
        let wav = encode_wav_pcm16(&vec![0.0f32; 16_000]);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(wav.len(), 44 + 32_000);
        assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()), 32_000);
    }

    #[test]
    fn language_hint_filters_auto() {
        assert_eq!(language_hint(Some("auto".into())), None);
        assert_eq!(language_hint(Some("ES".into())), Some("es".into()));
        assert_eq!(language_hint(None), None);
    }

    #[test]
    fn empty_model_uses_default() {
        let p = OpenRouterProvider::new("k".into(), "  ".into());
        assert_eq!(p.model, DEFAULT_OPENROUTER_STT_MODEL);
    }
}

/// Settings "Test" button: sends 1 s of a quiet tone to verify the key/model.
/// Costs a fraction of a cent. Returns the (likely empty) transcript text.
#[tauri::command]
pub async fn openrouter_transcription_test(
    api_key: String,
    model: String,
) -> std::result::Result<String, String> {
    if api_key.trim().is_empty() {
        return Err("Enter an OpenRouter API key first".to_string());
    }
    let samples: Vec<f32> = (0..SAMPLE_RATE as usize)
        .map(|i| 0.05 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / SAMPLE_RATE as f32).sin())
        .collect();
    let provider = OpenRouterProvider::new(api_key.trim().to_string(), model);
    provider
        .transcribe(samples, None)
        .await
        .map(|r| r.text)
        .map_err(|e| e.to_string())
}
