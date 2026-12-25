//! Keeping media folders current without the 重新扫描 button. Cloud folders are rescanned once their
//! last scan is a few hours old; local folders every half hour and, through FSEvents, a few seconds
//! after files change in them. Every scan, manual or not, reports itself as a `source-scan` event so
//! the window can show it and refresh.
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, LazyLock,
    },
    time::{Duration, Instant},
};

use notify::{
    event::{CreateKind, ModifyKind, RemoveKind},
    EventKind, RecursiveMode, Watcher,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::{
    error::{NimbusError, Result},
    model::{MediaSource, ScanResult},
    AppState,
};

pub const SCAN_CANCELLED: &str = "已取消扫描";

pub fn is_cancelled(error: &NimbusError) -> bool {
    matches!(error, NimbusError::Validation(message) if message == SCAN_CANCELLED)
}

const CLOUD_INTERVAL: i64 = 6 * 60 * 60;
const LOCAL_INTERVAL: i64 = 30 * 60;
/// After a failed background scan (signed out, offline), wait this long before trying that folder again.
const RETRY_AFTER: i64 = 60 * 60;
const STARTUP_DELAY: Duration = Duration::from_secs(30);
const TICK: Duration = Duration::from_secs(10 * 60);
/// File changes settle (a copy in progress, a batch of renames) before a local folder is rescanned.
const SETTLE: Duration = Duration::from_secs(5);
const MAX_SETTLE: Duration = Duration::from_secs(30);
const PROGRESS_INTERVAL: Duration = Duration::from_millis(300);

static SCANNING: LazyLock<parking_lot::Mutex<HashMap<String, Arc<AtomicBool>>>> =
    LazyLock::new(Default::default);
static FAILED_AT: LazyLock<parking_lot::Mutex<HashMap<String, i64>>> = LazyLock::new(Default::default);
static WATCHER: LazyLock<parking_lot::Mutex<Option<notify::RecommendedWatcher>>> = LazyLock::new(Default::default);
static WATCHED: LazyLock<parking_lot::Mutex<Vec<(PathBuf, String)>>> = LazyLock::new(Default::default);
static CHANGED: LazyLock<parking_lot::Mutex<Option<tokio::sync::mpsc::UnboundedSender<String>>>> =
    LazyLock::new(Default::default);
static WATCH_WAKE: LazyLock<tokio::sync::Notify> = LazyLock::new(tokio::sync::Notify::new);

/// Held while a source scans, so a background scan never runs over a manual one and callers can cancel it.
struct ScanGuard {
    source_id: String,
    cancel: Arc<AtomicBool>,
}

impl ScanGuard {
    fn acquire(source_id: &str) -> Option<Self> {
        let mut scanning = SCANNING.lock();
        if scanning.contains_key(source_id) {
            return None;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        scanning.insert(source_id.to_owned(), Arc::clone(&cancel));
        Some(Self {
            source_id: source_id.to_owned(),
            cancel,
        })
    }
}

impl Drop for ScanGuard {
    fn drop(&mut self) {
        SCANNING.lock().remove(&self.source_id);
    }
}

/// Request cancellation of an active scan for `source_id`. Returns `true` if one was running.
pub(crate) fn cancel(source_id: &str) -> bool {
    if let Some(flag) = SCANNING.lock().get(source_id) {
        flag.store(true, Ordering::Relaxed);
        true
    } else {
        false
    }
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct ScanEvent<'a> {
    source_id: &'a str,
    /// "started", "progress", "finished", "failed" or "cancelled".
    phase: &'a str,
    background: bool,
    added: usize,
    removed: usize,
    visited_directories: usize,
    discovered_files: usize,
    message: Option<String>,
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or_default()
}

/// Whether a source should be rescanned in the background now.
pub fn is_due(source: &MediaSource, provider: &str, now: i64, failed_at: Option<i64>) -> bool {
    if source.remote_root == "/" {
        return false;
    }
    if failed_at.is_some_and(|failed| now - failed < RETRY_AFTER) {
        return false;
    }
    // A share on the local network is as cheap to read as a local disk.
    let interval = if matches!(provider, "local" | "smb") { LOCAL_INTERVAL } else { CLOUD_INTERVAL };
    source.last_scan_at.map_or(true, |last| now - last >= interval)
}

/// Scan one source and report it. A second scan of the same source while one runs is refused.
pub(crate) async fn scan(app: &AppHandle, source_id: &str, background: bool) -> Result<ScanResult> {
    let Some(guard) = ScanGuard::acquire(source_id) else {
        return Err(NimbusError::Validation("这个文件夹正在更新，请稍候".into()));
    };
    let state = app.state::<AppState>();
    let emit = |phase: &str,
                added: usize,
                removed: usize,
                visited_directories: usize,
                discovered_files: usize,
                message: Option<String>| {
        let _ = app.emit(
            "source-scan",
            ScanEvent {
                source_id,
                phase,
                background,
                added,
                removed,
                visited_directories,
                discovered_files,
                message,
            },
        );
    };
    emit("started", 0, 0, 0, 0, None);
    let store_before = Arc::clone(&state.store);
    let source_before = source_id.to_owned();
    let before = tokio::task::spawn_blocking(move || store_before.source_file_paths(&source_before).unwrap_or_default())
        .await
        .unwrap_or_default();

    let last_emit = Arc::new(parking_lot::Mutex::new(Instant::now()));
    let progress_app = app.clone();
    let progress_source_id = source_id.to_owned();
    let on_progress: Arc<dyn Fn(usize, usize) + Send + Sync> = Arc::new(move |visited_directories, discovered_files| {
        let mut last = last_emit.lock();
        if last.elapsed() < PROGRESS_INTERVAL {
            return;
        }
        *last = Instant::now();
        drop(last);
        let _ = progress_app.emit(
            "source-scan",
            ScanEvent {
                source_id: &progress_source_id,
                phase: "progress",
                background,
                added: 0,
                removed: 0,
                visited_directories,
                discovered_files,
                message: None,
            },
        );
    });

    match crate::commands::library::scan_source(&state, source_id, Arc::clone(&guard.cancel), on_progress).await {
        Ok(result) => {
            FAILED_AT.lock().remove(source_id);
            let store_after = Arc::clone(&state.store);
            let source_after = source_id.to_owned();
            let after = tokio::task::spawn_blocking(move || store_after.source_file_paths(&source_after).unwrap_or_default())
                .await
                .unwrap_or_default();
            let added = after.difference(&before).count();
            let removed = before.difference(&after).count();
            emit(
                "finished",
                added,
                removed,
                result.visited_directories,
                result.discovered_files,
                None,
            );
            Ok(result)
        }
        Err(error) => {
            if is_cancelled(&error) || guard.cancel.load(Ordering::Relaxed) {
                emit("cancelled", 0, 0, 0, 0, Some(SCAN_CANCELLED.into()));
                return Err(NimbusError::Validation(SCAN_CANCELLED.into()));
            }
            if background {
                FAILED_AT.lock().insert(source_id.to_owned(), now());
            }
            emit("failed", 0, 0, 0, 0, Some(error.to_string()));
            Err(error)
        }
    }
}

/// Rescan every source that is due, one at a time.
async fn scan_due(app: &AppHandle) {
    let state = app.state::<AppState>();
    let store = Arc::clone(&state.store);
    let Ok(due_sources) = tokio::task::spawn_blocking(move || -> Result<Vec<(MediaSource, String)>> {
        let sources = store.list_media_sources()?;
        let mut out = Vec::new();
        for source in sources {
            if let Ok(account) = store.get_account(&source.account_id) {
                out.push((source, account.account.provider));
            }
        }
        Ok(out)
    })
    .await
    .unwrap_or_else(|_| Ok(Vec::new())) else {
        return;
    };
    for (source, provider) in due_sources {
        let failed_at = FAILED_AT.lock().get(&source.id).copied();
        if is_due(&source, &provider, now(), failed_at) {
            if let Err(error) = scan(app, &source.id, true).await {
                if !is_cancelled(&error) {
                    eprintln!("Cove: background scan of {} failed: {error}", source.label);
                }
            }
        }
    }
}

/// Start keeping the library current: watch local folders and rescan due sources periodically.
pub fn start(app: AppHandle) {
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel::<String>();
    *CHANGED.lock() = Some(sender);
    let watch_app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            let app = watch_app.clone();
            let _ = tokio::task::spawn_blocking(move || rebuild_local_watchers(&app)).await;
            WATCH_WAKE.notified().await;
        }
    });

    // Local folders that changed: wait for the changes to settle (bounded by MAX_SETTLE), then rescan each once.
    let changed_app = app.clone();
    tauri::async_runtime::spawn(async move {
        while let Some(first) = receiver.recv().await {
            let mut pending = HashSet::from([first]);
            let started = Instant::now();
            loop {
                let remaining = MAX_SETTLE.saturating_sub(started.elapsed());
                if remaining.is_zero() {
                    break;
                }
                match tokio::time::timeout(SETTLE.min(remaining), receiver.recv()).await {
                    Ok(Some(source_id)) => {
                        pending.insert(source_id);
                    }
                    Ok(None) => return,
                    Err(_) => break,
                }
            }
            for source_id in pending {
                let _ = scan(&changed_app, &source_id, true).await;
            }
        }
    });

    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(STARTUP_DELAY).await;
        loop {
            scan_due(&app).await;
            watch_local_sources(&app);
            tokio::time::sleep(TICK).await;
        }
    });
}

