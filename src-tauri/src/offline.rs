//! Videos kept on this Mac for watching without streaming. Downloads run one at a time through the
//! stream proxy (which knows every cloud provider), resume after a dropped connection, and report
//! "offline-progress" events. A finished copy is what playback opens.
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{LazyLock, OnceLock},
    time::{Duration, Instant},
};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::AsyncWriteExt;

use crate::{
    error::{NimbusError, Result},
    model::MediaFile,
    AppState,
};

static DIRECTORY: OnceLock<PathBuf> = OnceLock::new();
static STATE: LazyLock<parking_lot::Mutex<OfflineState>> = LazyLock::new(Default::default);
static WAKE: LazyLock<tokio::sync::Notify> = LazyLock::new(tokio::sync::Notify::new);
const ATTEMPTS: usize = 4;

struct RunningJob {
    job_id: u64,
    file_id: String,
    cancel: tokio::sync::watch::Sender<bool>,
}

#[derive(Default)]
struct OfflineState {
    next_job_id: u64,
    queue: VecDeque<String>,
    active: HashMap<String, Progress>,
    running: Option<RunningJob>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub file_id: String,
    /// "queued", "downloading", "done", "failed" or "cancelled".
    pub state: String,
    pub received: u64,
    pub total: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

pub fn init(data_dir: &Path) {
    let _ = DIRECTORY.set(data_dir.join("Offline"));
}

fn directory() -> Result<&'static PathBuf> {
    DIRECTORY.get().ok_or_else(|| NimbusError::Internal("离线目录尚未初始化".into()))
}

/// Only ids made by the library (uuids) name files here, so nothing can point outside the folder.
fn valid_id(file_id: &str) -> bool {
    !file_id.is_empty() && file_id.len() <= 64 && file_id.chars().all(|character| character.is_ascii_alphanumeric() || character == '-')
}

fn extension_of(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .filter(|extension| extension.len() <= 5 && extension.chars().all(|character| character.is_ascii_alphanumeric()))
        .unwrap_or_else(|| "video".into())
}

fn final_path(file: &MediaFile) -> Result<PathBuf> {
    if !valid_id(&file.id) {
        return Err(NimbusError::Validation("文件标识无效".into()));
    }
    Ok(directory()?.join(format!("{}.{}", file.id, extension_of(&file.display_name))))
}

fn partial_path(file_id: &str) -> Result<PathBuf> {
    Ok(directory()?.join(format!(".{file_id}.part")))
}

/// The downloaded copy of a file, when there is a complete one.
pub fn local_copy(file: &MediaFile) -> Option<PathBuf> {
    let path = final_path(file).ok()?;
    path.is_file().then_some(path)
}

fn emit(app: &AppHandle, progress: &Progress) {
    let _ = app.emit("offline-progress", progress);
}

fn enqueue_into(state: &mut OfflineState, files: Vec<MediaFile>, has_copy: impl Fn(&MediaFile) -> bool) -> Vec<Progress> {
    let mut queued = Vec::new();
    for file in files {
        if has_copy(&file) || state.queue.contains(&file.id) || state.active.contains_key(&file.id) {
            continue;
        }
        state.queue.push_back(file.id.clone());
        let progress = Progress {
            file_id: file.id.clone(),
            state: "queued".into(),
            received: 0,
            total: file.size,
            message: None,
        };
        state.active.insert(file.id, progress.clone());
        queued.push(progress);
    }
    queued
}

fn cancel_in(state: &mut OfflineState, file_ids: &[String]) -> (Vec<String>, Vec<String>) {
    let mut emitted = Vec::new();
    let mut remove_parts = Vec::new();
    for id in file_ids {
        state.queue.retain(|queued| queued != id);
        let was_active = state.active.remove(id).is_some();
        let is_running = match state.running.as_ref() {
            Some(job) if job.file_id == *id => {
                let _ = job.cancel.send(true);
                true
            }
            _ => false,
        };
        if was_active || is_running {
            emitted.push(id.clone());
        }
        // An active download cleans its .part file once fetch drops its file handle.
        if !is_running {
            remove_parts.push(id.clone());
        }
    }
    (emitted, remove_parts)
}

/// Queue files for download; ones already downloaded, queued or not from a cloud are skipped.
pub fn enqueue(app: &AppHandle, files: Vec<MediaFile>) -> usize {
    let queued = {
        let mut state = STATE.lock();
        enqueue_into(&mut state, files, |file| local_copy(file).is_some())
    };
    let count = queued.len();
    for progress in &queued {
        emit(app, progress);
    }
    if count > 0 {
        WAKE.notify_one();
    }
    count
}

