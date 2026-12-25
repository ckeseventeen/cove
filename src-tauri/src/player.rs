use parking_lot::Mutex;
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant},
};

use serde::Serialize;
use serde_json::{json, Value};
use tauri::WebviewWindow;

use crate::error::{NimbusError, Result};

#[cfg(target_os = "macos")]
#[path = "player_macos.rs"]
mod native;
#[cfg(windows)]
#[path = "player_windows.rs"]
mod native;
#[cfg(not(any(target_os = "macos", windows)))]
mod native {
    use std::{
        os::unix::net::UnixStream,
        path::{Path, PathBuf},
        time::Duration,
    };

    use tauri::WebviewWindow;

    use crate::error::{NimbusError, Result};

    pub type IpcStream = UnixStream;

    pub fn runtime_dir() -> PathBuf {
        let dir = std::env::temp_dir();
        if dir.as_os_str().len() < 72 {
            dir
        } else {
            PathBuf::from("/tmp")
        }
    }

    pub fn ipc_path() -> PathBuf {
        runtime_dir().join(format!("cove-mpv-{}.sock", std::process::id()))
    }

    pub fn ipc_connect(path: &Path) -> Result<IpcStream> {
        let stream = UnixStream::connect(path)
            .map_err(|_| NimbusError::Validation("播放器尚未启动".into()))?;
        stream.set_read_timeout(Some(Duration::from_secs(1)))?;
        stream.set_write_timeout(Some(Duration::from_secs(1)))?;
        Ok(stream)
    }

    pub fn window_handle(_window: &WebviewWindow) -> Result<usize> {
        Err(NimbusError::Validation("当前平台暂不支持内置视频播放".into()))
    }

    pub fn view_create(_window: usize) -> std::result::Result<usize, String> {
        Err("当前平台暂不支持内置视频播放".to_owned())
    }

    pub fn view_clear(_view: usize) {}
    pub fn view_set_hidden(_view: usize, _hidden: bool) {}
    pub fn view_set_controls_height(_view: usize, _height: f64) {}
    pub fn view_layout(_view: usize) {}

    pub fn create_player(_view: usize, _ipc: &Path, _log_path: &Path) -> Result<usize> {
        Err(NimbusError::Validation("当前平台暂不支持内置视频播放".into()))
    }

    pub fn destroy_player(_handle: usize, _view: Option<usize>) {}

    pub fn is_available() -> bool {
        false
    }

    pub fn sync_menu(_window: &WebviewWindow, _video: bool) {}

    pub fn is_floating() -> bool {
        false
    }

    pub fn set_floating(
        _parent: &WebviewWindow,
        _child: Option<&WebviewWindow>,
        _floating: bool,
        _aspect: f64,
    ) -> Result<bool> {
        Ok(false)
    }

    pub fn attach_controls_window(_parent: &WebviewWindow, _child: &WebviewWindow) -> Result<()> {
        Ok(())
    }

    pub fn detach_controls_window(_child: &WebviewWindow) -> Result<()> {
        Ok(())
    }
}

pub use native::{attach_controls_window, detach_controls_window, is_available, is_floating, set_floating, sync_menu};
#[cfg(windows)]
pub use native::{begin_window_drag, end_process, move_controls_window, show_owner_active, suppress_focus_handoff};
use native::{ipc_connect, runtime_dir, IpcStream};

/// mpv's settings on every system; each adds where it draws, its control channel and its log.
#[cfg(any(target_os = "macos", windows))]
const MPV_OPTIONS: &[(&str, &str)] = &[
    ("config", "no"),
    ("terminal", "no"),
    ("osc", "no"),
    ("idle", "yes"),
    ("keep-open", "yes"),
    ("hwdec", "auto-safe"),
    ("background-color", "#000000"),
    ("audio-display", "no"),
    ("keepaspect", "yes"),
    ("cache", "yes"),
    ("cache-on-disk", "yes"),
    ("cache-pause", "no"),
    ("demuxer-max-bytes", "512MiB"),
    ("demuxer-max-back-bytes", "128MiB"),
    // Cove finds subtitle files beside a video itself, for every kind of storage
    // (sidecar_subtitles.rs); mpv's own search only sees local files and picks its own track.
    ("sub-auto", "no"),
    // Embedded subtitles: Chinese first, then English.
    ("slang", "zh-CN,zh-Hans,chs,sc,chi,zho,zh,cht,zh-TW,zh-Hant,eng,en"),
];

/// What an open replaced by a newer one, or by a stop, fails with. It is not a playback
/// failure: the request that replaced it owns the windows, so callers stay quiet.
pub const OPEN_CANCELLED: &str = "已取消旧播放请求";

