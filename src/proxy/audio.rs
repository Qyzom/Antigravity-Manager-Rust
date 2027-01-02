use axum::{
    extract::{Multipart, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use base64::{engine::general_purpose, Engine as _};
use serde_json::{json, Value};
use std::path::Path;
use std::time::Instant;

use crate::proxy::antigravity::normalize_antigravity_upstream_model;
use crate::proxy::server::{upstream::execute_generate_content, AppState};

/// Audio MIME type detection from file extension
pub fn detect_audio_mime(filename: &str) -> &'static str {
    let clean = filename.split(['?', '#']).next().unwrap_or(filename);
    let ext = Path::new(clean)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();

    match ext.as_str() {
        "mp3" | "mpga" => "audio/mp3",
        "wav" => "audio/wav",
        "m4a" | "aac" => "audio/aac",
        "ogg" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        "webm" => "audio/webm",
        "pcm" | "l16" => "audio/pcm",
        _ => "audio/mp3",
    }
}

/// Normalizes audio format name into a valid MIME type
pub fn normalize_audio_mime(fmt: &str) -> &'static str {
    let lower = fmt.trim().to_lowercase();
    let main = lower.split(';').next().unwrap_or(&lower).trim();
    let bare = main.strip_prefix("audio/").unwrap_or(main);
    match bare {
        "mp3" | "mpga" | "mpeg" => "audio/mp3",
        "wav" | "x-wav" | "wave" => "audio/wav",
        "m4a" | "aac" | "mp4" => "audio/aac",
        "ogg" | "opus" => "audio/ogg",
        "flac" | "x-flac" => "audio/flac",
        "webm" => "audio/webm",
        "l16" | "pcm" => "audio/pcm",
        _ => "audio/mp3",
    }
}

pub(crate) fn pick_dynamic_gemini_model(state: &AppState, modality: &str, requested: Option<&str>) -> String {
    if let Some(req_m) = requested.filter(|s| !s.trim().is_empty()) {
        let lower = req_m.to_lowercase();
        if lower != "gemini-3.5-transcribe"
            && lower != "whisper-1"
            && lower != "whisper"
            && lower != "web-search"
            && lower != "google-search"
        {
            return normalize_antigravity_upstream_model(req_m).to_string();
        }
    }
    let cfg = state.config.read();
    for acc in cfg.accounts.iter().filter(|a| a.is_pool_active()) {
        if let Some(found) = acc.available_models.iter().find(|m| {
            !m.disabled
                && m.remaining_fraction > 0.015
                && match modality {
                    "search" => m.modality == "search",
                    _ => m.provider == "gemini",
                }
        }) {
            return found.id.clone();
        }
    }
    match modality {
        "search" => "gemini-3.5-flash-lite".to_string(),
        _ => "gemini-2.5-flash".to_string(),
    }
}

/// Wraps raw linear PCM (little-endian 16-bit mono) in a standard 44-byte RIFF/WAVE header.
pub(crate) fn wrap_pcm_in_wav(pcm_data: &[u8], sample_rate: u32, channels: u16, bits_per_sample: u16) -> Vec<u8> {
    let byte_rate = sample_rate * (channels as u32) * (bits_per_sample as u32 / 8);
    let block_align = channels * (bits_per_sample / 8);
    let data_size = pcm_data.len() as u32;
    let riff_size = 36u32.saturating_add(data_size);

    let mut wav = Vec::with_capacity(44 + pcm_data.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&riff_size.to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&channels.to_le_bytes());
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(&block_align.to_le_bytes());
    wav.extend_from_slice(&bits_per_sample.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_size.to_le_bytes());
    wav.extend_from_slice(pcm_data);
    wav
}

fn error_response(status: StatusCode, message: String, code: &str) -> Response {
    (
        status,
        Json(json!({
            "error": {
                "message": message,
                "type": if status.is_client_error() { "invalid_request_error" } else { "upstream_error" },
                "code": code
            }
        })),
    )
        .into_response()
}

fn extract_candidate_parts(raw: &Value) -> &[Value] {
    let actual = raw.get("response").unwrap_or(raw);
    actual
        .pointer("/candidates/0/content/parts")
        .and_then(|p| p.as_array())
        .map(|v| v.as_slice())
        .unwrap_or(&[])
}

fn collect_non_thought_text(parts: &[Value]) -> String {
    let mut out = String::new();
    for p in parts {
        let is_thought = p.get("thought").and_then(|v| v.as_bool()).unwrap_or(false);
        if !is_thought {
            if let Some(txt) = p.get("text").and_then(|t| t.as_str()) {
                out.push_str(txt);
            }
        }
    }
    out.trim().to_string()
}

