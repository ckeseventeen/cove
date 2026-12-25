use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{LazyLock, OnceLock},
    time::Duration,
};

use reqwest::multipart::{Form, Part};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{Emitter, Manager, State};
use tokio::sync::watch;

use crate::{
    error::{NimbusError, Result},
    AppState,
};

const AI_KEYRING_SERVICE: &str = "app.cove.desktop.ai";
const AI_PROVIDERS: [&str; 4] = ["siliconflow", "groq", "openai", "custom"];

static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();
static ACTIVE_JOBS: LazyLock<parking_lot::Mutex<HashMap<String, ActiveJob>>> =
    LazyLock::new(Default::default);

pub fn init(data_dir: &Path) {
    let _ = DATA_DIR.set(data_dir.to_path_buf());
}

struct ActiveJob {
    cancel: watch::Sender<bool>,
    progress: SubtitleProgress,
}

struct ActiveJobGuard(String);

impl Drop for ActiveJobGuard {
    fn drop(&mut self) {
        ACTIVE_JOBS.lock().remove(&self.0);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiSubtitleConfig {
    pub provider: String, // "siliconflow" | "groq" | "openai" | "custom"
    pub api_key: String,
    pub base_url: Option<String>,
    pub model: Option<String>,
    pub mode: String,             // "original" | "translate_zh" | "bilingual"
    pub scope: String,            // "full" | "preview"
    pub language: Option<String>, // "auto" | "zh" | "en" | "ja" | "ko" etc.
}

fn default_auto_generate() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AiSubtitleSettingsFile {
    pub provider: String,
    pub mode: String,
    pub scope: String,
    pub language: String,
    pub custom_base_url: String,
    pub custom_model: String,
    #[serde(default = "default_auto_generate")]
    pub auto_generate: bool,
}

impl Default for AiSubtitleSettingsFile {
    fn default() -> Self {
        Self {
            provider: "siliconflow".into(),
            mode: "translate_zh".into(),
            scope: "full".into(),
            language: "auto".into(),
            custom_base_url: String::new(),
            custom_model: String::new(),
            auto_generate: true,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiSubtitleSettingsView {
    pub provider: String,
    pub mode: String,
    pub scope: String,
    pub language: String,
    pub custom_base_url: String,
    pub custom_model: String,
    pub auto_generate: bool,
    pub saved_keys: HashMap<String, bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiSubtitleSettingsSave {
    pub provider: Option<String>,
    pub mode: Option<String>,
    pub scope: Option<String>,
    pub language: Option<String>,
    pub custom_base_url: Option<String>,
    pub custom_model: Option<String>,
    pub auto_generate: Option<bool>,
    pub api_keys: Option<HashMap<String, String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtitleSegment {
    pub start: f64,
    pub end: f64,
    pub text: String,
    pub translation: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtitleProgress {
    pub file_id: String,
    pub stage: String,
    pub percent: u32,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtitleResult {
    pub file_id: String,
    pub srt_path: String,
    pub segment_count: usize,
    pub applied: bool,
}

const UPLOAD_LIMIT: u64 = 25 * 1024 * 1024;
/// A sliver left over at the very end is skipped; services reject clips this short.
#[cfg(test)]
const MIN_CHUNK_SECONDS: f64 = 1.0;
const TRANSLATION_BATCH: usize = 30;
/// Streaming subtitle windows: short 30s first window for fast time-to-first-subtitle,
/// followed by 2-minute rolling windows that hot-reload into mpv as playback continues.
const STREAM_FIRST_WINDOW_SEC: f64 = 30.0;
const STREAM_WINDOW_SEC: f64 = 120.0;
const STREAM_PREVIEW_LIMIT_SEC: f64 = 300.0;
const VAD_CONCURRENCY: usize = 4;

#[derive(Clone)]
struct Service {
    transcription: String,
    model: String,
    chat: String,
    chat_model: &'static str,
    /// A self-hosted service may have no chat model at the derived address.
    custom: bool,
    /// Whether the transcription API returns per-segment timestamps (`verbose_json`).
    supports_timestamps: bool,
}

/// Built-in services always use their own addresses. Only the custom service takes the
/// configured endpoint, so a leftover custom address never receives a built-in service's key.
fn resolve_service(config: &AiSubtitleConfig) -> Result<Service> {
    let model = |fallback: &str| {
        config
            .model
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(fallback)
            .to_owned()
    };
    let builtin = |transcription: &str,
                   model: String,
                   chat: &str,
                   chat_model,
                   supports_timestamps| Service {
        transcription: transcription.to_owned(),
        model,
        chat: chat.to_owned(),
        chat_model,
        custom: false,
        supports_timestamps,
    };
    Ok(match config.provider.as_str() {
        "siliconflow" => builtin(
            "https://api.siliconflow.cn/v1/audio/transcriptions",
            model("FunAudioLLM/SenseVoiceSmall"),
            "https://api.siliconflow.cn/v1/chat/completions",
            "Qwen/Qwen2.5-7B-Instruct",
            false,
        ),
        "groq" => builtin(
            "https://api.groq.com/openai/v1/audio/transcriptions",
            model("whisper-large-v3"),
            "https://api.groq.com/openai/v1/chat/completions",
            "llama-3.1-8b-instant",
            true,
        ),
        "openai" => builtin(
            "https://api.openai.com/v1/audio/transcriptions",
            model("whisper-1"),
            "https://api.openai.com/v1/chat/completions",
            "gpt-4o-mini",
            true,
        ),
        _ => {
            let transcription = config
                .base_url
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .unwrap_or("http://127.0.0.1:8000/v1/audio/transcriptions");
            let mut address = url::Url::parse(transcription)?;
            let chat = if let Some(base) = address.path().strip_suffix("/audio/transcriptions") {
                let path = format!("{base}/chat/completions");
                address.set_path(&path);
                address.set_query(None);
                address.set_fragment(None);
                address.to_string()
            } else if config.mode != "original" {
                return Err(NimbusError::Validation(
                    "自定义翻译需要兼容的 /audio/transcriptions 接口地址".into(),
                ));
            } else {
                String::new()
            };
            Service {
                transcription: transcription.to_owned(),
                model: model("whisper-large-v3"),
                chat,
                chat_model: "default",
                custom: true,
                supports_timestamps: true,
            }
        }
    })
}

fn legacy_root_dir() -> PathBuf {
    // Windows names the home folder USERPROFILE.
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .unwrap_or_else(|| ".".into());
    PathBuf::from(home).join(".cove")
}

fn legacy_subtitles_dir() -> PathBuf {
    legacy_root_dir().join("subtitles")
}

pub fn get_subtitles_dir() -> PathBuf {
    let dir = DATA_DIR
        .get()
        .map(|d| d.join("Subtitles"))
        .unwrap_or_else(legacy_subtitles_dir);
    let _ = fs::create_dir_all(&dir);
    dir
}

fn find_cached_srt(file_id: &str) -> Option<PathBuf> {
    let primary = get_subtitles_dir().join(format!("{file_id}.srt"));
    if primary.is_file() {
        return Some(primary);
    }
    let legacy = legacy_subtitles_dir().join(format!("{file_id}.srt"));
    if legacy.is_file() {
        return Some(legacy);
    }
    None
}

pub(crate) fn remove_for_files(file_ids: &[String]) {
    let primary_dir = DATA_DIR
        .get()
        .map(|d| d.join("Subtitles"))
        .unwrap_or_else(legacy_subtitles_dir);
    let legacy_dir = legacy_subtitles_dir();
    for file_id in file_ids {
        if validate_file_id(file_id).is_err() {
            continue;
        }
        let _ = fs::remove_file(primary_dir.join(format!("{file_id}.srt")));
        if legacy_dir != primary_dir {
            let _ = fs::remove_file(legacy_dir.join(format!("{file_id}.srt")));
        }
    }
}

fn settings_file_path() -> PathBuf {
    DATA_DIR
        .get()
        .cloned()
        .unwrap_or_else(legacy_root_dir)
        .join("ai_subtitles.json")
}

fn normalize_settings(settings: &mut AiSubtitleSettingsFile) {
    if !AI_PROVIDERS.contains(&settings.provider.as_str()) {
        settings.provider = "siliconflow".into();
    }
    if !matches!(settings.mode.as_str(), "original" | "translate_zh" | "bilingual") {
        settings.mode = "translate_zh".into();
    }
    if !matches!(settings.scope.as_str(), "full" | "preview") {
        settings.scope = "full".into();
    }
    let lang = settings.language.trim().to_owned();
    settings.language = if lang.is_empty() { "auto".into() } else { lang };
    settings.custom_base_url = settings.custom_base_url.trim().to_owned();
    settings.custom_model = settings.custom_model.trim().to_owned();
}

fn load_settings_from(path: &Path) -> AiSubtitleSettingsFile {
    let mut settings = fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<AiSubtitleSettingsFile>(&bytes).ok())
        .unwrap_or_default();
    normalize_settings(&mut settings);
    settings
}

fn save_settings_to(path: &Path, settings: &AiSubtitleSettingsFile) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut clean = settings.clone();
    normalize_settings(&mut clean);
    let staging = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4().simple()));
    fs::write(&staging, serde_json::to_vec_pretty(&clean)?)?;
    fs::rename(&staging, path)?;
    Ok(())
}

fn key_entry_name(provider: &str) -> String {
    format!("key:{provider}")
}

fn has_any_provider_key() -> bool {
    AI_PROVIDERS.iter().any(|provider| {
        crate::credentials::secret_get(AI_KEYRING_SERVICE, &key_entry_name(provider))
            .ok()
            .is_some_and(|val| !val.trim().is_empty())
    })
}

fn load_provider_key(provider: &str, default_provider: &str) -> Option<String> {
    if let Ok(value) = crate::credentials::secret_get(AI_KEYRING_SERVICE, &key_entry_name(provider)) {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_owned());
        }
    }
    if provider != "custom" && provider == default_provider && !has_any_provider_key() {
        if let Ok(legacy) = crate::credentials::secret_get(AI_KEYRING_SERVICE, "last-used") {
            let trimmed = legacy.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

fn save_provider_key(provider: &str, value: &str, default_provider: &str) -> Result<()> {
    if !AI_PROVIDERS.contains(&provider) {
        return Err(NimbusError::Validation(format!("未知的 AI 服务：{provider}")));
    }
    let trimmed = value.trim();
    if trimmed.is_empty() {
        crate::credentials::secret_delete(AI_KEYRING_SERVICE, &key_entry_name(provider));
        if provider == default_provider && !has_any_provider_key() {
            crate::credentials::secret_delete(AI_KEYRING_SERVICE, "last-used");
        }
    } else {
        crate::credentials::secret_set(AI_KEYRING_SERVICE, &key_entry_name(provider), trimmed)?;
    }
    Ok(())
}

fn saved_keys_map(default_provider: &str) -> HashMap<String, bool> {
    let any_per_provider = has_any_provider_key();
    let has_legacy = !any_per_provider
        && crate::credentials::secret_get(AI_KEYRING_SERVICE, "last-used")
            .ok()
            .is_some_and(|v| !v.trim().is_empty());
    AI_PROVIDERS
        .iter()
        .map(|provider| {
            let direct = crate::credentials::secret_get(AI_KEYRING_SERVICE, &key_entry_name(provider))
                .ok()
                .is_some_and(|v| !v.trim().is_empty());
            let present = direct || (has_legacy && *provider == default_provider && *provider != "custom");
            ((*provider).to_owned(), present)
        })
        .collect()
}

fn build_settings_view(settings: AiSubtitleSettingsFile) -> AiSubtitleSettingsView {
    let saved_keys = saved_keys_map(&settings.provider);
    AiSubtitleSettingsView {
        provider: settings.provider,
        mode: settings.mode,
        scope: settings.scope,
        language: settings.language,
        custom_base_url: settings.custom_base_url,
        custom_model: settings.custom_model,
        auto_generate: settings.auto_generate,
        saved_keys,
    }
}

#[tauri::command]
pub async fn ai_subtitle_settings_get() -> Result<AiSubtitleSettingsView> {
    tokio::task::spawn_blocking(|| build_settings_view(load_settings_from(&settings_file_path())))
        .await
        .map_err(|error| NimbusError::Internal(error.to_string()))
}

#[tauri::command]
pub async fn ai_subtitle_settings_save(patch: AiSubtitleSettingsSave) -> Result<AiSubtitleSettingsView> {
    tokio::task::spawn_blocking(move || -> Result<AiSubtitleSettingsView> {
        let path = settings_file_path();
        let mut settings = load_settings_from(&path);
        let prev_default = settings.provider.clone();
        if let Some(provider) = patch.provider {
            if !AI_PROVIDERS.contains(&provider.as_str()) {
                return Err(NimbusError::Validation(format!("未知的 AI 服务：{provider}")));
            }
            settings.provider = provider;
        }
        if let Some(mode) = patch.mode {
            settings.mode = mode;
        }
        if let Some(scope) = patch.scope {
            settings.scope = scope;
        }
        if let Some(language) = patch.language {
            settings.language = language;
        }
        if let Some(custom_base_url) = patch.custom_base_url {
            settings.custom_base_url = custom_base_url;
        }
        if let Some(custom_model) = patch.custom_model {
            settings.custom_model = custom_model;
        }
        if let Some(auto_generate) = patch.auto_generate {
            settings.auto_generate = auto_generate;
        }
        normalize_settings(&mut settings);
        if let Some(api_keys) = patch.api_keys {
            for (provider, value) in api_keys {
                save_provider_key(&provider, &value, &prev_default)?;
            }
        }
        save_settings_to(&path, &settings)?;
        Ok(build_settings_view(settings))
    })
    .await
    .map_err(|error| NimbusError::Internal(error.to_string()))?
}

/// Chunks listed by ffmpeg's `-segment_list_type csv` (`name,start,end` per line), each with
/// its start in the whole audio.
#[cfg(test)]
fn audio_chunks(list: &str, dir: &Path) -> Vec<(PathBuf, f64)> {
    list.lines()
        .filter_map(|line| {
            let mut fields = line.trim().rsplitn(3, ',');
            let end = fields.next()?.parse::<f64>().ok()?;
            let start = fields.next()?.parse::<f64>().ok()?;
            let name = Path::new(fields.next()?.trim_matches('"')).file_name()?;
            Some((dir.join(name), start, end))
        })
        .enumerate()
        .filter(|(index, (_, start, end))| *index == 0 || end - start >= MIN_CHUNK_SECONDS)
        .map(|(_, (path, start, _))| (path, start))
        .collect()
}

/// The timed segments of one chunk, moved to the chunk's place in the whole audio.
fn chunk_segments(response: &Value, offset: f64) -> Result<Vec<SubtitleSegment>> {
    let Some(items) = response.get("segments").and_then(Value::as_array) else {
        // Silence may come back without segments; spoken text without them has no timing.
        if response
            .get("text")
            .and_then(Value::as_str)
            .is_some_and(|text| !text.trim().is_empty())
        {
            return Err(NimbusError::Validation(
                "转写服务未返回时间戳，无法生成同步字幕，请选择支持分段时间轴的模型".into(),
            ));
        }
        return Ok(Vec::new());
    };
    Ok(items
        .iter()
        .filter_map(|item| {
            let text = item.get("text").and_then(Value::as_str)?.trim();
            if text.is_empty() {
                return None;
            }
            let start = item.get("start").and_then(Value::as_f64).unwrap_or(0.0);
            let end = item
                .get("end")
                .and_then(Value::as_f64)
                .unwrap_or(start + 2.0);
            Some(SubtitleSegment {
                start: offset + start,
                end: offset + end,
                text: text.to_owned(),
                translation: None,
            })
        })
        .collect())
}

const VAD_SAMPLE_RATE: u32 = 16_000;
const VAD_BYTES_PER_SEC: usize = (VAD_SAMPLE_RATE as usize) * 2; // 16-bit mono PCM
const VAD_MIN_SPEECH_SEC: f64 = 0.25;
const VAD_MERGE_GAP_SEC: f64 = 0.80;
const VAD_MERGE_MAX_SEC: f64 = 15.0;
const VAD_SPLIT_TRIGGER_SEC: f64 = 20.0;
const VAD_SPLIT_TARGET_SEC: f64 = 15.0;
const VAD_PAD_SEC: f64 = 0.10;

/// Parse ffmpeg `silencedetect` log lines into `(start, end)` silence intervals.
fn parse_silence_intervals(stderr: &str, total_duration: f64) -> Vec<(f64, f64)> {
    let mut intervals = Vec::new();
    let mut open_start: Option<f64> = None;
    for line in stderr.lines() {
        if let Some((_, rest)) = line.split_once("silence_start:") {
            if let Some(val) = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<f64>().ok())
            {
                open_start = Some(val.clamp(0.0, total_duration));
            }
        } else if let Some((_, rest)) = line.split_once("silence_end:") {
            if let Some(end) = rest
                .trim()
                .split(|c: char| c.is_whitespace() || c == '|')
                .next()
                .and_then(|s| s.parse::<f64>().ok())
            {
                let start = open_start.take().unwrap_or(0.0);
                let end = end.clamp(start, total_duration);
                if end > start {
                    intervals.push((start, end));
                }
            }
        }
    }
    if let Some(start) = open_start {
        if total_duration > start {
            intervals.push((start, total_duration));
        }
    }
    intervals
}

/// Convert silence intervals into padded, merged, and bounded speech intervals for ASR.
fn speech_intervals_from_silences(silences: &[(f64, f64)], total_duration: f64) -> Vec<(f64, f64)> {
    if !total_duration.is_finite() || total_duration < VAD_MIN_SPEECH_SEC {
        return Vec::new();
    }
    let mut raw = Vec::new();
    let mut cursor = 0.0_f64;
    for &(s_start, s_end) in silences {
        if s_start > cursor + VAD_MIN_SPEECH_SEC {
            raw.push((cursor, s_start));
        }
        cursor = cursor.max(s_end);
    }
    if total_duration > cursor + VAD_MIN_SPEECH_SEC {
        raw.push((cursor, total_duration));
    }

    // Merge brief pauses between utterances into natural phrases.
    let mut merged: Vec<(f64, f64)> = Vec::new();
    for (start, end) in raw {
        if let Some(last) = merged.last_mut() {
            if start - last.1 <= VAD_MERGE_GAP_SEC && end - last.0 <= VAD_MERGE_MAX_SEC {
                last.1 = end;
                continue;
            }
        }
        merged.push((start, end));
    }

    // Add gentle padding without overlapping neighbors.
    let len = merged.len();
    for i in 0..len {
        let lower = if i == 0 {
            0.0
        } else {
            (merged[i - 1].1 + merged[i].0) * 0.5
        };
        let upper = if i + 1 == len {
            total_duration
        } else {
            (merged[i].1 + merged[i + 1].0) * 0.5
        };
        merged[i].0 = (merged[i].0 - VAD_PAD_SEC).max(lower).max(0.0);
        merged[i].1 = (merged[i].1 + VAD_PAD_SEC)
            .min(upper)
            .min(total_duration);
    }

    // Split overly long continuous runs so subtitles stay concise and within API limits.
    let mut result = Vec::new();
    for (start, end) in merged {
        let dur = end - start;
        if dur > VAD_SPLIT_TRIGGER_SEC {
            let parts = (dur / VAD_SPLIT_TARGET_SEC).ceil() as usize;
            let step = dur / parts as f64;
            for idx in 0..parts {
                let s = start + step * idx as f64;
                let e = if idx + 1 == parts {
                    end
                } else {
                    start + step * (idx + 1) as f64
                };
                if e - s >= VAD_MIN_SPEECH_SEC {
                    result.push((s, e));
                }
            }
        } else if dur >= VAD_MIN_SPEECH_SEC {
            result.push((start, end));
        }
    }
    result
}

/// Wrap raw 16-bit mono little-endian PCM samples in a 44-byte RIFF/WAVE header.
fn pcm_bytes_to_wav(pcm: &[u8], sample_rate: u32) -> Vec<u8> {
    let data_len = pcm.len() as u32;
    let byte_rate = sample_rate * 2;
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36u32.saturating_add(data_len)).to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes()); // PCM fmt chunk size
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM format
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes()); // block align
    wav.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.extend_from_slice(pcm);
    wav
}

/// Strip SenseVoice special markers like `<|zh|>`, `<|NEUTRAL|>`, `<|Speech|>` and tidy spacing.
fn clean_asr_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(open) = rest.find("<|") {
        out.push_str(&rest[..open]);
        let after_open = &rest[open + 2..];
        if let Some(close) = after_open.find("|>") {
            rest = &after_open[close + 2..];
        } else {
            out.push_str(&rest[open..]);
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Distribute a multi-sentence utterance proportionally across `[start, end]` when long.
fn split_segment_sentences(start: f64, end: f64, text: &str) -> Vec<SubtitleSegment> {
    let cleaned = clean_asr_text(text);
    if cleaned.is_empty() {
        return Vec::new();
    }
    let duration = (end - start).max(0.2);
    if duration <= 6.0 {
        return vec![SubtitleSegment {
            start,
            end: start + duration,
            text: cleaned,
            translation: None,
        }];
    }
    let mut sentences = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = cleaned.chars().collect();
    for (idx, &ch) in chars.iter().enumerate() {
        current.push(ch);
        let is_cjk_end = matches!(ch, '。' | '！' | '？');
        let is_ascii_end = matches!(ch, '!' | '?')
            || (ch == '.'
                && chars.get(idx + 1).is_some_and(|next| next.is_whitespace())
                && !chars
                    .get(idx.wrapping_sub(1))
                    .is_some_and(|prev| prev.is_ascii_digit()));
        if (is_cjk_end || is_ascii_end) && current.trim().chars().count() >= 4 {
            sentences.push(current.trim().to_owned());
            current.clear();
        }
    }
    if !current.trim().is_empty() {
        if let Some(last) = sentences.last_mut() {
            if current.trim().chars().count() < 3 {
                last.push(' ');
                last.push_str(current.trim());
            } else {
                sentences.push(current.trim().to_owned());
            }
        } else {
            sentences.push(current.trim().to_owned());
        }
    }
    if sentences.len() <= 1 {
        return vec![SubtitleSegment {
            start,
            end: start + duration,
            text: cleaned,
            translation: None,
        }];
    }
    let total_weight: usize = sentences
        .iter()
        .map(|s| s.chars().count().max(1))
        .sum::<usize>()
        .max(1);
    let mut cursor = start;
    let mut out = Vec::with_capacity(sentences.len());
    let last_idx = sentences.len() - 1;
    for (idx, sentence) in sentences.into_iter().enumerate() {
        let weight = sentence.chars().count().max(1);
        let seg_end = if idx == last_idx {
            end
        } else {
            (cursor + duration * (weight as f64 / total_weight as f64)).min(end)
        };
        out.push(SubtitleSegment {
            start: cursor,
            end: seg_end.max(cursor + 0.2),
            text: sentence,
            translation: None,
        });
        cursor = seg_end;
    }
    out
}

async fn transcribe(
    client: &reqwest::Client,
    service: &Service,
    config: &AiSubtitleConfig,
    audio: Vec<u8>,
    file_name: &str,
    mime: &str,
) -> Result<Value> {
    let mut attempt = 0u32;
    loop {
        let file_part = Part::bytes(audio.clone())
            .file_name(file_name.to_owned())
            .mime_str(mime)
            .map_err(|e| NimbusError::Internal(e.to_string()))?;

        let mut form = Form::new()
            .part("file", file_part)
            .text("model", service.model.clone());
        if service.supports_timestamps {
            form = form.text("response_format", "verbose_json");
        }

        if let Some(lang) = config
            .language
            .as_deref()
            .filter(|l| *l != "auto" && !l.is_empty())
        {
            form = form.text("language", lang.to_string());
        }

        let mut request = client.post(&service.transcription).multipart(form);
        if !config.api_key.trim().is_empty() {
            request = request.bearer_auth(config.api_key.trim());
        }

        let response = request
            .send()
            .await
            .map_err(|e| NimbusError::Internal(format!("调用 AI 转写服务失败：{}", e.without_url())))?;

        let status = response.status();
        if (status == reqwest::StatusCode::TOO_MANY_REQUESTS
            || status == reqwest::StatusCode::SERVICE_UNAVAILABLE)
            && attempt < 2
        {
            attempt += 1;
            tokio::time::sleep(Duration::from_millis(1500 * u64::from(attempt))).await;
            continue;
        }

        if !status.is_success() {
            let err_text = response.text().await.unwrap_or_default();
            return Err(NimbusError::Internal(format!(
                "AI 转写接口返回错误（HTTP {status}）：{err_text}"
            )));
        }

        return response
            .json()
            .await
            .map_err(|e| NimbusError::Internal(format!("解析 AI 转写结果失败：{}", e.without_url())));
    }
}

/// One batch of lines translated in order, or why it could not be. A keyless custom
/// service is called without authorization, as for transcription.
async fn translate_batch(
    client: &reqwest::Client,
    service: &Service,
    api_key: &str,
    lines: &[String],
) -> std::result::Result<Vec<String>, String> {
    let prompt = format!(
        "请将以下影视台词逐行翻译成自然流畅的简体中文。请务必保持行数完全一致（共 {} 行），每行对应翻译结果，不要输出任何多余解释：\n\n{}",
        lines.len(),
        lines.join("\n")
    );
    let body = serde_json::json!({
        "model": service.chat_model,
        "messages": [
            { "role": "system", "content": "你是一位专业的电影影视字幕翻译员。请逐行翻译用户的台词，保持行数严格一对一，直接输出译文。" },
            { "role": "user", "content": prompt }
        ],
        "temperature": 0.3
    });
    let mut request = client.post(&service.chat).json(&body);
    if !api_key.is_empty() {
        request = request.bearer_auth(api_key);
    }
    let response = request.send().await.map_err(|e| e.without_url().to_string())?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("HTTP {status}"));
    }
    let json: Value = response.json().await.map_err(|e| e.without_url().to_string())?;
    let translated: Vec<String> = json
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect();
    if translated.len() != lines.len() {
        return Err("译文行数与原文不一致".into());
    }
    Ok(translated)
}

/// Run a command-line tool without flashing a console window on Windows.
fn quiet(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

fn quiet_tokio(command: &mut tokio::process::Command) -> &mut tokio::process::Command {
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

fn find_ffmpeg() -> Option<PathBuf> {
    // On Windows, an ffmpeg.exe placed beside Cove.exe comes first.
    let beside = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.join("ffmpeg.exe")));
    let candidates = if cfg!(windows) {
        vec![beside]
    } else {
        ["/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg", "/usr/bin/ffmpeg"].map(|path| Some(PathBuf::from(path))).to_vec()
    };
    for candidate in candidates.into_iter().flatten() {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let lookup = if cfg!(windows) { "where" } else { "which" };
    if let Ok(output) = quiet(Command::new(lookup).arg("ffmpeg")).output() {
        if output.status.success() {
            // `where` lists every match, one per line.
            let path_str = String::from_utf8_lossy(&output.stdout).lines().next().unwrap_or_default().trim().to_string();
            if !path_str.is_empty() {
                return Some(PathBuf::from(path_str));
            }
        }
    }
    None
}

fn format_srt_timestamp(seconds: f64) -> String {
    let millis = if seconds.is_finite() {
        (seconds.max(0.0) * 1000.0).round() as u64
    } else {
        0
    };
    format!(
        "{:02}:{:02}:{:02},{:03}",
        millis / 3_600_000,
        millis / 60_000 % 60,
        millis / 1000 % 60,
        millis % 1000
    )
}

fn build_srt_content(segments: &[SubtitleSegment], mode: &str) -> String {
    let mut srt = String::new();
    let mut cue = 0usize;
    for seg in segments {
        let text = seg.text.trim();
        if text.is_empty() {
            continue;
        }
        cue += 1;
        srt.push_str(&cue.to_string());
        srt.push('\n');
        srt.push_str(&format!(
            "{} --> {}\n",
            format_srt_timestamp(seg.start),
            format_srt_timestamp(seg.end)
        ));

        if mode == "bilingual" {
            if let Some(trans) = seg.translation.as_ref().filter(|t| !t.trim().is_empty()) {
                srt.push_str(trans.trim());
                srt.push('\n');
            }
            srt.push_str(text);
            srt.push_str("\n\n");
        } else if mode == "translate_zh" {
            if let Some(trans) = seg.translation.as_ref().filter(|t| !t.trim().is_empty()) {
                srt.push_str(trans.trim());
                srt.push_str("\n\n");
            } else {
                srt.push_str(text);
                srt.push_str("\n\n");
            }
        } else {
            srt.push_str(text);
            srt.push_str("\n\n");
        }
    }
    srt
}

#[tauri::command]
pub async fn ai_subtitles_cached(file_id: String) -> Result<Option<String>> {
    validate_file_id(&file_id)?;
    Ok(find_cached_srt(&file_id).map(|path| path.to_string_lossy().to_string()))
}

#[tauri::command]
pub async fn ai_subtitles_status(file_id: String) -> Result<Option<SubtitleProgress>> {
    validate_file_id(&file_id)?;
    Ok(ACTIVE_JOBS.lock().get(&file_id).map(|job| job.progress.clone()))
}

#[tauri::command]
pub async fn ai_subtitles_cancel(
    file_id: String,
    window: tauri::WebviewWindow,
) -> Result<bool> {
    validate_file_id(&file_id)?;
    let cancelled = if let Some(job) = ACTIVE_JOBS.lock().get_mut(&file_id) {
        let _ = job.cancel.send(true);
        job.progress = SubtitleProgress {
            file_id: file_id.clone(),
            stage: "cancelled".into(),
            percent: 0,
            message: "已取消生成字幕".into(),
        };
        Some(job.progress.clone())
    } else {
        None
    };
    if let Some(progress) = cancelled {
        let _ = window.app_handle().emit("ai-subtitles-progress", progress);
        Ok(true)
    } else {
        Ok(false)
    }
}

#[tauri::command]
pub async fn ai_subtitles_delete(
    file_id: String,
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
) -> Result<bool> {
    validate_file_id(&file_id)?;
    let primary = get_subtitles_dir().join(format!("{file_id}.srt"));
    let legacy = legacy_subtitles_dir().join(format!("{file_id}.srt"));
    let mut removed_any = false;
    let mut track_removed = false;
    for path in [primary, legacy] {
        if path.is_file() {
            fs::remove_file(&path)?;
            removed_any = true;
        }
        let path_str = path.to_string_lossy().into_owned();
        if state
            .player
            .remove_subtitle_by_path(&file_id, &path_str)
            .await
            .unwrap_or(false)
        {
            track_removed = true;
        }
    }
    if track_removed {
        let snapshot = state.player.status().await;
        let _ = window.app_handle().emit("nimbus-player-state", &snapshot);
    }
    Ok(removed_any)
}

/// Loading a file drops its external subtitle tracks, so subtitles generated earlier are
/// attached again each time their video opens.
pub(crate) async fn restore_saved(app: &tauri::AppHandle, state: &AppState, file_id: &str) {
    if validate_file_id(file_id).is_err() {
        return;
    }
    let Some(srt_path) = find_cached_srt(file_id) else {
        return;
    };
    let path = srt_path.to_string_lossy();
    if let Ok(true) = state.player.add_subtitle_for_file(file_id, &path).await {
        let snapshot = state.player.status().await;
        let _ = app.emit("nimbus-player-state", &snapshot);
    }
}

async fn wait_cancel(rx: &mut watch::Receiver<bool>) {
    while !*rx.borrow_and_update() {
        if rx.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

fn cancel_error() -> NimbusError {
    NimbusError::Validation("已取消生成字幕".into())
}

/// Plan rolling `(start_sec, duration_sec)` windows starting from the current playhead.
/// Returns an empty `Vec` when `duration` is unknown and `preview_only` is false (signals
/// dynamic EOF-driven forward streaming).
fn build_stream_windows(
    start_offset: f64,
    duration: Option<f64>,
    preview_only: bool,
) -> Vec<(f64, f64)> {
    let start = if start_offset.is_finite() {
        start_offset.max(0.0)
    } else {
        0.0
    };
    let known_dur = duration.filter(|d| d.is_finite() && *d > 1.0);
    let forward_end = if preview_only {
        let cap = start + STREAM_PREVIEW_LIMIT_SEC;
        known_dur.map(|d| d.min(cap)).unwrap_or(cap)
    } else if let Some(dur) = known_dur {
        dur
    } else {
        return Vec::new();
    };

    let mut windows = Vec::new();
    let mut cursor = start;
    let mut first = true;
    while cursor + 0.5 < forward_end {
        let step = if first {
            STREAM_FIRST_WINDOW_SEC
        } else {
            STREAM_WINDOW_SEC
        };
        let end = (cursor + step).min(forward_end);
        windows.push((cursor, end - cursor));
        cursor = end;
        first = false;
    }

    if !preview_only && start > 1.0 {
        let mut back = 0.0_f64;
        while back + 0.5 < start {
            let end = (back + STREAM_WINDOW_SEC).min(start);
            windows.push((back, end - back));
            back = end;
        }
    }
    windows
}

async fn translate_segments_in_place(
    client: &reqwest::Client,
    service: &Service,
    api_key: &str,
    segments: &mut [SubtitleSegment],
    cancel_rx: &mut watch::Receiver<bool>,
    strict: bool,
) -> Result<()> {
    for chunk in segments.chunks_mut(TRANSLATION_BATCH) {
        if *cancel_rx.borrow() {
            return Err(cancel_error());
        }
        let lines: Vec<String> = chunk.iter().map(|s| s.text.clone()).collect();
        let mut translated = tokio::select! {
            biased;
            _ = wait_cancel(cancel_rx) => return Err(cancel_error()),
            res = translate_batch(client, service, api_key, &lines) => res,
        };
        if translated.is_err() {
            translated = tokio::select! {
                biased;
                _ = wait_cancel(cancel_rx) => return Err(cancel_error()),
                res = translate_batch(client, service, api_key, &lines) => res,
            };
        }
        match translated {
            Ok(translated) => {
                for (seg, trans) in chunk.iter_mut().zip(translated) {
                    seg.translation = Some(trans);
                }
            }
            Err(reason) => {
                if strict {
                    return Err(NimbusError::Validation(format!(
                        "字幕翻译失败（{reason}），请检查翻译服务后重试"
                    )));
                }
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExtractOutcome {
    Ok,
    EmptyWindow,
    ReachedEof,
    Failed,
}

fn classify_extract_outcome(
    success: bool,
    has_audio: bool,
    dynamic_eof: bool,
    is_backfill: bool,
) -> ExtractOutcome {
    if !success {
        ExtractOutcome::Failed
    } else if has_audio {
        ExtractOutcome::Ok
    } else if dynamic_eof && !is_backfill {
        ExtractOutcome::ReachedEof
    } else {
        ExtractOutcome::EmptyWindow
    }
}

async fn write_srt_atomic(srt_path: &Path, srt_content: &str) -> Result<()> {
    let tmp_path = srt_path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4().simple()));
    if tokio::fs::write(&tmp_path, srt_content).await.is_ok() {
        if tokio::fs::rename(&tmp_path, srt_path).await.is_err() {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            tokio::fs::write(srt_path, srt_content)
                .await
                .map_err(|e| NimbusError::Internal(format!("写入字幕文件失败：{e}")))?;
        }
    } else {
        tokio::fs::write(srt_path, srt_content)
            .await
            .map_err(|e| NimbusError::Internal(format!("写入字幕文件失败：{e}")))?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn flush_srt_to_player(
    file_id: &str,
    srt_path: &Path,
    old_cache_path: Option<&Path>,
    segments: &mut [SubtitleSegment],
    mode: &str,
    state: &AppState,
    app_handle: &tauri::AppHandle,
    first_attach: &mut bool,
) -> Result<bool> {
    segments.sort_by(|a, b| a.start.total_cmp(&b.start));
    let srt_content = build_srt_content(segments, mode);
    if srt_content.is_empty() {
        return Ok(false);
    }
    write_srt_atomic(srt_path, &srt_content).await?;

    let srt_str = srt_path.to_string_lossy().to_string();
    if *first_attach {
        if let Some(old) = old_cache_path {
            let old_str = old.to_string_lossy().to_string();
            if old_str != srt_str {
                let _ = state.player.remove_subtitle_by_path(file_id, &old_str).await;
            }
        }
    }
    let applied = state
        .player
        .sync_subtitle_for_file(file_id, &srt_str)
        .await?;
    if applied && *first_attach {
        *first_attach = false;
        let snapshot = state.player.status().await;
        let _ = app_handle.emit("nimbus-player-state", &snapshot);
    }
    Ok(applied)
}

#[tauri::command]
pub async fn ai_subtitles_generate(
    file_id: String,
    config: AiSubtitleConfig,
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
) -> Result<SubtitleResult> {
    run_generate(window.app_handle().clone(), &state, file_id, config, false).await
}

/// Silently start streaming AI subtitles in the background when playback starts on a video
/// that has no matching subtitle track yet (controlled by `settings.auto_generate`).
pub(crate) async fn maybe_auto_start(app_handle: tauri::AppHandle, file_id: String) {
    if validate_file_id(&file_id).is_err() {
        return;
    }
    // Give mpv embedded tracks and sidecar_subtitles::load a brief moment to settle.
    tokio::time::sleep(Duration::from_millis(1500)).await;

    let state = app_handle.state::<AppState>();
    if state.player.current_file_id().as_deref() != Some(file_id.as_str()) {
        return;
    }
    if find_cached_srt(&file_id).is_some() || ACTIVE_JOBS.lock().contains_key(&file_id) {
        return;
    }

    let loaded = tokio::task::spawn_blocking(|| {
        let settings = load_settings_from(&settings_file_path());
        if !settings.auto_generate {
            return None;
        }
        let key = load_provider_key(&settings.provider, &settings.provider).unwrap_or_default();
        if key.is_empty() && settings.provider != "custom" {
            return None;
        }
        find_ffmpeg()?;
        Some((settings, key))
    })
    .await
    .ok()
    .flatten();

    let Some((settings, api_key)) = loaded else {
        return;
    };

    let want_chinese = matches!(settings.mode.as_str(), "translate_zh" | "bilingual");
    if state
        .player
        .has_subtitle_for_auto_ai(&file_id, want_chinese)
        .await
    {
        return;
    }

    let config = AiSubtitleConfig {
        provider: settings.provider.clone(),
        api_key,
        base_url: if settings.provider == "custom" && !settings.custom_base_url.is_empty() {
            Some(settings.custom_base_url)
        } else {
            None
        },
        model: if settings.provider == "custom" && !settings.custom_model.is_empty() {
            Some(settings.custom_model)
        } else {
            None
        },
        mode: settings.mode,
        scope: settings.scope,
        language: Some(settings.language),
    };

    let _ = run_generate(app_handle.clone(), &state, file_id, config, true).await;
}

async fn run_generate(
    app_handle: tauri::AppHandle,
    state: &AppState,
    file_id: String,
    mut config: AiSubtitleConfig,
    auto_mode: bool,
) -> Result<SubtitleResult> {
    validate_file_id(&file_id)?;

    let (cancel_tx, mut cancel_rx) = watch::channel(false);
    let initial_progress = SubtitleProgress {
        file_id: file_id.clone(),
        stage: "starting".into(),
        percent: 3,
        message: "正在准备边播边生成字幕…".into(),
    };
    {
        let mut jobs = ACTIVE_JOBS.lock();
        if jobs.contains_key(&file_id) {
            return Err(NimbusError::Validation("正在为该视频生成字幕，请稍候".into()));
        }
        jobs.insert(
            file_id.clone(),
            ActiveJob {
                cancel: cancel_tx,
                progress: initial_progress.clone(),
            },
        );
    }
    let _job_guard = ActiveJobGuard(file_id.clone());

    let emit_progress = |stage: &str, percent: u32, message: &str| {
        let progress = SubtitleProgress {
            file_id: file_id.clone(),
            stage: stage.into(),
            percent,
            message: message.into(),
        };
        if let Some(job) = ACTIVE_JOBS.lock().get_mut(&file_id) {
            job.progress = progress.clone();
        }
        let _ = app_handle.emit("ai-subtitles-progress", progress);
    };
    emit_progress("starting", 3, "正在准备边播边生成字幕…");

    // Resolve API key from input or Keychain.
    let provider_for_key = config.provider.clone();
    let entered_key = config.api_key.trim().to_owned();
    if entered_key.is_empty() {
        let loaded = tokio::task::spawn_blocking(move || {
            let settings = load_settings_from(&settings_file_path());
            load_provider_key(&provider_for_key, &settings.provider)
        })
        .await
        .map_err(|e| NimbusError::Internal(e.to_string()))?;
        config.api_key = loaded.unwrap_or_default();
        if config.api_key.is_empty() && config.provider != "custom" {
            return Err(NimbusError::Validation("请先填写或保存 AI 字幕服务的 API Key".into()));
        }
    } else if !auto_mode && AI_PROVIDERS.contains(&provider_for_key.as_str()) {
        let key_to_save = entered_key.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let settings = load_settings_from(&settings_file_path());
            save_provider_key(&provider_for_key, &key_to_save, &settings.provider)
        })
        .await;
    }

    // Settings problems surface before any audio is read.
    let service = resolve_service(&config)?;
    let file = state.store.get_media_file(&file_id)?;

    // 1. Determine media source input (offline copy > local/SMB > pinned proxy)
    let provider = state.store.get_account(&file.account_id)?.account.provider;
    let (media_input, pinned_token) = if let Some(copy) = crate::offline::local_copy(&file) {
        (copy.to_string_lossy().into_owned(), None)
    } else if file.account_id == "local" {
        (crate::paths::native(&file.remote_path).to_string_lossy().into_owned(), None)
    } else if provider == "smb" {
        (
            crate::smb::local_file(state, &file.account_id, &file.remote_path)
                .await?
                .to_string_lossy()
                .into_owned(),
            None,
        )
    } else {
        let (url, token) = state.proxy.create_download_url(file_id.clone()).await;
        (url, Some(token))
    };

    let result = generate_with_input(
        &file_id,
        &config,
        &service,
        &media_input,
        state,
        &app_handle,
        &emit_progress,
        &mut cancel_rx,
        auto_mode,
    )
    .await;

    if let Some(token) = pinned_token {
        state.proxy.release(&token).await;
    }

    if let Err(err) = &result {
        if err.to_string() == "已取消生成字幕" {
            let already_cancelled = ACTIVE_JOBS
                .lock()
                .get(&file_id)
                .is_some_and(|job| job.progress.stage == "cancelled");
            if !already_cancelled {
                emit_progress("cancelled", 0, "已取消生成字幕");
            }
        }
    }
    result
}

#[allow(clippy::too_many_arguments)]
async fn generate_with_input(
    file_id: &str,
    config: &AiSubtitleConfig,
    service: &Service,
    media_input: &str,
    state: &AppState,
    app_handle: &tauri::AppHandle,
    emit_progress: &(impl Fn(&str, u32, &str) + Sync),
    cancel_rx: &mut watch::Receiver<bool>,
    auto_mode: bool,
) -> Result<SubtitleResult> {
    if media_input.starts_with('-') {
        return Err(NimbusError::Validation("无效的媒体路径".into()));
    }

    let ffmpeg_bin = find_ffmpeg().ok_or_else(|| {
        NimbusError::Internal(if cfg!(windows) {
            "未找到 ffmpeg，请安装 ffmpeg（如 winget install ffmpeg），或把 ffmpeg.exe 放在 Cove.exe 旁边".into()
        } else {
            "未在系统中找到 ffmpeg 命令，请先安装 ffmpeg（如 brew install ffmpeg）".into()
        })
    })?;

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(|e| NimbusError::Internal(e.to_string()))?;
    let translate = matches!(config.mode.as_str(), "translate_zh" | "bilingual");
    let api_key = config.api_key.trim();

    // Ask a custom service to translate one line first, so a missing chat model is
    // reported now rather than after audio has been transcribed.
    if translate && service.custom {
        emit_progress("checking", 5, "正在检查翻译服务...");
        let lines = ["Hello.".to_owned()];
        let probe = tokio::select! {
            biased;
            _ = wait_cancel(cancel_rx) => return Err(cancel_error()),
            res = translate_batch(&client, service, api_key, &lines) => res,
        };
        if let Err(reason) = probe {
            return Err(NimbusError::Validation(format!(
                "自定义服务无法翻译（{reason}），请选择“原文”或检查服务后重试"
            )));
        }
    }

    if *cancel_rx.borrow() {
        return Err(cancel_error());
    }

    let status = state.player.status().await;
    let playing_this = status.file_id.as_deref() == Some(file_id);
    let duration = if playing_this && status.duration.is_finite() && status.duration > 1.0 {
        Some(status.duration)
    } else {
        None
    };
    let start_offset = if playing_this && status.position.is_finite() && status.position >= 15.0 {
        (status.position - 5.0).max(0.0)
    } else {
        0.0
    };
    let preview_only = config.scope == "preview";

    let work_dir = std::env::temp_dir().join(format!("cove_audio_{}", uuid::Uuid::new_v4()));
    let _temp_guard = TempAudio(work_dir.clone());
    tokio::fs::create_dir_all(&work_dir)
        .await
        .map_err(|e| NimbusError::Internal(format!("音频提取失败：{e}")))?;

    validate_file_id(file_id)?;
    let srt_path = get_subtitles_dir().join(format!("{file_id}.srt"));
    let live_srt_path = work_dir.join(format!("{file_id}.live.srt"));
    let mut all_segments: Vec<SubtitleSegment> = Vec::new();
    let mut first_attach = true;
    let mut aborted_by_switch = false;

    let planned = build_stream_windows(start_offset, duration, preview_only);
    let dynamic_eof = planned.is_empty();
    let mut dynamic_cursor = start_offset;
    let mut dynamic_backfill: Vec<(f64, f64)> = Vec::new();
    let mut dynamic_idx = 0usize;
    let total_planned = planned.len().max(1);
    let mut planned_idx = 0usize;

    loop {
        if *cancel_rx.borrow() {
            return Err(cancel_error());
        }
        if auto_mode && state.player.current_file_id().as_deref() != Some(file_id) {
            // Viewer switched away from an auto-started video: stop cleanly without wasting quota.
            aborted_by_switch = true;
            break;
        }

        let (win_start, win_dur, is_backfill, pct_base, pct_span) = if !dynamic_eof {
            if planned_idx >= planned.len() {
                break;
            }
            let (ws, wd) = planned[planned_idx];
            let pct_base = 8 + (88 * planned_idx / total_planned) as u32;
            let pct_span = (88 / total_planned).max(1) as u32;
            planned_idx += 1;
            (ws, wd, ws < start_offset, pct_base, pct_span)
        } else if let Some(pair) = dynamic_backfill.pop() {
            (pair.0, pair.1, true, 90, 5)
        } else {
            let wd = if dynamic_idx == 0 {
                STREAM_FIRST_WINDOW_SEC
            } else {
                STREAM_WINDOW_SEC
            };
            let ws = dynamic_cursor;
            dynamic_cursor += wd;
            dynamic_idx += 1;
            let pct_base = (8 + (dynamic_idx as u32 * 8)).min(88);
            (ws, wd, false, pct_base, 8)
        };

        let status_msg = if all_segments.is_empty() {
            "正在流式提取首段音频并识别字幕…".to_owned()
        } else {
            format!("已实时加载 {} 条字幕，边播边生成中…", all_segments.len())
        };
        emit_progress("transcribing", pct_base.min(95), &status_msg);

        if service.supports_timestamps {
            let mp3_path = work_dir.join(format!("win_{win_start:.0}.mp3"));
            let mut extract_output = None;
            let mut audio = Vec::new();
            for attempt in 0..2 {
                let mut cmd = tokio::process::Command::new(&ffmpeg_bin);
                quiet_tokio(&mut cmd);
                cmd.kill_on_drop(true)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .arg("-y");
                if win_start > 0.0 {
                    cmd.args(["-ss", &format!("{win_start:.3}")]);
                }
                cmd.args([
                    "-i",
                    media_input,
                    "-t",
                    &format!("{win_dur:.3}"),
                    "-vn",
                    "-ac",
                    "1",
                    "-ar",
                    "16000",
                    "-b:a",
                    "48k",
                    "-f",
                    "mp3",
                ])
                .arg(&mp3_path);

                let child = cmd
                    .spawn()
                    .map_err(|e| NimbusError::Internal(format!("音频提取失败：{e}")))?;
                let output = tokio::select! {
                    biased;
                    _ = wait_cancel(cancel_rx) => return Err(cancel_error()),
                    res = child.wait_with_output() => {
                        res.map_err(|e| NimbusError::Internal(format!("音频提取失败：{e}")))?
                    }
                };
                if output.status.success() {
                    audio = tokio::fs::read(&mp3_path).await.unwrap_or_default();
                    let _ = tokio::fs::remove_file(&mp3_path).await;
                    extract_output = Some(output);
                    break;
                }
                let _ = tokio::fs::remove_file(&mp3_path).await;
                extract_output = Some(output);
                if attempt == 0 {
                    tokio::select! {
                        biased;
                        _ = wait_cancel(cancel_rx) => return Err(cancel_error()),
                        _ = tokio::time::sleep(Duration::from_millis(1500)) => {}
                    }
                }
            }
            let extract_output = extract_output.expect("at least one ffmpeg attempt");
            match classify_extract_outcome(
                extract_output.status.success(),
                audio.len() >= 1024,
                dynamic_eof,
                is_backfill,
            ) {
                ExtractOutcome::Failed => {
                    let err_msg = String::from_utf8_lossy(&extract_output.stderr);
                    return Err(NimbusError::Internal(format!("音频提取失败：{err_msg}")));
                }
                ExtractOutcome::EmptyWindow => continue,
                ExtractOutcome::ReachedEof => {
                    if start_offset > 1.0 && dynamic_backfill.is_empty() {
                        let mut b = 0.0;
                        while b + 0.5 < start_offset {
                            let e = (b + STREAM_WINDOW_SEC).min(start_offset);
                            dynamic_backfill.push((b, e - b));
                            b = e;
                        }
                        dynamic_backfill.reverse();
                        continue;
                    }
                    break;
                }
                ExtractOutcome::Ok => {}
            }
            if audio.len() as u64 > UPLOAD_LIMIT {
                return Err(NimbusError::Validation("音频片段过大，限制 25MB".into()));
            }
            let response = tokio::select! {
                biased;
                _ = wait_cancel(cancel_rx) => return Err(cancel_error()),
                res = transcribe(&client, service, config, audio, "audio.mp3", "audio/mpeg") => res?,
            };
            let mut batch = chunk_segments(&response, win_start)?;
            if !batch.is_empty() {
                if translate {
                    let strict = all_segments.is_empty();
                    translate_segments_in_place(&client, service, api_key, &mut batch, cancel_rx, strict)
                        .await?;
                }
                all_segments.extend(batch);
                flush_srt_to_player(
                    file_id,
                    &live_srt_path,
                    Some(&srt_path),
                    &mut all_segments,
                    &config.mode,
                    state,
                    app_handle,
                    &mut first_attach,
                )
                .await?;
            }
        } else {
            // Services like SiliconFlow SenseVoiceSmall return plain text without timestamps:
            // extract mono 16kHz s16le PCM and detect speech pauses via ffmpeg silencedetect per window.
            use tokio::io::{AsyncReadExt, AsyncSeekExt};

            let pcm_path = work_dir.join("win_audio.pcm");
            let mut extract_output = None;
            let mut pcm_len = 0u64;
            for attempt in 0..2 {
                let mut cmd = tokio::process::Command::new(&ffmpeg_bin);
                quiet_tokio(&mut cmd);
                cmd.kill_on_drop(true)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .arg("-y");
                if win_start > 0.0 {
                    cmd.args(["-ss", &format!("{win_start:.3}")]);
                }
                cmd.args([
                    "-i",
                    media_input,
                    "-t",
                    &format!("{win_dur:.3}"),
                    "-vn",
                    "-ac",
                    "1",
                    "-ar",
                    "16000",
                    "-af",
                    "silencedetect=noise=-32dB:d=0.6",
                    "-f",
                    "s16le",
                ])
                .arg(&pcm_path);

                let child = cmd
                    .spawn()
                    .map_err(|e| NimbusError::Internal(format!("音频提取失败：{e}")))?;
                let output = tokio::select! {
                    biased;
                    _ = wait_cancel(cancel_rx) => return Err(cancel_error()),
                    res = child.wait_with_output() => {
                        res.map_err(|e| NimbusError::Internal(format!("音频提取失败：{e}")))?
                    }
                };
                if output.status.success() {
                    pcm_len = tokio::fs::metadata(&pcm_path).await.map(|m| m.len()).unwrap_or(0);
                    extract_output = Some(output);
                    break;
                }
                let _ = tokio::fs::remove_file(&pcm_path).await;
                extract_output = Some(output);
                if attempt == 0 {
                    tokio::select! {
                        biased;
                        _ = wait_cancel(cancel_rx) => return Err(cancel_error()),
                        _ = tokio::time::sleep(Duration::from_millis(1500)) => {}
                    }
                }
            }
            let extract_output = extract_output.expect("at least one ffmpeg attempt");
            match classify_extract_outcome(
                extract_output.status.success(),
                pcm_len >= (VAD_BYTES_PER_SEC / 4) as u64,
                dynamic_eof,
                is_backfill,
            ) {
                ExtractOutcome::Failed => {
                    let _ = tokio::fs::remove_file(&pcm_path).await;
                    let err_msg = String::from_utf8_lossy(&extract_output.stderr);
                    return Err(NimbusError::Internal(format!("音频提取失败：{err_msg}")));
                }
                ExtractOutcome::EmptyWindow => {
                    let _ = tokio::fs::remove_file(&pcm_path).await;
                    continue;
                }
                ExtractOutcome::ReachedEof => {
                    let _ = tokio::fs::remove_file(&pcm_path).await;
                    if start_offset > 1.0 && dynamic_backfill.is_empty() {
                        let mut b = 0.0;
                        while b + 0.5 < start_offset {
                            let e = (b + STREAM_WINDOW_SEC).min(start_offset);
                            dynamic_backfill.push((b, e - b));
                            b = e;
                        }
                        dynamic_backfill.reverse();
                        continue;
                    }
                    break;
                }
                ExtractOutcome::Ok => {}
            }

            let win_actual_dur = pcm_len as f64 / VAD_BYTES_PER_SEC as f64;
            let stderr_text = String::from_utf8_lossy(&extract_output.stderr);
            let silences = parse_silence_intervals(&stderr_text, win_actual_dur);
            let intervals = speech_intervals_from_silences(&silences, win_actual_dur);

            if !intervals.is_empty() {
                let mut pcm_file = tokio::fs::File::open(&pcm_path)
                    .await
                    .map_err(|e| NimbusError::Internal(format!("读取音频失败：{e}")))?;

                // Slice all WAV clips in this window (a 2-minute window is <= 3.8 MB total PCM).
                let mut clips: Vec<(f64, f64, Vec<u8>)> = Vec::with_capacity(intervals.len());
                for (seg_start, seg_end) in intervals {
                    let start_sample = (seg_start * f64::from(VAD_SAMPLE_RATE)).floor().max(0.0) as u64;
                    let end_sample = (seg_end * f64::from(VAD_SAMPLE_RATE)).ceil().max(0.0) as u64;
                    let start_byte = (start_sample * 2).min(pcm_len);
                    let end_byte = (end_sample * 2).min(pcm_len);
                    if end_byte <= start_byte {
                        continue;
                    }
                    let mut pcm_buf = vec![0u8; (end_byte - start_byte) as usize];
                    pcm_file
                        .seek(std::io::SeekFrom::Start(start_byte))
                        .await
                        .map_err(|e| NimbusError::Internal(format!("读取音频失败：{e}")))?;
                    pcm_file
                        .read_exact(&mut pcm_buf)
                        .await
                        .map_err(|e| NimbusError::Internal(format!("读取音频失败：{e}")))?;
                    let wav = pcm_bytes_to_wav(&pcm_buf, VAD_SAMPLE_RATE);
                    if wav.len() as u64 <= UPLOAD_LIMIT {
                        clips.push((seg_start, seg_end, wav));
                    }
                }
                drop(pcm_file);
                let _ = tokio::fs::remove_file(&pcm_path).await;

                // Transcribe clips with bounded 4-way concurrency so a 2-minute window finishes in seconds.
                let clip_count = clips.len();
                let total_clips = clip_count.max(1);
                let mut clip_iter = clips.into_iter();
                let mut join_set: tokio::task::JoinSet<Result<Vec<SubtitleSegment>>> =
                    tokio::task::JoinSet::new();
                let mut window_segments: Vec<SubtitleSegment> = Vec::new();
                let mut completed_clips = 0usize;
                let mut window_failures = 0usize;
                let mut consecutive_failures = 0usize;
                let mut last_error: Option<NimbusError> = None;

                let spawn_clip =
                    |set: &mut tokio::task::JoinSet<Result<Vec<SubtitleSegment>>>,
                     seg_start: f64,
                     seg_end: f64,
                     wav: Vec<u8>| {
                        let client_c = client.clone();
                        let service_c = service.clone();
                        let config_c = config.clone();
                        set.spawn(async move {
                            let response = transcribe(
                                &client_c,
                                &service_c,
                                &config_c,
                                wav,
                                "audio.wav",
                                "audio/wav",
                            )
                            .await?;
                            if response.get("segments").and_then(Value::as_array).is_some() {
                                chunk_segments(&response, win_start + seg_start)
                            } else if let Some(text) = response.get("text").and_then(Value::as_str) {
                                Ok(split_segment_sentences(
                                    win_start + seg_start,
                                    win_start + seg_end,
                                    text,
                                ))
                            } else {
                                Ok(Vec::new())
                            }
                        });
                    };

                for _ in 0..VAD_CONCURRENCY {
                    if let Some((seg_start, seg_end, wav)) = clip_iter.next() {
                        spawn_clip(&mut join_set, seg_start, seg_end, wav);
                    }
                }

                while !join_set.is_empty() {
                    if auto_mode && state.player.current_file_id().as_deref() != Some(file_id) {
                        join_set.abort_all();
                        aborted_by_switch = true;
                        break;
                    }
                    let next_res = tokio::select! {
                        biased;
                        _ = wait_cancel(cancel_rx) => {
                            join_set.abort_all();
                            return Err(cancel_error());
                        }
                        res = join_set.join_next() => res,
                    };
                    let Some(joined) = next_res else {
                        break;
                    };
                    let clip_res = match joined {
                        Ok(res) => res,
                        Err(e) => Err(NimbusError::Internal(format!("并发转写任务异常：{e}"))),
                    };
                    match clip_res {
                        Ok(segs) => {
                            window_segments.extend(segs);
                            consecutive_failures = 0;
                        }
                        Err(err) => {
                            let msg = err.to_string();
                            let fatal = matches!(&err, NimbusError::Validation(_))
                                || msg.contains("HTTP 401")
                                || msg.contains("HTTP 403")
                                || msg.contains("HTTP 404");
                            window_failures += 1;
                            consecutive_failures += 1;
                            eprintln!("AI subtitle clip failed (window {win_start:.0}s, failures {window_failures}/{clip_count}): {msg}");
                            if fatal || window_failures > 2 || consecutive_failures > 2 {
                                join_set.abort_all();
                                return Err(err);
                            }
                            last_error = Some(err);
                        }
                    }
                    completed_clips += 1;

                    if let Some((seg_start, seg_end, wav)) = clip_iter.next() {
                        spawn_clip(&mut join_set, seg_start, seg_end, wav);
                    }

                    let sub_pct = (pct_base
                        + (pct_span * completed_clips as u32 / total_clips as u32))
                        .min(96);
                    emit_progress(
                        "transcribing",
                        sub_pct,
                        &if all_segments.is_empty() {
                            format!("正在并发识别首段语音（{completed_clips}/{total_clips}）…")
                        } else {
                            format!("已实时加载 {} 条字幕，边播边生成中…", all_segments.len())
                        },
                    );
                }

                if aborted_by_switch {
                    break;
                }
                if clip_count > 0 && window_failures == clip_count && window_segments.is_empty() {
                    if let Some(err) = last_error {
                        return Err(err);
                    }
                }

                if !window_segments.is_empty() {
                    window_segments.sort_by(|a, b| a.start.total_cmp(&b.start));
                    if translate {
                        let strict = all_segments.is_empty();
                        translate_segments_in_place(
                            &client,
                            service,
                            api_key,
                            &mut window_segments,
                            cancel_rx,
                            strict,
                        )
                        .await?;
                    }
                    all_segments.append(&mut window_segments);
                    flush_srt_to_player(
                        file_id,
                        &live_srt_path,
                        Some(&srt_path),
                        &mut all_segments,
                        &config.mode,
                        state,
                        app_handle,
                        &mut first_attach,
                    )
                    .await?;
                    emit_progress(
                        "transcribing",
                        (pct_base + pct_span).min(96),
                        &format!("已实时加载 {} 条字幕，边播边生成中…", all_segments.len()),
                    );
                }
            } else {
                let _ = tokio::fs::remove_file(&pcm_path).await;
            }
            if dynamic_eof && !is_backfill && win_actual_dur + 1.0 < win_dur {
                if start_offset > 1.0 && dynamic_backfill.is_empty() {
                    let mut b = 0.0;
                    while b + 0.5 < start_offset {
                        let e = (b + STREAM_WINDOW_SEC).min(start_offset);
                        dynamic_backfill.push((b, e - b));
                        b = e;
                    }
                    dynamic_backfill.reverse();
                    continue;
                }
                break;
            }
        }
    }

    if aborted_by_switch {
        emit_progress("cancelled", 0, "已切换视频，停止自动生成字幕");
        return Err(cancel_error());
    }

    if all_segments.is_empty() {
        return Err(NimbusError::Internal(
            "未能从音频中识别到有效字幕文本".into(),
        ));
    }

    // Commit sorted SRT atomically to official cache and swap out the temporary live track.
    all_segments.sort_by(|a, b| a.start.total_cmp(&b.start));
    let final_srt = build_srt_content(&all_segments, &config.mode);
    if final_srt.is_empty() {
        return Err(NimbusError::Internal(
            "未能从音频中识别到有效字幕文本".into(),
        ));
    }
    write_srt_atomic(&srt_path, &final_srt).await?;
    let live_srt_str = live_srt_path.to_string_lossy().to_string();
    let final_srt_str = srt_path.to_string_lossy().to_string();
    let applied_any = state
        .player
        .replace_subtitle_path(file_id, &live_srt_str, &final_srt_str)
        .await?;
    if applied_any {
        let snapshot = state.player.status().await;
        let _ = app_handle.emit("nimbus-player-state", &snapshot);
    }

    emit_progress(
        "completed",
        100,
        if applied_any {
            "AI 字幕已全部生成并加载"
        } else {
            "AI 字幕已保存，当前播放文件已切换"
        },
    );

    Ok(SubtitleResult {
        file_id: file_id.to_owned(),
        srt_path: final_srt_str,
        segment_count: all_segments.len(),
        applied: applied_any,
    })
}

fn validate_file_id(id: &str) -> Result<()> {
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Err(NimbusError::Validation("字幕文件标识无效".into()));
    }
    Ok(())
}
/// The working directory holding the extracted audio chunks.
struct TempAudio(PathBuf);
impl Drop for TempAudio {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
#[cfg(test)]
mod regression_tests {
    use super::*;
    #[test]
    fn timestamp_rounding_carries_into_next_minute() {
        assert_eq!(format_srt_timestamp(59.9999), "00:01:00,000");
        assert_eq!(format_srt_timestamp(-2.0), "00:00:00,000");
    }
    #[test]
    fn srt_cue_numbers_stay_sequential_when_empty_segments_are_skipped() {
        let segments = vec![
            SubtitleSegment { start: 0.0, end: 1.0, text: "第一句".into(), translation: None },
            SubtitleSegment { start: 1.0, end: 2.0, text: "   ".into(), translation: None },
            SubtitleSegment { start: 2.0, end: 3.0, text: "第二句".into(), translation: None },
        ];
        let srt = build_srt_content(&segments, "original");
        assert!(srt.starts_with("1\n00:00:00,000 --> 00:00:01,000\n第一句\n\n2\n00:00:02,000 --> 00:00:03,000\n第二句\n\n"));
    }
    #[test]
    fn settings_file_round_trips_and_normalizes_invalid_values() {
        let dir = std::env::temp_dir().join(format!("cove-ai-settings-{}", uuid::Uuid::new_v4()));
        let path = dir.join("ai_subtitles.json");
        let saved = AiSubtitleSettingsFile {
            provider: "groq".into(),
            mode: "bilingual".into(),
            scope: "full".into(),
            language: "ja".into(),
            custom_base_url: " https://api.example.com/v1/audio/transcriptions ".into(),
            custom_model: " whisper-1 ".into(),
            auto_generate: false,
        };
        save_settings_to(&path, &saved).unwrap();
        let loaded = load_settings_from(&path);
        assert_eq!(loaded.provider, "groq");
        assert_eq!(loaded.mode, "bilingual");
        assert_eq!(loaded.scope, "full");
        assert_eq!(loaded.language, "ja");
        assert_eq!(loaded.custom_base_url, "https://api.example.com/v1/audio/transcriptions");
        assert_eq!(loaded.custom_model, "whisper-1");
        assert!(!loaded.auto_generate);

        let invalid = AiSubtitleSettingsFile {
            provider: "unknown".into(),
            mode: "invalid".into(),
            scope: "other".into(),
            language: "  ".into(),
            custom_base_url: "".into(),
            custom_model: "".into(),
            auto_generate: true,
        };
        save_settings_to(&path, &invalid).unwrap();
        assert_eq!(load_settings_from(&path), AiSubtitleSettingsFile::default());
        let _ = fs::remove_dir_all(&dir);
    }
    #[test]
    fn cached_subtitle_id_cannot_escape_directory() {
        for id in ["", "../secret", "/tmp/file", "a/b"] {
            assert!(validate_file_id(id).is_err());
        }
        assert!(validate_file_id("file-123_abc").is_ok());
    }
    #[test]
    fn failed_extraction_cleans_temporary_audio() {
        let path = std::env::temp_dir().join(format!("cove-cleanup-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("chunk_0000.mp3"), b"partial").unwrap();
        {
            let _guard = TempAudio(path.clone());
        }
        assert!(!path.exists());
    }

    fn config(provider: &str, base_url: Option<&str>, mode: &str) -> AiSubtitleConfig {
        AiSubtitleConfig {
            provider: provider.into(),
            api_key: "sk-builtin".into(),
            base_url: base_url.map(Into::into),
            model: None,
            mode: mode.into(),
            scope: "full".into(),
            language: None,
        }
    }

    #[test]
    fn leftover_custom_address_never_redirects_a_builtin_service() {
        let stale = Some("http://192.168.1.10:8000/v1/audio/transcriptions");
        for (provider, host) in [
            ("siliconflow", "api.siliconflow.cn"),
            ("groq", "api.groq.com"),
            ("openai", "api.openai.com"),
        ] {
            let service = resolve_service(&config(provider, stale, "translate_zh")).unwrap();
            assert!(service
                .transcription
                .starts_with(&format!("https://{host}/")));
            assert!(service.chat.starts_with(&format!("https://{host}/")));
            assert!(!service.custom);
        }
    }

    #[test]
    fn custom_address_also_serves_translation() {
        let service = resolve_service(&config(
            "custom",
            Some(" http://192.168.1.10:8000/v1/audio/transcriptions?x=1 "),
            "translate_zh",
        ))
        .unwrap();
        assert_eq!(
            service.transcription,
            "http://192.168.1.10:8000/v1/audio/transcriptions?x=1"
        );
        assert_eq!(service.chat, "http://192.168.1.10:8000/v1/chat/completions");
        assert!(service.custom);
        let local = resolve_service(&config("custom", Some(""), "bilingual")).unwrap();
        assert_eq!(local.chat, "http://127.0.0.1:8000/v1/chat/completions");
        // Translation needs an address the chat endpoint can be derived from.
        let other = "http://192.168.1.10:9000/asr";
        assert!(resolve_service(&config("custom", Some(other), "translate_zh")).is_err());
        assert!(resolve_service(&config("custom", Some(other), "original")).is_ok());
    }

    #[tokio::test]
    async fn keyless_custom_service_translates_and_a_missing_chat_model_is_reported() {
        use axum::{http::HeaderMap, routing::post, Json, Router};
        async fn chat(headers: HeaderMap) -> Json<Value> {
            let reply = if headers.contains_key("authorization") {
                "带密钥"
            } else {
                "你好。"
            };
            Json(serde_json::json!({ "choices": [{ "message": { "content": reply } }] }))
        }
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let app = Router::new().route("/v1/chat/completions", post(chat));
        tokio::spawn(async move { axum::serve(listener, app).await });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let lines = ["Hello.".to_owned()];

        let address = format!("http://127.0.0.1:{port}/v1/audio/transcriptions");
        let service = resolve_service(&config("custom", Some(&address), "translate_zh")).unwrap();
        let keyless = translate_batch(&client, &service, "", &lines).await;
        assert_eq!(keyless, Ok(vec!["你好。".to_owned()]));
        let keyed = translate_batch(&client, &service, "sk-local", &lines).await;
        assert_eq!(keyed, Ok(vec!["带密钥".to_owned()]));

        // A transcription-only server: the check before extraction fails with the reason.
        let address = format!("http://127.0.0.1:{port}/asr/v1/audio/transcriptions");
        let service = resolve_service(&config("custom", Some(&address), "bilingual")).unwrap();
        let missing = translate_batch(&client, &service, "", &lines).await;
        assert!(missing.unwrap_err().contains("404"));
    }

    #[test]
    fn chunks_keep_their_place_in_the_film() {
        let dir = Path::new("/tmp/work");
        let list = "chunk_0000.mp3,0.000000,600.003813\n\"../chunk_0001.mp3\",600.003813,1200.007812\nchunk_0002.mp3,1200.007812,1200.040000\n";
        let chunks = audio_chunks(list, dir);
        // Names stay inside the work directory; the 30 ms tail is too short for any service.
        assert_eq!(
            chunks,
            vec![
                (dir.join("chunk_0000.mp3"), 0.0),
                (dir.join("chunk_0001.mp3"), 600.003813),
            ]
        );
        let short = audio_chunks("chunk_0000.mp3,0.000000,0.500000\n", dir);
        assert_eq!(short, vec![(dir.join("chunk_0000.mp3"), 0.0)]);
        assert!(audio_chunks("", dir).is_empty());

        let response = serde_json::json!({
            "text": "hello there",
            "segments": [
                { "start": 1.5, "end": 3.0, "text": " hello " },
                { "start": 4.0, "end": 5.0, "text": "  " },
                { "start": 6.0, "text": "there" }
            ]
        });
        let segments = chunk_segments(&response, 600.0).unwrap();
        let timing: Vec<_> = segments
            .iter()
            .map(|s| (s.start, s.end, s.text.as_str()))
            .collect();
        assert_eq!(
            timing,
            vec![(601.5, 603.0, "hello"), (606.0, 608.0, "there")]
        );
    }

    #[test]
    fn silent_chunk_is_empty_but_untimed_speech_is_an_error() {
        assert!(chunk_segments(&serde_json::json!({ "text": " " }), 0.0)
            .unwrap()
            .is_empty());
        assert!(chunk_segments(&serde_json::json!({ "text": "hi" }), 0.0).is_err());
    }

    #[test]
    fn siliconflow_uses_vad_mode_while_other_providers_request_timestamps() {
        assert!(!resolve_service(&config("siliconflow", None, "original"))
            .unwrap()
            .supports_timestamps);
        for provider in ["groq", "openai", "custom"] {
            assert!(resolve_service(&config(provider, None, "original"))
                .unwrap()
                .supports_timestamps);
        }
    }

    #[test]
    fn parses_ffmpeg_silencedetect_including_trailing_silence() {
        let stderr = "\
[silencedetect @ 0x123] silence_start: 0.000
[silencedetect @ 0x123] silence_end: 1.500 | silence_duration: 1.500
[silencedetect @ 0x123] silence_start: 5.250
[silencedetect @ 0x123] silence_end: 6.750 | silence_duration: 1.500
[silencedetect @ 0x123] silence_start: 9.000
";
        let intervals = parse_silence_intervals(stderr, 10.0);
        assert_eq!(intervals, vec![(0.0, 1.5), (5.25, 6.75), (9.0, 10.0)]);
    }

    #[test]
    fn speech_intervals_invert_merge_pad_and_split_long_runs() {
        // Silences: [0, 1], brief gap [3, 3.3], long gap [5, 8], trailing [30, 32]
        // Raw speech: [1, 3], [3.3, 5], [8, 30]
        // [1, 3] and [3.3, 5] merge (gap 0.3 <= 0.4) into [1, 5] -> padded to [0.9, 5.1]
        // [8, 30] padded to [7.9, 30.1] (dur 22.2 > 15s) -> split into 2 equal parts
        let silences = vec![(0.0, 1.0), (3.0, 3.3), (5.0, 8.0), (30.0, 32.0)];
        let speech = speech_intervals_from_silences(&silences, 32.0);
        assert_eq!(speech.len(), 3);
        assert!((speech[0].0 - 0.9).abs() < 1e-6);
        assert!((speech[0].1 - 5.1).abs() < 1e-6);
        assert!((speech[1].0 - 7.9).abs() < 1e-6);
        assert!((speech[2].1 - 30.1).abs() < 1e-6);
        assert!((speech[1].1 - speech[2].0).abs() < 1e-6);

        // Continuous audio with no silences falls back to bounded chunks (25s > 20s -> 2 parts).
        let continuous = speech_intervals_from_silences(&[], 25.0);
        assert_eq!(continuous.len(), 2);
        assert_eq!(continuous[0].0, 0.0);
        assert_eq!(continuous[1].1, 25.0);
    }

    #[test]
    fn cleans_sensevoice_special_tokens_and_builds_valid_wav() {
        let cleaned = clean_asr_text("<|zh|><|NEUTRAL|><|Speech|>  你好   世界！ <|BGM|>");
        assert_eq!(cleaned, "你好 世界！");

        let pcm = vec![0u8; 640];
        let wav = pcm_bytes_to_wav(&pcm, 16_000);
        assert_eq!(wav.len(), 44 + pcm.len());
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[36..40], b"data");
    }

    #[test]
    fn splits_long_multi_sentence_utterances_proportionally() {
        let short = split_segment_sentences(1.0, 4.0, "<|en|>Hello world. How are you?");
        assert_eq!(short.len(), 1);
        assert_eq!(short[0].text, "Hello world. How are you?");
        assert_eq!(short[0].start, 1.0);
        assert_eq!(short[0].end, 4.0);

        let long = split_segment_sentences(10.0, 20.0, "第一句台词很长。第二句台词很长。");
        assert_eq!(long.len(), 2);
        assert_eq!(long[0].text, "第一句台词很长。");
        assert_eq!(long[1].text, "第二句台词很长。");
        assert!((long[0].start - 10.0).abs() < 1e-6);
        assert!((long[0].end - 15.0).abs() < 1e-6);
        assert!((long[1].start - 15.0).abs() < 1e-6);
        assert!((long[1].end - 20.0).abs() < 1e-6);
    }

    #[test]
    fn stream_windows_prioritize_playhead_and_backfill_head() {
        // Mid-film playhead at 180s on a 400s video: first 30s at 180..210, then 210..330, 330..400,
        // then backfill 0..120 and 120..180.
        let windows = build_stream_windows(180.0, Some(400.0), false);
        assert_eq!(
            windows,
            vec![
                (180.0, 30.0),
                (210.0, 120.0),
                (330.0, 70.0),
                (0.0, 120.0),
                (120.0, 60.0),
            ]
        );

        // Preview caps at 300s from start without backfill.
        let preview = build_stream_windows(0.0, Some(1800.0), true);
        assert_eq!(
            preview,
            vec![(0.0, 30.0), (30.0, 120.0), (150.0, 120.0), (270.0, 30.0)]
        );

        // Unknown duration in full mode returns empty vec to signal dynamic EOF streaming.
        assert!(build_stream_windows(0.0, None, false).is_empty());
    }

    #[test]
    fn classify_extract_outcome_handles_all_branches() {
        assert_eq!(classify_extract_outcome(false, false, false, false), ExtractOutcome::Failed);
        assert_eq!(classify_extract_outcome(false, true, true, false), ExtractOutcome::Failed);
        assert_eq!(classify_extract_outcome(true, true, false, false), ExtractOutcome::Ok);
        assert_eq!(classify_extract_outcome(true, true, true, true), ExtractOutcome::Ok);
        assert_eq!(classify_extract_outcome(true, false, true, false), ExtractOutcome::ReachedEof);
        assert_eq!(classify_extract_outcome(true, false, true, true), ExtractOutcome::EmptyWindow);
        assert_eq!(classify_extract_outcome(true, false, false, false), ExtractOutcome::EmptyWindow);
        assert_eq!(classify_extract_outcome(true, false, false, true), ExtractOutcome::EmptyWindow);
    }

    #[tokio::test]
    async fn transcribe_and_translate_errors_redact_request_url() {
        // Bind and immediately drop a loopback listener so requests fail without a remote server.
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);

        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let service = Service {
            transcription: format!("http://127.0.0.1:{port}/v1/audio/transcriptions?key=secret-token"),
            chat: format!("http://127.0.0.1:{port}/v1/chat/completions?key=secret-token"),
            model: "whisper-1".into(),
            chat_model: "gpt-4o-mini",
            custom: true,
            supports_timestamps: true,
        };
        let cfg = config("custom", Some(&service.transcription), "translate_zh");

        let trans_err = transcribe(
            &client,
            &service,
            &cfg,
            vec![0u8; 32],
            "audio.mp3",
            "audio/mpeg",
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(!trans_err.contains("secret-token"), "transcribe error leaked URL: {trans_err}");

        let chat_err = translate_batch(&client, &service, "", &["Hello.".to_owned()])
            .await
            .unwrap_err();
        assert!(!chat_err.contains("secret-token"), "translate error leaked URL: {chat_err}");
    }
}