/// Stop downloading (or waiting to download) these files and drop what was fetched.
pub fn cancel(app: &AppHandle, file_ids: &[String]) {
    let (emitted, remove_parts) = {
        let mut state = STATE.lock();
        cancel_in(&mut state, file_ids)
    };
    for id in remove_parts {
        if let Ok(path) = partial_path(&id) {
            let _ = std::fs::remove_file(path);
        }
    }
    for id in emitted {
        emit(app, &Progress { file_id: id, state: "cancelled".into(), received: 0, total: 0, message: None });
    }
}

/// Delete downloaded copies.
pub fn remove(app: &AppHandle, files: &[MediaFile]) {
    for file in files {
        if let Ok(path) = final_path(file) {
            let _ = std::fs::remove_file(path);
        }
        emit(app, &Progress { file_id: file.id.clone(), state: "cancelled".into(), received: 0, total: 0, message: None });
    }
}

/// Cancel and delete any offline downloads (complete or partial) for the given file ids.
pub fn remove_by_ids(app: &AppHandle, file_ids: &[String]) {
    if file_ids.is_empty() {
        return;
    }
    cancel(app, file_ids);
    let wanted: HashSet<&str> = file_ids
        .iter()
        .map(String::as_str)
        .filter(|id| valid_id(id))
        .collect();
    if wanted.is_empty() {
        return;
    }
    let Ok(dir) = directory() else { return };
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let Some((id, _)) = name.split_once('.') else { continue };
        if wanted.contains(id) && std::fs::remove_file(entry.path()).is_ok() {
            emit(app, &Progress { file_id: id.to_owned(), state: "cancelled".into(), received: 0, total: 0, message: None });
        }
    }
}

/// Remove downloaded copies and partial files whose library item or source memberships no longer exist.
pub fn prune_orphans(store: &crate::store::Store) {
    let Ok(dir) = directory() else { return };
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let id = if let Some(rest) = name.strip_prefix('.').and_then(|value| value.strip_suffix(".part")) {
            rest
        } else if !name.starts_with('.') {
            let Some((id, _)) = name.split_once('.') else { continue };
            id
        } else {
            continue;
        };
        let in_use = {
            let state = STATE.lock();
            state.queue.iter().any(|queued| queued == id)
                || state.active.contains_key(id)
                || matches!(state.running.as_ref(), Some(job) if job.file_id == id)
        };
        if in_use {
            continue;
        }
        let keep = store.get_media_file(id).is_ok() && store.has_source_file(id).unwrap_or(false);
        if !keep {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// What is downloaded, downloading or waiting.
pub fn list(state: &AppState) -> Vec<Progress> {
    let mut items: Vec<Progress> = STATE.lock().active.values().cloned().collect();
    let Ok(entries) = directory().and_then(|directory| Ok(std::fs::read_dir(directory)?)) else {
        return items;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let Some((id, _)) = name.split_once('.') else { continue };
        if items.iter().any(|item| item.file_id == id) || state.store.get_media_file(id).is_err() {
            continue;
        }
        let size = entry.metadata().map(|metadata| metadata.len()).unwrap_or(0);
        items.push(Progress { file_id: id.to_owned(), state: "done".into(), received: size, total: size, message: None });
    }
    items
}

fn finish_job(state: &mut OfflineState, job_id: u64, file_id: &str, was_cancelled: bool) -> Option<u64> {
    if matches!(state.running.as_ref(), Some(job) if job.job_id == job_id) {
        state.running = None;
    }
    if was_cancelled {
        return None;
    }
    let finished = state.active.remove(file_id);
    Some(finished.as_ref().map_or(0, |progress| progress.total))
}

/// The download worker: one file at a time, for as long as the app runs.
pub fn start(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let store = std::sync::Arc::clone(&app.state::<AppState>().store);
        let _ = tokio::task::spawn_blocking(move || prune_orphans(&store)).await;
        loop {
            let next = {
                let mut state = STATE.lock();
                match state.queue.pop_front() {
                    Some(file_id) => {
                        state.next_job_id += 1;
                        let job_id = state.next_job_id;
                        let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
                        state.running = Some(RunningJob {
                            job_id,
                            file_id: file_id.clone(),
                            cancel: cancel_tx,
                        });
                        Some((job_id, file_id, cancel_rx))
                    }
                    None => None,
                }
            };
            let Some((job_id, file_id, mut cancel_rx)) = next else {
                WAKE.notified().await;
                continue;
            };
            let result = download(&app, job_id, &file_id, &mut cancel_rx).await;
            let was_cancelled = *cancel_rx.borrow();
            let total = {
                let mut state = STATE.lock();
                finish_job(&mut state, job_id, &file_id, was_cancelled)
            };
            let Some(total) = total else {
                continue;
            };
            let progress = match result {
                Ok(size) => Progress { file_id, state: "done".into(), received: size, total: size, message: None },
                Err(error) => Progress { file_id, state: "failed".into(), received: 0, total, message: Some(error.to_string()) },
            };
            emit(&app, &progress);
        }
    });
}