pub fn is_cancelled(error: &NimbusError) -> bool {
    matches!(error, NimbusError::Validation(message) if message == OPEN_CANCELLED)
}

fn cancelled() -> NimbusError {
    NimbusError::Validation(OPEN_CANCELLED.into())
}

#[derive(Debug, PartialEq)]
enum MediaWait {
    Ready,
    Failed,
    Cancelled,
    TimedOut,
}

#[derive(Clone)]
pub struct PlayerController {
    socket_path: PathBuf,
    ipc: Arc<Mutex<IpcClient>>,
    gate: Arc<tokio::sync::Mutex<()>>,
    generation: Arc<AtomicU64>,
    snapshot: Arc<Mutex<Option<PlayerStatus>>>,
    current_file_id: Arc<Mutex<Option<String>>>,
    native_handle: Arc<Mutex<Option<usize>>>,
    native_view: Arc<Mutex<Option<usize>>>,
    playlist: Arc<Mutex<Vec<crate::model::MediaFile>>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerTrack {
    pub id: i64,
    pub kind: String,
    pub title: String,
    pub language: String,
    pub selected: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerStatus {
    pub file_id: Option<String>,
    pub error: Option<String>,
    pub running: bool,
    pub paused: bool,
    pub eof_reached: bool,
    pub position: f64,
    pub duration: f64,
    pub speed: f64,
    pub volume: f64,
    pub sub_delay: f64,
    pub sub_scale: f64,
    pub tracks: Vec<PlayerTrack>,
}

impl PlayerController {
    pub fn new() -> Self {
        let socket_path = native::ipc_path();
        let ipc = Arc::new(Mutex::new(IpcClient::new(socket_path.clone())));
        Self {
            gate: Arc::new(tokio::sync::Mutex::new(())),
            generation: Arc::new(AtomicU64::new(0)),
            snapshot: Arc::new(Mutex::new(None)),
            socket_path,
            ipc,
            current_file_id: Arc::new(Mutex::new(None)),
            native_handle: Arc::new(Mutex::new(None)),
            native_view: Arc::new(Mutex::new(None)),
            playlist: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn set_playlist(&self, list: Vec<crate::model::MediaFile>) {
        *self.playlist.lock() = list;
    }

    pub fn playlist(&self) -> Vec<crate::model::MediaFile> {
        self.playlist.lock().clone()
    }

    /// A folder playlist only applies while one of its files plays; opening anything else drops it.
    pub fn keep_playlist_for(&self, file_id: &str) {
        let mut playlist = self.playlist.lock();
        if !playlist.iter().any(|file| file.id == file_id) {
            playlist.clear();
        }
    }

    async fn send_subtitle(&self, path: &str, title: Option<&str>) -> Result<()> {
        let command = json!(["sub-add", path, "select", title.unwrap_or("AI 字幕")]);
        let ipc = Arc::clone(&self.ipc);
        let path = path.to_owned();
        tokio::task::spawn_blocking(move || {
            let mut client = ipc.lock();
            // A regenerated file replaces its earlier track instead of being listed twice.
            let tracks = client.query("track-list").unwrap_or_default();
            for id in subtitle_tracks_from(&tracks, &path) {
                let _ = client.send(json!(["sub-remove", id]));
            }
            client.send(command)
        })
        .await
        .map_err(|error| NimbusError::Internal(error.to_string()))??;
        Ok(())
    }
    pub async fn add_subtitle_for_file(&self, file_id: &str, path: &str) -> Result<bool> {
        let _permit = self.gate.lock().await;
        if self.current_file_id().as_deref() != Some(file_id) {
            return Ok(false);
        }
        self.send_subtitle(path, Some("AI 字幕")).await?;
        Ok(true)
    }

    /// Hot-reload an already-mounted AI subtitle file in place via `sub-reload`, or attach
    /// and select it the first time, so streaming subtitle updates appear without flicker.
    pub async fn sync_subtitle_for_file(&self, file_id: &str, path: &str) -> Result<bool> {
        let _permit = self.gate.lock().await;
        if self.current_file_id().as_deref() != Some(file_id) {
            return Ok(false);
        }
        let ipc = Arc::clone(&self.ipc);
        let path = path.to_owned();
        tokio::task::spawn_blocking(move || -> Result<()> {
            let mut client = ipc.lock();
            let tracks = client.query("track-list").unwrap_or_default();
            let existing = subtitle_tracks_from(&tracks, &path);
            if let Some(&id) = existing.first() {
                if client.send(json!(["sub-reload", id])).is_ok() {
                    return Ok(());
                }
                for track_id in existing {
                    let _ = client.send(json!(["sub-remove", track_id]));
                }
            }
            client.send(json!(["sub-add", path, "select", "AI 字幕"]))
        })
        .await
        .map_err(|error| NimbusError::Internal(error.to_string()))??;
        Ok(true)
    }

    /// Atomically mount and select `new_path` as the AI subtitle track, then remove `old_path`.
    pub async fn replace_subtitle_path(
        &self,
        file_id: &str,
        old_path: &str,
        new_path: &str,
    ) -> Result<bool> {
        let _permit = self.gate.lock().await;
        if self.current_file_id().as_deref() != Some(file_id) {
            return Ok(false);
        }
        let ipc = Arc::clone(&self.ipc);
        let old_path = old_path.to_owned();
        let new_path = new_path.to_owned();
        tokio::task::spawn_blocking(move || -> Result<()> {
            let mut client = ipc.lock();
            let tracks = client.query("track-list").unwrap_or_default();
            for id in subtitle_tracks_from(&tracks, &new_path) {
                let _ = client.send(json!(["sub-remove", id]));
            }
            client.send(json!(["sub-add", &new_path, "select", "AI 字幕"]))?;
            if old_path != new_path {
                for id in subtitle_tracks_from(&tracks, &old_path) {
                    let _ = client.send(json!(["sub-remove", id]));
                }
            }
            Ok(())
        })
        .await
        .map_err(|error| NimbusError::Internal(error.to_string()))??;
        Ok(true)
    }

    /// Whether the currently playing video already has a subtitle track matching auto-AI needs
    /// (any Chinese/AI track when Chinese output is wanted, or any track for original mode).
    pub async fn has_subtitle_for_auto_ai(&self, file_id: &str, want_chinese: bool) -> bool {
        let _permit = self.gate.lock().await;
        if self.current_file_id().as_deref() != Some(file_id) {
            return true;
        }
        let ipc = Arc::clone(&self.ipc);
        tokio::task::spawn_blocking(move || {
            let mut client = ipc.lock();
            let tracks = client.query("track-list").unwrap_or_default();
            has_matching_subtitle(&tracks, want_chinese)
        })
        .await
        .unwrap_or(false)
    }

    pub async fn remove_subtitle_by_path(&self, file_id: &str, path: &str) -> Result<bool> {
        let _permit = self.gate.lock().await;
        if self.current_file_id().as_deref() != Some(file_id) {
            return Ok(false);
        }
        let ipc = Arc::clone(&self.ipc);
        let path = path.to_owned();
        let removed = tokio::task::spawn_blocking(move || -> bool {
            let mut client = ipc.lock();
            let tracks = client.query("track-list").unwrap_or_default();
            let mut removed = false;
            for id in subtitle_tracks_from(&tracks, &path) {
                if client.send(json!(["sub-remove", id])).is_ok() {
                    removed = true;
                }
            }
            removed
        })
        .await
        .map_err(|error| NimbusError::Internal(error.to_string()))?;
        Ok(removed)
    }

    /// Add subtitle files found beside the video: `(path, title, language)`, best first. The best one
    /// is turned on only when no subtitle is on yet, so an embedded or AI track the viewer has stays.
    pub async fn add_external_subtitles(&self, file_id: &str, tracks: &[(String, String, &'static str)]) -> Result<bool> {
        let _permit = self.gate.lock().await;
        if tracks.is_empty() || self.current_file_id().as_deref() != Some(file_id) {
            return Ok(false);
        }
        let ipc = Arc::clone(&self.ipc);
        let tracks = tracks.to_vec();
        tokio::task::spawn_blocking(move || -> Result<()> {
            let mut client = ipc.lock();
            let loaded = client.query("track-list").unwrap_or_default();
            for (path, title, language) in &tracks {
                if subtitle_tracks_from(&loaded, path).is_empty() {
                    client.send(json!(["sub-add", path, "auto", title, language]))?;
                }
            }
            let loaded = client.query("track-list").unwrap_or_default();
            if should_switch_to(&loaded, tracks[0].2) {
                if let Some(id) = subtitle_tracks_from(&loaded, &tracks[0].0).first() {
                    client.send(json!(["set_property", "sid", id]))?;
                }
            }
            Ok(())
        })
        .await
        .map_err(|error| NimbusError::Internal(error.to_string()))??;
        Ok(true)
    }

    pub fn cancel_pending_open(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn open(
        &self,
        window: WebviewWindow,
        file_id: String,
        url: String,
        title: String,
        start_position: f64,
        speed: f64,
        show_video: bool,
    ) -> Result<()> {
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let result = self
            .load(
                window,
                generation,
                file_id,
                url,
                title,
                start_position,
                speed,
                show_video,
            )
            .await;
        // Whatever failed after a newer open or a stop took over, this request was replaced.
        match result {
            Err(_) if generation != self.generation.load(Ordering::SeqCst) => Err(cancelled()),
            result => result,
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn load(
        &self,
        window: WebviewWindow,
        generation: u64,
        file_id: String,
        url: String,
        title: String,
        start_position: f64,
        speed: f64,
        show_video: bool,
    ) -> Result<()> {
        let _guard = self.gate.lock().await;
        if generation != self.generation.load(Ordering::SeqCst) {
            return Err(cancelled());
        }
        *self.current_file_id.lock() = None;
        *self.snapshot.lock() = None;
        let view = self.ensure_native_view(&window).await?;
        native::view_clear(view);
        self.set_view_visible(&window, show_video).await?;
        let socket = self.socket_path.clone();
        let ipc = Arc::clone(&self.ipc);
        let current_file_id = Arc::clone(&self.current_file_id);
        let native_handle = Arc::clone(&self.native_handle);
        let active_generation = Arc::clone(&self.generation);
        tokio::task::spawn_blocking(move || {
            let log_path = runtime_dir().join("cove-mpv.log");
            let _ = fs::write(
                &log_path,
                format!(
                    "Cove embedded libmpv opening {title}\nIPC: {}\nView: 0x{view:x}\n",
                    socket.display()
                ),
            );
            let mut handle_guard = native_handle.lock();
            if handle_guard.is_none() {
                ipc.lock().disconnect();
                let _ = fs::remove_file(&socket);
                let handle = native::create_player(view, &socket, &log_path)?;
                *handle_guard = Some(handle);
            }
            drop(handle_guard);
            wait_for_socket(&socket)?;
            ipc.lock().send(json!(["loadfile", &url, "replace"]))?;
            match wait_for_media(&socket, &url, &active_generation, generation) {
                MediaWait::Ready => {}
                MediaWait::Failed => {
                    let _ = ipc.lock().send(json!(["stop"]));
                    return Err(NimbusError::Validation(
                        "无法加载该媒体文件，请检查文件或网络后重试".into(),
                    ));
                }
                MediaWait::Cancelled => {
                    let _ = ipc.lock().send(json!(["stop"]));
                    return Err(cancelled());
                }
                MediaWait::TimedOut => {
                    let _ = ipc.lock().send(json!(["stop"]));
                    return Err(NimbusError::Validation(
                        "媒体连接超时，请检查网盘网络后重试".into(),
                    ));
                }
            }
            {
                let mut client = ipc.lock();
                client.send(json!(["set_property", "speed", speed.clamp(0.25, 4.0)]))?;
                if start_position > 1.0 {
                    client.send(json!(["seek", start_position, "absolute+exact"]))?;
                }
                client.send(json!(["set_property", "pause", false]))?;
                if generation != active_generation.load(Ordering::SeqCst) {
                    let _ = client.send(json!(["stop"]));
                    return Err(cancelled());
                }
            }
            *current_file_id.lock() = Some(file_id);
            Ok(())
        })
        .await
        .map_err(|error| NimbusError::Internal(format!("播放器任务失败：{error}")))?
    }

    async fn ensure_native_view(&self, window: &WebviewWindow) -> Result<usize> {
        if let Some(view) = *self.native_view.lock() {
            return Ok(view);
        }
        let native_window = native::window_handle(window)?;
        let (sender, receiver) = mpsc::sync_channel(1);
        window
            .run_on_main_thread(move || {
                let _ = sender.send(native::view_create(native_window));
            })
            .map_err(|error| NimbusError::Internal(format!("无法创建视频视图：{error}")))?;
        let view =
            tokio::task::spawn_blocking(move || receiver.recv_timeout(Duration::from_secs(3)))
                .await
                .map_err(|e| NimbusError::Internal(e.to_string()))?
                .map_err(|_| NimbusError::Internal("创建视频视图超时".into()))?
                .map_err(NimbusError::Internal)?;
        *self.native_view.lock() = Some(view);
        Ok(view)
    }

    pub async fn set_view_visible(&self, window: &WebviewWindow, visible: bool) -> Result<()> {
        let Some(view) = *self.native_view.lock() else {
            return Ok(());
        };
        window
            .run_on_main_thread(move || native::view_set_hidden(view, !visible))
            .map_err(|error| NimbusError::Internal(format!("无法更新视频视图：{error}")))
    }

    pub async fn set_controls_height(&self, window: &WebviewWindow, height: f64) -> Result<()> {
        let Some(view) = *self.native_view.lock() else {
            return Ok(());
        };
        window
            .run_on_main_thread(move || native::view_set_controls_height(view, height.clamp(0.0, 260.0)))
            .map_err(|error| NimbusError::Internal(format!("无法调整视频视图：{error}")))
    }

    /// Fit the video to its window again after the window changed size (Windows; macOS views
    /// follow their window by themselves).
    pub fn layout(&self, window: &tauri::Window) {
        if let Some(view) = *self.native_view.lock() {
            let _ = window.run_on_main_thread(move || native::view_layout(view));
        }
    }

    /// End libmpv before Cove quits; if it does not end within a few seconds, Cove ends at once.
    #[cfg(windows)]
    pub async fn shutdown(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        if let Some(mut client) = self.ipc.try_lock_for(Duration::from_millis(250)) {
            client.disconnect();
        }
        let Some(handle) = self.native_handle.lock().take() else {
            return;
        };
        let view = self.native_view.lock().take();
        let ended = tokio::time::timeout(
            Duration::from_secs(3),
            tokio::task::spawn_blocking(move || native::destroy_player(handle, view)),
        )
        .await;
        if !matches!(ended, Ok(Ok(()))) {
            native::end_process();
        }
    }

    /// Whether libmpv was started and is still running (Windows quits end it first).
    #[cfg(windows)]
    pub fn is_started(&self) -> bool {
        self.native_handle.lock().is_some()
    }

    /// Tear down libmpv and remove the IPC socket when the app exits so resources do not leak.
    pub fn cleanup(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        if let Some(mut client) = self.ipc.try_lock_for(Duration::from_millis(250)) {
            client.disconnect();
        }
        let handle = self.native_handle.lock().take();
        let view = self.native_view.lock().take();
        if let Some(handle) = handle {
            native::destroy_player(handle, view);
        }
        let _ = fs::remove_file(&self.socket_path);
    }

    pub fn current_file_id(&self) -> Option<String> {
        self.current_file_id.lock().clone()
    }

    pub async fn control(&self, action: String, value: Option<f64>) -> Result<()> {
        if action == "stop" {
            self.generation.fetch_add(1, Ordering::SeqCst);
        }
        let _guard = self.gate.lock().await;
        let is_stop = action == "stop";
        let command = match action.as_str() {
            "play_pause" => json!(["cycle", "pause"]),
            "play" => json!(["set_property", "pause", false]),
            "pause" => json!(["set_property", "pause", true]),
            "seek_absolute" => {
                json!(["seek", value.unwrap_or_default().max(0.0), "absolute+exact"])
            }
            "seek" => json!(["seek", value.unwrap_or_default(), "relative+exact"]),
            "speed" => json!([
                "set_property",
                "speed",
                value.unwrap_or(1.0).clamp(0.25, 4.0)
            ]),
            "volume" => json!([
                "set_property",
                "volume",
                value.unwrap_or(100.0).clamp(0.0, 100.0)
            ]),
            "fullscreen" => json!(["cycle", "fullscreen"]),
            "subtitle" => {
                if value.unwrap_or(-1.0) < 0.0 {
                    json!(["set_property", "sid", "no"])
                } else {
                    json!(["set_property", "sid", value.unwrap() as i64])
                }
            }
            "sub_delay" => json!([
                "set_property",
                "sub-delay",
                value.unwrap_or(0.0).clamp(-60.0, 60.0)
            ]),
            "sub_scale" => json!([
                "set_property",
                "sub-scale",
                value.unwrap_or(1.0).clamp(0.5, 2.5)
            ]),
            "audio" => json!(["set_property", "aid", value.unwrap_or(-1.0) as i64]),
            "stop" => json!(["stop"]),
            _ => return Err(NimbusError::Validation("不支持的播放器命令".into())),
        };
        let ipc = Arc::clone(&self.ipc);
        let result = tokio::task::spawn_blocking(move || ipc.lock().send(command))
            .await
            .map_err(|error| NimbusError::Internal(format!("播放器任务失败：{error}")))?;
        if is_stop && result.is_ok() {
            *self.current_file_id.lock() = None;
            *self.snapshot.lock() = None;
            if let Some(view) = *self.native_view.lock() {
                native::view_clear(view);
            }
        }
        result
    }

    pub fn cached_status(&self) -> PlayerStatus {
        self.snapshot.lock().clone().unwrap_or_else(empty_status)
    }

    /// The shape of the picture being shown (width / height), for the mini-player.
    pub async fn video_aspect(&self) -> Option<f64> {
        let _guard = self.gate.lock().await;
        let ipc = Arc::clone(&self.ipc);
        let aspect = tokio::task::spawn_blocking(move || ipc.lock().query("video-params/aspect"))
            .await
            .ok()?
            .ok()?;
        aspect.as_f64().filter(|value| value.is_finite() && *value > 0.0)
    }

    pub async fn status(&self) -> PlayerStatus {
        let _guard = self.gate.lock().await;
        let file_id = self.current_file_id();
        if file_id.is_none() {
            return empty_status();
        }
        let ipc = Arc::clone(&self.ipc);
        let result = tokio::task::spawn_blocking(move || ipc.lock().read_status()).await;
        let mut status = match result {
            Ok(Ok(status)) => status,
            result => {
                let mut status = self.cached_status();
                status.running = false;
                status.error = Some(match result {
                    Ok(Err(error)) => error.to_string(),
                    Err(error) => error.to_string(),
                    _ => unreachable!(),
                });
                status
            }
        };
        status.file_id = file_id;
        *self.snapshot.lock() = Some(status.clone());
        status
    }
}

struct IpcClient {
    path: PathBuf,
    reader: Option<BufReader<IpcStream>>,
    next_id: u64,
}

impl IpcClient {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            reader: None,
            next_id: 0,
        }
    }

    fn disconnect(&mut self) {
        self.reader = None;
    }

    fn ensure_connected(&mut self) -> Result<&mut BufReader<IpcStream>> {
        if self.reader.is_none() {
            let stream = connect(&self.path)?;
            self.reader = Some(BufReader::new(stream));
        }
        Ok(self.reader.as_mut().expect("connected reader"))
    }

    fn alloc_id(&mut self) -> u64 {
        self.next_id = self.next_id.wrapping_add(1);
        if self.next_id == 0 {
            self.next_id = 1;
        }
        self.next_id
    }

    fn send(&mut self, command: Value) -> Result<()> {
        self.request(command).map(|_| ())
    }

    fn query(&mut self, property: &str) -> Result<Value> {
        self.query_with_timeout(property, Duration::from_secs(3))
    }

    fn query_with_timeout(&mut self, property: &str, timeout: Duration) -> Result<Value> {
        self.request_with_timeout(json!(["get_property", property]), timeout)
    }

    fn request(&mut self, command: Value) -> Result<Value> {
        self.request_with_timeout(command, Duration::from_secs(3))
    }

    fn request_with_timeout(&mut self, command: Value, timeout: Duration) -> Result<Value> {
        for attempt in 0..2 {
            let reused = self.reader.is_some();
            let id = self.alloc_id();
            let line_out = format!("{}\n", json!({"command": command, "request_id": id}));
            let reader = self.ensure_connected()?;
            let write_res = reader
                .get_mut()
                .write_all(line_out.as_bytes())
                .and_then(|()| reader.get_mut().flush());
            if let Err(error) = write_res {
                self.disconnect();
                if attempt == 0 && reused {
                    continue;
                }
                return Err(error.into());
            }
            let deadline = Instant::now() + timeout;
            let mut saw_any_line = false;
            loop {
                let reader = self.reader.as_mut().expect("connected reader");
                let line = match read_reply_line(reader, deadline) {
                    Ok(Some(line)) => {
                        saw_any_line = true;
                        line
                    }
                    Ok(None) => {
                        self.disconnect();
                        return Err(NimbusError::Validation("播放器命令等待超时".into()));
                    }
                    Err(error) => {
                        self.disconnect();
                        if attempt == 0 && reused && !saw_any_line && is_disconnect_error(&error) {
                            break;
                        }
                        return Err(error);
                    }
                };
                let response: Value = serde_json::from_str(&line)?;
                if response.get("request_id").and_then(Value::as_u64) != Some(id) {
                    continue;
                }
                if response.get("error").and_then(Value::as_str) != Some("success") {
                    return Err(NimbusError::Validation(format!(
                        "播放器命令失败：{}",
                        response["error"]
                    )));
                }
                return Ok(response.get("data").cloned().unwrap_or(Value::Null));
            }
        }
        Err(NimbusError::Validation("播放器连接已关闭".into()))
    }

    fn read_status(&mut self) -> Result<PlayerStatus> {
        let properties = [
            "track-list",
            "pause",
            "eof-reached",
            "time-pos",
            "duration",
            "speed",
            "volume",
            "sub-delay",
            "sub-scale",
        ];
        let mut values = std::collections::HashMap::new();
        'attempt: for attempt in 0..2 {
            values.clear();
            let reused = self.reader.is_some();
            let mut id_to_prop = std::collections::HashMap::new();
            let mut batch = String::new();
            for property in &properties {
                let id = self.alloc_id();
                id_to_prop.insert(id, *property);
                batch.push_str(&format!(
                    "{}\n",
                    json!({"command":["get_property", property], "request_id": id})
                ));
            }
            let reader = self.ensure_connected()?;
            let write_res = reader
                .get_mut()
                .write_all(batch.as_bytes())
                .and_then(|()| reader.get_mut().flush());
            if let Err(error) = write_res {
                self.disconnect();
                if attempt == 0 && reused {
                    continue 'attempt;
                }
                return Err(error.into());
            }
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut saw_any_line = false;
            while values.len() < properties.len() {
                let reader = self.reader.as_mut().expect("connected reader");
                let line = match read_reply_line(reader, deadline) {
                    Ok(Some(line)) => {
                        saw_any_line = true;
                        line
                    }
                    Ok(None) => {
                        self.disconnect();
                        return Err(NimbusError::Validation("播放器状态等待超时".into()));
                    }
                    Err(error) => {
                        self.disconnect();
                        if attempt == 0 && reused && !saw_any_line && is_disconnect_error(&error) {
                            continue 'attempt;
                        }
                        return Err(error);
                    }
                };
                let value: Value = serde_json::from_str(&line)?;
                if let Some(prop) = value
                    .get("request_id")
                    .and_then(Value::as_u64)
                    .and_then(|id| id_to_prop.get(&id).copied())
                {
                    values.insert(prop, value.get("data").cloned().unwrap_or(Value::Null));
                }
            }
            break;
        }
        let get = |name: &str| values.get(name).cloned().unwrap_or(Value::Null);
        let tracks = get("track-list")
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|track| {
                let kind = track.get("type")?.as_str()?.to_owned();
                if !matches!(kind.as_str(), "audio" | "sub") {
                    return None;
                }
                Some(PlayerTrack {
                    id: track.get("id")?.as_i64()?,
                    kind,
                    title: track
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or("未命名轨道")
                        .to_owned(),
                    language: track
                        .get("lang")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned(),
                    selected: track
                        .get("selected")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                })
            })
            .collect();
        Ok(PlayerStatus {
            file_id: None,
            error: None,
            running: true,
            paused: get("pause").as_bool().unwrap_or(false),
            eof_reached: get("eof-reached").as_bool().unwrap_or(false),
            position: get("time-pos").as_f64().unwrap_or_default(),
            duration: get("duration").as_f64().unwrap_or_default(),
            speed: get("speed").as_f64().unwrap_or(1.0),
            volume: get("volume").as_f64().unwrap_or(100.0),
            sub_delay: get("sub-delay").as_f64().unwrap_or(0.0),
            sub_scale: get("sub-scale").as_f64().unwrap_or(1.0),
            tracks,
        })
    }
}

fn is_disconnect_error(error: &NimbusError) -> bool {
    matches!(error, NimbusError::Validation(message) if message == "播放器连接已关闭")
        || matches!(
            error,
            NimbusError::Io(io_err)
                if matches!(
                    io_err.kind(),
                    std::io::ErrorKind::BrokenPipe
                        | std::io::ErrorKind::ConnectionReset
                        | std::io::ErrorKind::ConnectionAborted
                        | std::io::ErrorKind::UnexpectedEof
                        | std::io::ErrorKind::NotConnected
                )
        )
}

fn wait_for_socket(path: &Path) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if ipc_connect(path).is_ok() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(50));
    }
    Err(NimbusError::Internal("libmpv 控制通道启动超时".into()))
}

fn wait_for_media(path: &Path, expected: &str, generation: &AtomicU64, current: u64) -> MediaWait {
    let started = Instant::now();
    let deadline = started + Duration::from_secs(75);
    let mut client = IpcClient::new(path.to_path_buf());
    let mut seen_active = false;
    while Instant::now() < deadline {
        if generation.load(Ordering::SeqCst) != current {
            return MediaWait::Cancelled;
        }
        let idle = client
            .query_with_timeout("idle-active", Duration::from_secs(1))
            .ok()
            .and_then(|v| v.as_bool());
        if idle == Some(false) {
            seen_active = true;
        }
        if generation.load(Ordering::SeqCst) != current {
            return MediaWait::Cancelled;
        }
        let current_path = client
            .query_with_timeout("path", Duration::from_secs(1))
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned));
        if generation.load(Ordering::SeqCst) != current {
            return MediaWait::Cancelled;
        }
        if current_path.as_deref() == Some(expected)
            && client
                .query_with_timeout("duration", Duration::from_secs(1))
                .ok()
                .and_then(|value| value.as_f64())
                .unwrap_or_default()
                > 0.0
        {
            return MediaWait::Ready;
        }
        if idle == Some(true)
            && (seen_active || started.elapsed() >= Duration::from_millis(500))
        {
            return MediaWait::Failed;
        }
        thread::sleep(Duration::from_millis(100));
    }
    MediaWait::TimedOut
}

