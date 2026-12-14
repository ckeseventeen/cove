//! Unified media file type classification used across all storage providers.

pub const VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "m4v", "mov", "mkv", "avi", "wmv", "flv", "webm", "ts", "m2ts", "rmvb", "rm", "mpg",
    "mpeg", "vob",
];

pub const AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "m4a", "flac", "wav", "aac", "ogg", "opus", "wma", "ape", "aiff",
];

/// Documents the library can index; the reader is PDFKit, so only PDF for now.
pub const DOCUMENT_EXTENSIONS: &[&str] = &["pdf"];

/// Check if a filename is a document the built-in reader can open.
pub fn is_document(name: &str) -> bool {
    name.rsplit_once('.')
        .map(|(_, ext)| DOCUMENT_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// Check if a filename has a recognized video extension.
pub fn is_video(name: &str) -> bool {
    name.rsplit_once('.')
        .map(|(_, ext)| VIDEO_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// Check if a filename has a recognized audio extension.
pub fn is_audio(name: &str) -> bool {
    name.rsplit_once('.')
        .map(|(_, ext)| AUDIO_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// Check if a filename is any recognized media type.
pub fn is_media(name: &str) -> bool {
    is_video(name) || is_audio(name)
}

/// Classify a media file as "movie" (video) or "music" (audio).
pub fn media_kind(name: &str) -> Option<&'static str> {
    if is_video(name) {
        Some("movie")
    } else if is_audio(name) {
        Some("music")
    } else {
        None
    }
}

/// Check if a filename belongs to a library source kind ("movie", "music", "document", or "course").
pub fn matches_kind(name: &str, kind: &str) -> bool {
    match kind {
        "document" => is_document(name),
        "course" => is_video(name) || is_document(name),
        "music" => is_audio(name),
        _ => is_video(name),
    }
}