async fn rename_replacing(partial: &Path, target: &Path) -> std::io::Result<()> {
    match tokio::fs::rename(partial, target).await {
        Ok(()) => Ok(()),
        Err(err) => {
            if cfg!(windows) && tokio::fs::try_exists(target).await.unwrap_or(false) {
                let _ = tokio::fs::remove_file(target).await;
                tokio::fs::rename(partial, target).await
            } else {
                Err(err)
            }
        }
    }
}

async fn wait_cancel(cancel_rx: &mut tokio::sync::watch::Receiver<bool>) {
    while !*cancel_rx.borrow_and_update() {
        if cancel_rx.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

async fn download(
    app: &AppHandle,
    job_id: u64,
    file_id: &str,
    cancel_rx: &mut tokio::sync::watch::Receiver<bool>,
) -> Result<u64> {
    let state = app.state::<AppState>();
    let file = state.store.get_media_file(file_id)?;
    let target = final_path(&file)?;
    let partial = partial_path(file_id)?;
    tokio::fs::create_dir_all(target.parent().unwrap_or(Path::new("/"))).await?;
    let (url, token) = state.proxy.create_download_url(file_id.to_owned()).await;
    let report_cancel = cancel_rx.clone();
    let report = |progress: Progress| {
        let mut offline_state = STATE.lock();
        if !matches!(offline_state.running.as_ref(), Some(job) if job.job_id == job_id)
            || *report_cancel.borrow()
        {
            return;
        }
        offline_state.active.insert(progress.file_id.clone(), progress.clone());
        drop(offline_state);
        emit(app, &progress);
    };
    let result = fetch(&file, &url, &partial, cancel_rx, report).await;
    state.proxy.release(&token).await;
    let size = match result {
        Ok(size) => size,
        Err(error) => {
            if *cancel_rx.borrow() {
                let _ = tokio::fs::remove_file(&partial).await;
            }
            return Err(error);
        }
    };
    if *cancel_rx.borrow() {
        let _ = tokio::fs::remove_file(&partial).await;
        return Err(NimbusError::Validation("已取消".into()));
    }
    rename_replacing(&partial, &target).await?;
    Ok(size)
}

fn parse_content_range_total(header: Option<&reqwest::header::HeaderValue>) -> Option<u64> {
    let value = header?.to_str().ok()?;
    let (_, total) = value.rsplit_once('/')?;
    total.trim().parse::<u64>().ok()
}

/// Fetch into `partial`, continuing from what it holds; a dropped connection resumes a few times.
async fn fetch(
    file: &MediaFile,
    url: &str,
    partial: &Path,
    cancel_rx: &mut tokio::sync::watch::Receiver<bool>,
    report: impl Fn(Progress),
) -> Result<u64> {
    let client = crate::http_client::direct_transfer_http();
    let mut last_error = None;
    for attempt in 0..ATTEMPTS {
        if *cancel_rx.borrow() {
            return Err(NimbusError::Validation("已取消".into()));
        }
        if attempt > 0 {
            tokio::select! {
                biased;
                _ = wait_cancel(cancel_rx) => return Err(NimbusError::Validation("已取消".into())),
                _ = tokio::time::sleep(Duration::from_secs(2 * attempt as u64)) => {}
            }
        }
        let mut received = tokio::fs::metadata(partial).await.map(|metadata| metadata.len()).unwrap_or(0);
        let request = client
            .get(url)
            .header(reqwest::header::RANGE, format!("bytes={received}-"));
        let sent = tokio::select! {
            biased;
            _ = wait_cancel(cancel_rx) => return Err(NimbusError::Validation("已取消".into())),
            res = request.send() => res,
        };
        let raw_response = match sent {
            Ok(response) => response,
            Err(error) => {
                last_error = Some(NimbusError::from(error));
                continue;
            }
        };
        if received > 0 && raw_response.status() == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
            let _ = tokio::fs::remove_file(partial).await;
            last_error = Some(NimbusError::Validation("下载续传范围失效，正在重试".into()));
            continue;
        }
        let mut response = match raw_response.error_for_status() {
            Ok(response) => response,
            Err(error) => {
                last_error = Some(NimbusError::from(error));
                continue;
            }
        };
        if *cancel_rx.borrow() {
            return Err(NimbusError::Validation("已取消".into()));
        }
        // A server that ignores the range sends the whole file again.
        let resumed = response.status() == reqwest::StatusCode::PARTIAL_CONTENT;
        if !resumed {
            received = 0;
        }
        let append = resumed && received > 0;
        let total = parse_content_range_total(response.headers().get(reqwest::header::CONTENT_RANGE))
            .or_else(|| {
                response
                    .content_length()
                    .map(|length| if append { length + received } else { length })
            })
            .unwrap_or(file.size);
        let mut output = tokio::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(append)
            .truncate(!append)
            .open(partial)
            .await?;
        let mut reported = Instant::now();
        let outcome: Result<()> = async {
            loop {
                let next_chunk = tokio::select! {
                    biased;
                    _ = wait_cancel(cancel_rx) => return Err(NimbusError::Validation("已取消".into())),
                    res = response.chunk() => res?,
                };
                let Some(chunk) = next_chunk else { break };
                output.write_all(&chunk).await?;
                received += chunk.len() as u64;
                if reported.elapsed() >= Duration::from_millis(500) {
                    reported = Instant::now();
                    report(Progress { file_id: file.id.clone(), state: "downloading".into(), received, total, message: None });
                }
            }
            output.flush().await?;
            Ok(())
        }
        .await;
        drop(output);
        match outcome {
            Ok(()) if total == 0 || received >= total => return Ok(received),
            Ok(()) => last_error = Some(NimbusError::Validation("下载提前结束".into())),
            Err(error) if *cancel_rx.borrow() => return Err(error),
            Err(error) => last_error = Some(error),
        }
    }
    Err(last_error.unwrap_or_else(|| NimbusError::Validation("下载失败".into())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(id: &str, size: u64) -> MediaFile {
        MediaFile {
            id: id.into(),
            account_id: "cloud".into(),
            remote_path: "/a.mkv".into(),
            cloud_path: None,
            display_name: "a.mkv".into(),
            size,
            etag: None,
            mime_type: None,
            source_id: None,
            source_ids: Vec::new(),
            media_kind: Some("movie".into()),
        }
    }

    /// A server that honours "Range: bytes=N-", like the stream proxy.
    async fn serve(content: &'static [u8]) -> String {
        use axum::{http::{HeaderMap, StatusCode}, routing::get, Router};
        let router = Router::new().route(
            "/file",
            get(move |headers: HeaderMap| async move {
                let start = headers
                    .get("range")
                    .and_then(|value| value.to_str().ok())
                    .and_then(|value| value.strip_prefix("bytes="))
                    .and_then(|value| value.trim_end_matches('-').parse::<usize>().ok());
                match start {
                    Some(start) => (StatusCode::PARTIAL_CONTENT, content[start..].to_vec()),
                    None => (StatusCode::OK, content.to_vec()),
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        format!("http://{address}/file")
    }

    #[tokio::test]
    async fn downloads_whole_files_and_resumes_a_partial_one() {
        static CONTENT: LazyLock<Vec<u8>> = LazyLock::new(|| (0..3_000_000u32).map(|value| (value % 251) as u8).collect());
        let url = serve(CONTENT.as_slice()).await;
        let directory = std::env::temp_dir().join(format!("cove-offline-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();

        let fresh = directory.join(".fresh.part");
        let (_tx1, mut rx1) = tokio::sync::watch::channel(false);
        let size = fetch(&file("fresh", CONTENT.len() as u64), &url, &fresh, &mut rx1, |_| ()).await.unwrap();
        assert_eq!(size, CONTENT.len() as u64);
        assert_eq!(std::fs::read(&fresh).unwrap(), *CONTENT);

        // Half was fetched before the connection dropped: only the rest is requested.
        let resumed = directory.join(".resumed.part");
        std::fs::write(&resumed, &CONTENT[..1_234_567]).unwrap();
        let (_tx2, mut rx2) = tokio::sync::watch::channel(false);
        let size = fetch(&file("resumed", CONTENT.len() as u64), &url, &resumed, &mut rx2, |_| ()).await.unwrap();
        assert_eq!(size, CONTENT.len() as u64);
        assert_eq!(std::fs::read(&resumed).unwrap(), *CONTENT);
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn copies_are_named_by_library_id_only() {
        assert!(valid_id("0f3c2a9e-1d2b-4c5d-8e9f-001122334455"));
        assert!(!valid_id("../etc"));
        assert!(!valid_id("a/b"));
        assert!(!valid_id(""));
        assert_eq!(extension_of("剧.S01E01.MKV"), "mkv");
        assert_eq!(extension_of("no-extension"), "video");
        assert_eq!(extension_of("weird.ex/t"), "video");
    }

    #[tokio::test]
    async fn uses_content_range_when_library_size_is_zero_or_stale() {
        use axum::{http::{header, HeaderMap, StatusCode}, routing::get, Router};
        static BODY: &[u8] = b"0123456789abcdef";
        let router = Router::new().route(
            "/file",
            get(|headers: HeaderMap| async move {
                assert_eq!(headers.get("range").and_then(|v| v.to_str().ok()), Some("bytes=0-"));
                (
                    StatusCode::PARTIAL_CONTENT,
                    [(header::CONTENT_RANGE, format!("bytes 0-{}/{}", BODY.len() - 1, BODY.len()))],
                    BODY.to_vec(),
                )
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/file", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let directory = std::env::temp_dir().join(format!("cove-offline-range-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();

        // Both unknown (0) and shrunken (file.size > actual) complete with actual server size.
        for size in [0, 999_999] {
            let part = directory.join(format!(".{size}.part"));
            let (_tx, mut rx) = tokio::sync::watch::channel(false);
            let downloaded = fetch(&file(&format!("f{size}"), size), &url, &part, &mut rx, |_| ()).await.unwrap();
            assert_eq!(downloaded, BODY.len() as u64);
        }
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn cancel_and_immediate_reenqueue_keeps_old_job_cancelled_and_new_job_queued() {
        let mut state = OfflineState::default();
        let (tx, rx) = tokio::sync::watch::channel(false);
        state.next_job_id = 1;
        state.running = Some(RunningJob {
            job_id: 1,
            file_id: "vid-1".into(),
            cancel: tx,
        });
        state.active.insert(
            "vid-1".into(),
            Progress {
                file_id: "vid-1".into(),
                state: "downloading".into(),
                received: 50,
                total: 100,
                message: None,
            },
        );

        let (emitted, remove_parts) = cancel_in(&mut state, &["vid-1".to_owned()]);
        assert_eq!(emitted, vec!["vid-1"]);
        assert!(remove_parts.is_empty());
        assert!(*rx.borrow(), "old job watch signal must stay cancelled");

        // Immediately re-enqueue the same file before the old job cleans up.
        let queued = enqueue_into(&mut state, vec![file("vid-1", 100)], |_| false);
        assert_eq!(queued.len(), 1);
        assert!(*rx.borrow(), "re-enqueue must not clear old job cancellation");
        assert_eq!(state.queue.front().map(String::as_str), Some("vid-1"));
        assert_eq!(state.active["vid-1"].state, "queued");

        // When the old cancelled job finishes, it clears `running` but preserves the new queued entry.
        assert_eq!(finish_job(&mut state, 1, "vid-1", true), None);
        assert!(state.running.is_none());
        assert_eq!(state.active["vid-1"].state, "queued");
        assert_eq!(state.queue.front().map(String::as_str), Some("vid-1"));
    }

    #[tokio::test]
    async fn fetch_aborts_immediately_when_cancelled() {
        use axum::{routing::get, Router};
        let router = Router::new().route(
            "/slow",
            get(|| async {
                tokio::time::sleep(Duration::from_secs(30)).await;
                "late"
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/slow", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let directory = std::env::temp_dir().join(format!("cove-offline-cancel-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let part = directory.join(".slow.part");

        let (tx, mut rx) = tokio::sync::watch::channel(false);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let _ = tx.send(true);
        });
        let started = Instant::now();
        let err = fetch(&file("slow", 4), &url, &part, &mut rx, |_| ()).await.unwrap_err();
        assert!(err.to_string().contains("已取消"));
        assert!(started.elapsed() < Duration::from_secs(2));
        let _ = std::fs::remove_dir_all(directory);
    }
}