fn connect(path: &Path) -> Result<IpcStream> {
    ipc_connect(path)
}

#[cfg(all(test, unix))]
fn send(path: &Path, command: Value) -> Result<()> {
    IpcClient::new(path.to_path_buf()).send(command)
}

#[cfg(all(test, unix))]
fn query(path: &Path, property: &str) -> Result<Value> {
    IpcClient::new(path.to_path_buf()).query(property)
}

#[cfg(all(test, unix))]
fn read_status(path: &Path) -> Result<PlayerStatus> {
    IpcClient::new(path.to_path_buf()).read_status()
}

/// One line from mpv, waiting until `deadline`. The socket's 1 s read timeout only
/// paces the wait; a slow reply (seeking in a buffering cloud stream) is not an error.
fn read_reply_line(
    reader: &mut BufReader<IpcStream>,
    deadline: Instant,
) -> Result<Option<String>> {
    let mut line = Vec::new();
    loop {
        if Instant::now() >= deadline {
            return Ok(None);
        }
        match reader.read_until(b'\n', &mut line) {
            Ok(0) => return Err(NimbusError::Validation("播放器连接已关闭".into())),
            Ok(_) if line.ends_with(b"\n") => {
                return Ok(Some(String::from_utf8_lossy(&line).into_owned()))
            }
            Ok(_) => continue,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) =>
            {
                continue
            }
            Err(error) => return Err(error.into()),
        }
    }
}
/// Whether a found subtitle in `language` should replace what is on: always when nothing is, and a
/// Chinese one over a track in another language. A Chinese track or an AI subtitle stays.
fn should_switch_to(tracks: &Value, language: &str) -> bool {
    let Some(current) = tracks
        .as_array()
        .into_iter()
        .flatten()
        .find(|track| track.get("type").and_then(Value::as_str) == Some("sub") && track.get("selected").and_then(Value::as_bool) == Some(true))
    else {
        return true;
    };
    if current.get("title").and_then(Value::as_str) == Some("AI 字幕") {
        return false;
    }
    let chinese = |code: &str| {
        let code = code.to_ascii_lowercase();
        ["chi", "zho", "zh", "chs", "cht", "sc", "tc"].iter().any(|prefix| code == *prefix || code.starts_with(&format!("{prefix}-")))
    };
    language == "chi" && !current.get("lang").and_then(Value::as_str).is_some_and(chinese)
}