/// Handler for OpenAI-compatible /v1/audio/transcriptions (STT / Whisper)
pub async fn handle_audio_transcriptions(
    State(state): State<AppState>,
    mut multipart: Multipart,
) -> Response {
    let start_time = Instant::now();
    let mut audio_bytes: Option<Vec<u8>> = None;
    let mut filename: Option<String> = None;
    let mut model_name = "gemini-3.5-transcribe".to_string();
    let mut prompt_override: Option<String> = None;
    let mut language: Option<String> = None;
    let mut response_format = "json".to_string();

    loop {
        let field = match multipart.next_field().await {
            Ok(Some(f)) => f,
            Ok(None) => break,
            Err(e) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({
                        "error": {
                            "message": format!("Invalid multipart upload: {}", e),
                            "type": "invalid_request_error"
                        }
                    })),
                )
                    .into_response();
            }
        };
        let name = field.name().unwrap_or("").to_string();
        match name.as_str() {
            "file" => {
                if let Some(fname) = field.file_name() {
                    filename = Some(fname.to_string());
                }
                const MAX_AUDIO_BYTES: usize = 25 * 1024 * 1024;
                match field.bytes().await {
                    Ok(bytes) => {
                        if bytes.len() > MAX_AUDIO_BYTES {
                            return error_response(
                                StatusCode::PAYLOAD_TOO_LARGE,
                                "Audio file exceeds 25 MiB transcription limit.".to_string(),
                                "payload_too_large",
                            );
                        }
                        audio_bytes = Some(bytes.to_vec());
                    }
                    Err(e) => {
                        return error_response(
                            StatusCode::BAD_REQUEST,
                            format!("Failed to read audio upload: {}", e),
                            "invalid_multipart",
                        );
                    }
                }
            }
            "model" => {
                if let Ok(m) = field.text().await {
                    if !m.trim().is_empty() {
                        model_name = m.trim().to_string();
                    }
                }
            }
            "prompt" => {
                if let Ok(p) = field.text().await {
                    if !p.trim().is_empty() {
                        prompt_override = Some(p.trim().to_string());
                    }
                }
            }
            "language" => {
                if let Ok(l) = field.text().await {
                    if !l.trim().is_empty() {
                        language = Some(l.trim().to_string());
                    }
                }
            }
            "response_format" => {
                if let Ok(rf) = field.text().await {
                    if !rf.trim().is_empty() {
                        response_format = rf.trim().to_lowercase();
                    }
                }
            }
            _ => {}
        }
    }

    let raw_data = match audio_bytes {
        Some(b) if !b.is_empty() => b,
        _ => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "Missing or empty audio file in multipart form field 'file'".to_string(),
                "missing_file",
            );
        }
    };

    if !state.config.read().is_model_enabled(&model_name) {
        return error_response(
            StatusCode::FORBIDDEN,
            format!(
                "AMR: Model '{}' is disabled by administrator in settings.",
                model_name
            ),
            "model_disabled",
        );
    }

    let fname = filename.unwrap_or_else(|| "audio.mp3".to_string());
    let mime = detect_audio_mime(&fname);
    let base64_audio = general_purpose::STANDARD.encode(&raw_data);

    let mut prompt = prompt_override.unwrap_or_else(|| {
        "Generate an exact verbatim transcript of this audio speech. Return only the spoken transcript without commentary.".to_string()
    });
    if let Some(ref lang) = language {
        prompt = format!("Language: {}. {}", lang, prompt);
    }

    let gemini_model = pick_dynamic_gemini_model(&state, "chat", Some(&model_name));

    let res = execute_generate_content(&state, &gemini_model, |acc| {
        let project_id = acc
            .project_id
            .clone()
            .unwrap_or_else(|| "aicode-consumers".to_string());
        let (request_id, _) = crate::proxy::antigravity::build_official_request_id("agent", None, None, 1);
        json!({
            "project": project_id,
            "requestId": request_id,
            "request": {
                "contents": [{
                    "role": "user",
                    "parts": [
                        {
                            "inlineData": {
                                "mimeType": mime,
                                "data": base64_audio
                            }
                        },
                        { "text": prompt }
                    ]
                }],
                "generationConfig": {
                    "temperature": 0.0
                }
            },
            "model": gemini_model,
            "userAgent": "antigravity",
            "requestType": "agent",
        })
    })
    .await;

    match res {
        Ok((json_resp, account_name)) => {
            let parts = extract_candidate_parts(&json_resp);
            let text = collect_non_thought_text(parts);
            let elapsed_ms = start_time.elapsed().as_millis() as u64;

            state.stats.record_detailed_request(
                "POST",
                "/v1/audio/transcriptions",
                &model_name,
                200,
                text.len() as u64,
                elapsed_ms,
                &account_name,
                "off",
                &format!("file={} ({}, {} bytes)", fname, mime, raw_data.len()),
                "[audio payload]",
                &text,
                None,
            );

            match response_format.as_str() {
                "text" | "srt" | "vtt" => (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
                    text,
                )
                    .into_response(),
                "verbose_json" => (
                    StatusCode::OK,
                    Json(json!({
                        "task": "transcribe",
                        "language": language.unwrap_or_else(|| "auto".to_string()),
                        "model": model_name,
                        "text": text
                    })),
                )
                    .into_response(),
                _ => (StatusCode::OK, Json(json!({ "text": text }))).into_response(),
            }
        }
        Err((status, msg)) => {
            let elapsed_ms = start_time.elapsed().as_millis() as u64;
            state.stats.record_request(
                "POST",
                "/v1/audio/transcriptions",
                &model_name,
                status.as_u16(),
                0,
                elapsed_ms,
            );
            error_response(status, msg, "upstream_error")
        }
    }
}



#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_detect_audio_mime() {
        assert_eq!(detect_audio_mime("file.mp3"), "audio/mp3");
        assert_eq!(detect_audio_mime("recording.wav"), "audio/wav");
        assert_eq!(detect_audio_mime("voice.ogg"), "audio/ogg");
        assert_eq!(detect_audio_mime("track.m4a"), "audio/aac");
        assert_eq!(detect_audio_mime("audio.flac"), "audio/flac");
    }

    #[test]
    fn test_wrap_pcm_in_wav() {
        let fake_pcm = vec![0u8; 100];
        let wav = wrap_pcm_in_wav(&fake_pcm, 24000, 1, 16);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(wav.len(), 44 + 100);
    }
}