/// Whether a changed path can affect the library: media, subtitles, documents, or a folder.
#[cfg(test)]
fn relevant(path: &Path) -> bool {
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    if name.starts_with('.') {
        return false;
    }
    match path.extension().and_then(|extension| extension.to_str()) {
        None => true,
        Some(_) => {
            crate::media_types::is_media(name) || crate::media_types::is_document(name)
        }
    }
}

/// Filter out metadata/access noise and generic folder modifications (which loop on Windows).
fn event_path_relevant(kind: &EventKind, path: &Path) -> bool {
    if matches!(
        kind,
        EventKind::Access(_) | EventKind::Modify(ModifyKind::Metadata(_)) | EventKind::Other
    ) {
        return false;
    }
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    if name.starts_with('.') {
        return false;
    }
    match path.extension().and_then(|extension| extension.to_str()) {
        Some(_) => {
            (crate::media_types::is_media(name) || crate::media_types::is_document(name))
                && matches!(
                    kind,
                    EventKind::Create(_)
                        | EventKind::Remove(_)
                        | EventKind::Modify(ModifyKind::Data(_) | ModifyKind::Name(_) | ModifyKind::Any)
                        | EventKind::Any
                )
        }
        None => matches!(
            kind,
            EventKind::Create(CreateKind::Folder | CreateKind::Any | CreateKind::File)
                | EventKind::Remove(RemoveKind::Folder | RemoveKind::Any | RemoveKind::File)
                | EventKind::Modify(ModifyKind::Name(_))
        ),
    }
}