/// Ids of the subtitle tracks already loaded from `file`, from mpv's `track-list`.
fn subtitle_tracks_from(tracks: &Value, file: &str) -> Vec<i64> {
    tracks
        .as_array()
        .into_iter()
        .flatten()
        .filter(|track| track.get("type").and_then(Value::as_str) == Some("sub"))
        .filter(|track| track.get("external-filename").and_then(Value::as_str) == Some(file))
        .filter_map(|track| track.get("id").and_then(Value::as_i64))
        .collect()
}

fn has_matching_subtitle(tracks: &Value, want_chinese: bool) -> bool {
    let subs = tracks
        .as_array()
        .into_iter()
        .flatten()
        .filter(|track| track.get("type").and_then(Value::as_str) == Some("sub"));
    if !want_chinese {
        return subs.into_iter().next().is_some();
    }
    let is_chinese_lang = |code: &str| {
        let code = code.to_ascii_lowercase();
        ["chi", "zho", "zh", "chs", "cht", "sc", "tc"]
            .iter()
            .any(|prefix| code == *prefix || code.starts_with(&format!("{prefix}-")))
    };
    let is_chinese_title = |title: &str| {
        let lower = title.to_ascii_lowercase();
        title.contains('中')
            || title.contains('简')
            || title.contains('繁')
            || title.contains("双语")
            || title.contains("AI 字幕")
            || lower.contains("chinese")
            || lower.contains("chs")
            || lower.contains("cht")
    };
    subs.into_iter().any(|track| {
        track
            .get("lang")
            .and_then(Value::as_str)
            .is_some_and(is_chinese_lang)
            || track
                .get("title")
                .and_then(Value::as_str)
                .is_some_and(is_chinese_title)
    })
}
fn empty_status() -> PlayerStatus {
    PlayerStatus {
        file_id: None,
        error: None,
        running: false,
        paused: false,
        eof_reached: false,
        position: 0.0,
        duration: 0.0,
        speed: 1.0,
        volume: 100.0,
        sub_delay: 0.0,
        sub_scale: 1.0,
        tracks: Vec::new(),
    }
}

// These talk to a stand-in mpv over a Unix socket.
#[cfg(all(test, unix))]
#[path = "tests/player.rs"]
mod tests;