#[cfg(test)]
fn event_relevant(event: &notify::Event) -> bool {
    event.paths.iter().any(|path| event_path_relevant(&event.kind, path))
}

/// Ask the background watcher task to reconcile local FSEvents watchers without blocking the caller.
pub(crate) fn watch_local_sources(_app: &AppHandle) {
    WATCH_WAKE.notify_one();
}

/// (Re)watch the folders of local sources; runs only on the background blocking task.
fn rebuild_local_watchers(app: &AppHandle) {
    let state = app.state::<AppState>();
    let Ok(sources) = state.store.list_media_sources() else {
        return;
    };
    let wanted: Vec<(PathBuf, String)> = sources
        .into_iter()
        .filter(|source| source.account_id == "local" && source.remote_root != "/")
        .map(|source| (crate::paths::native(&source.remote_root), source.id))
        .filter(|(root, _)| root.is_dir())
        .collect();
    if *WATCHED.lock() == wanted {
        return;
    }
    let mut watcher_slot = WATCHER.lock();
    *watcher_slot = None;
    if wanted.is_empty() {
        *WATCHED.lock() = Vec::new();
        return;
    }
    let roots = wanted.clone();
    let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let Ok(event) = event else {
            return;
        };
        let Some(sender) = CHANGED.lock().clone() else {
            return;
        };
        for path in event
            .paths
            .iter()
            .filter(|path| event_path_relevant(&event.kind, path))
        {
            for (root, source_id) in &roots {
                if path.starts_with(root) {
                    let _ = sender.send(source_id.clone());
                }
            }
        }
    });
    let Ok(mut watcher) = watcher else {
        *WATCHED.lock() = Vec::new();
        return;
    };
    let mut watched_ok = Vec::new();
    for (root, source_id) in &wanted {
        if let Err(error) = watcher.watch(root, RecursiveMode::Recursive) {
            eprintln!("Cove: cannot watch {}: {error}", root.display());
        } else {
            watched_ok.push((root.clone(), source_id.clone()));
        }
    }
    *WATCHED.lock() = watched_ok;
    *watcher_slot = Some(watcher);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(last_scan_at: Option<i64>) -> MediaSource {
        MediaSource {
            id: "s".into(),
            account_id: "a".into(),
            kind: "movie".into(),
            remote_root: "/影视".into(),
            label: "影视".into(),
            last_scan_at,
        }
    }

    #[test]
    fn cloud_folders_refresh_every_few_hours_and_local_ones_more_often() {
        let now = 1_000_000;
        assert!(is_due(&source(None), "baidu", now, None));
        assert!(!is_due(&source(Some(now - 60 * 60)), "baidu", now, None));
        assert!(is_due(&source(Some(now - CLOUD_INTERVAL)), "baidu", now, None));
        assert!(is_due(&source(Some(now - 31 * 60)), "local", now, None));
        assert!(!is_due(&source(Some(now - 10 * 60)), "local", now, None));
    }

    #[test]
    fn a_failed_folder_waits_and_the_whole_drive_is_never_scanned() {
        let now = 1_000_000;
        assert!(!is_due(&source(None), "baidu", now, Some(now - 10 * 60)));
        assert!(is_due(&source(None), "baidu", now, Some(now - RETRY_AFTER)));
        let mut root = source(None);
        root.remote_root = "/".into();
        assert!(!is_due(&root, "baidu", now, None));
    }

    #[test]
    fn only_library_files_and_folders_trigger_a_rescan() {
        assert!(relevant(std::path::Path::new("/Movies/New.Film.2024.mkv")));
        assert!(relevant(std::path::Path::new("/Movies/New Folder")));
        assert!(relevant(std::path::Path::new("/Books/a.pdf")));
        assert!(!relevant(std::path::Path::new("/Movies/.DS_Store")));
        assert!(!relevant(std::path::Path::new("/Movies/poster.jpg")));
        assert!(!relevant(std::path::Path::new("/Movies/film.mkv.part")));
    }

    #[test]
    fn one_scan_per_source_at_a_time() {
        let first = ScanGuard::acquire("busy").expect("free");
        assert!(ScanGuard::acquire("busy").is_none());
        assert!(ScanGuard::acquire("other").is_some());
        drop(first);
        assert!(ScanGuard::acquire("busy").is_some());
    }

    #[test]
    fn cancel_sets_active_scan_flag_and_ignores_idle_source() {
        assert!(!cancel("idle-source"));
        let guard = ScanGuard::acquire("active-source").expect("free");
        assert!(!guard.cancel.load(Ordering::Relaxed));
        assert!(cancel("active-source"));
        assert!(guard.cancel.load(Ordering::Relaxed));
        drop(guard);
        assert!(!cancel("active-source"));
    }

    #[test]
    fn event_filter_blocks_folder_metadata_and_generic_modifies() {
        use notify::{
            event::{AccessKind, DataChange, MetadataKind, RenameMode},
            Event,
        };
        let make = |kind: EventKind, path: &str| Event {
            kind,
            paths: vec![PathBuf::from(path)],
            attrs: Default::default(),
        };
        assert!(!event_relevant(&make(EventKind::Access(AccessKind::Any), "/Movies/a.mkv")));
        assert!(!event_relevant(&make(EventKind::Modify(ModifyKind::Metadata(MetadataKind::Any)), "/Movies/a.mkv")));
        assert!(!event_relevant(&make(EventKind::Modify(ModifyKind::Metadata(MetadataKind::Any)), "/Movies/Sub")));
        assert!(!event_relevant(&make(EventKind::Modify(ModifyKind::Any), "/Movies/Sub")));
        assert!(!event_relevant(&make(EventKind::Modify(ModifyKind::Data(DataChange::Any)), "/Movies/Sub")));
        assert!(event_relevant(&make(EventKind::Create(CreateKind::Folder), "/Movies/NewFolder")));
        assert!(event_relevant(&make(EventKind::Remove(RemoveKind::Folder), "/Movies/OldFolder")));
        assert!(event_relevant(&make(EventKind::Modify(ModifyKind::Name(RenameMode::Any)), "/Movies/Renamed")));
        assert!(event_relevant(&make(EventKind::Create(CreateKind::File), "/Movies/a.mkv")));
        assert!(event_relevant(&make(EventKind::Modify(ModifyKind::Data(DataChange::Content)), "/Movies/a.mkv")));
        assert!(!event_relevant(&make(EventKind::Create(CreateKind::File), "/Movies/poster.jpg")));
    }
}
