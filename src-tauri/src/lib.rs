// MinGW links its own default manifest beside Cove's (build.rs), and ld reports keeping Cove's
// as ".rsrc merge failure: multiple non-default manifests". Only that toolchain says it, and the
// library is linked only as its test binary.
#![cfg_attr(all(windows, target_env = "gnu", test), allow(linker_messages))]

mod ai_subtitles;
mod auto_scan;
mod commands;
mod config;
mod credentials;
mod direct;
mod documents;
mod error;
pub mod http_client;
mod local_storage;
pub mod media_types;
mod menu;
mod metadata;
mod model;
mod now_playing;
mod oauth;
mod offline;
mod opener;
mod paths;
mod player;
mod proxy;
mod sidecar_subtitles;
mod smb;
mod store;
mod sync;
mod ui_zoom;
mod webdav;

use std::{sync::Arc, time::Duration};

use error::{NimbusError, Result};
use credentials::{secret_delete, secret_set, SERVICE};
use model::{Account, AccountInput, AppStatus, CloudEntry, MediaFile, MediaSource, ScanResult};
use store::Store;
use tauri::{Emitter, Manager, State};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;
use zeroize::Zeroizing;

static METADATA_GATE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(6);

struct AppState {
    store: Arc<Store>,
    proxy: Arc<proxy::StreamProxy>,
    credentials: proxy::CredentialCache,
    player: player::PlayerController,
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let data_dir = std::env::var_os("NIMBUS_DATA_DIR")
                .map(std::path::PathBuf::from)
                .unwrap_or(app.path().app_data_dir()?);
            smb::init(&data_dir);
            offline::init(&data_dir);
            ai_subtitles::init(&data_dir);
            let store = Store::open(&data_dir.join("nimbus_media.db"))
                .map_err(|error| Box::<dyn std::error::Error>::from(error.to_string()))?;
            store
                .ensure_local_account()
                .map_err(|error| Box::<dyn std::error::Error>::from(error.to_string()))?;
            let store = Arc::new(store);
            let credentials = Arc::new(tokio::sync::RwLock::new(std::collections::HashMap::new()));
            let proxy = proxy::StreamProxy::start(Arc::clone(&store), Arc::clone(&credentials))
                .map_err(|error| Box::<dyn std::error::Error>::from(error.to_string()))?;
            app.manage(AppState {
                store,
                proxy: Arc::new(proxy),
                credentials,
                player: player::PlayerController::new(),
            });
            app.manage(ui_zoom::UiZoom::load(&data_dir));
            // The windows are made only now, once the state their pages ask for is in place
            // (`"create": false` in tauri.conf.json): made with the app, a page that loads fast,
            // as an installed build's does, calls `app_status` before setup has run and shows an
            // empty library.
            for window in app.config().app.windows.clone() {
                tauri::WebviewWindowBuilder::from_config(app.handle(), &window)?.build()?;
            }
            ui_zoom::apply(app.handle());
            #[cfg(target_os = "macos")]
            {
                let menu = menu::build(app.handle())?;
                app.set_menu(menu)?;
                app.on_menu_event(|app, event| menu::handle(app, event.id().as_ref()));
            }
            now_playing::install(app.handle().clone());
            documents::install(app.handle().clone());
            auto_scan::start(app.handle().clone());
            offline::start(app.handle().clone());
            sync::start(app.handle().clone());
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let mut interval = tokio::time::interval(Duration::from_millis(500));
                let mut last_save = std::time::Instant::now();
                loop {
                    interval.tick().await;
                    let state = handle.state::<AppState>();
                    if state.player.current_file_id().is_none() {
                        now_playing::sync(&state.player.cached_status(), |_| Default::default());
                        continue;
                    }
                    let status = state.player.status().await;
                    if let Some(id) = &status.file_id {
                        state.proxy.renew(id).await;
                    }
                    now_playing::sync(&status, |id| describe_file(&state.store, id));
                    let _ = handle.emit("nimbus-player-state", &status);
                    if last_save.elapsed() >= Duration::from_secs(30) {
                        if let Some(id) = status.file_id.clone().filter(|_| status.duration > 0.0) {
                            let store = Arc::clone(&state.store);
                            let (position, duration, speed) = (status.position, status.duration, status.speed);
                            drop(tokio::task::spawn_blocking(move || {
                                let _ = store.save_playback_progress(&id, position, duration, speed);
                            }));
                        }
                        last_save = std::time::Instant::now();
                    }
                }
            });
            // Developer self-test: play a local file through the normal playback path.
            if let Ok(test_media) = std::env::var("NIMBUS_TEST_MEDIA") {
                let app_handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(1500)).await;
                    if let Err(error) = run_self_test(&app_handle, &test_media).await {
                        eprintln!("Cove player self-test failed: {error}");
                    }
                });
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::library::app_status,
            commands::library::playback_recent,
            commands::library::metadata_cached_movies,
            commands::library::metadata_cache_clear,
            commands::library::service_settings_get,
            commands::library::service_settings_save,
            commands::library::sync_status,
            commands::library::sync_configure,
            commands::library::sync_now,
            commands::library::music_metadata_cached,
            commands::library::music_smart_lists,
            commands::library::offline_download,
            commands::library::offline_cancel,
            commands::library::offline_remove,
            commands::library::offline_list,
            commands::accounts::account_list,
            commands::accounts::account_add,
            commands::accounts::account_remove,
            commands::accounts::baidu_oauth_connect,
            commands::accounts::baidu_oauth_cancel,
            commands::accounts::oauth_available,
            commands::accounts::oauth_connect,
            commands::accounts::account_update_credentials,
            commands::accounts::account_browse,
            commands::accounts::account_scan,
            commands::library::media_file_list,
            commands::library::media_source_list,
            commands::library::media_source_add,
            commands::library::media_source_remove,
            commands::library::media_source_scan,
            commands::library::media_source_scan_cancel,
            commands::playback::player_stream_url,
            commands::playback::player_open_native,
            commands::playback::player_control,
            commands::playback::playback_mark,
            commands::playback::player_set_playlist,
            commands::playback::player_status,
            commands::playback::player_current_file,
            commands::playback::player_playlist,
            ai_subtitles::ai_subtitles_cached,
            ai_subtitles::ai_subtitles_generate,
            ai_subtitles::ai_subtitles_cancel,
            ai_subtitles::ai_subtitles_delete,
            ai_subtitles::ai_subtitles_status,
            ai_subtitles::ai_subtitle_settings_get,
            ai_subtitles::ai_subtitle_settings_save,
            opener::open_external_url,
            commands::metadata::music_metadata,
            commands::metadata::movie_metadata,
            commands::transfers::entry_copy,
            commands::transfers::folder_create,
            commands::storage::storage_play_file,
            commands::storage::open_native_path,
            commands::storage::reveal_native_path,
            commands::storage::read_text_preview,
            now_playing::now_playing_info,
            documents::document_open,
            documents::document_open_file,
            documents::document_progress_list,
            documents::document_page_changed,
            commands::library::playlist_list,
            commands::library::playlist_create,
            commands::library::playlist_rename,
            commands::library::playlist_delete,
            commands::library::playlist_set_items,
            menu::menu_shortcut,
            ui_zoom::ui_zoom_get,
            ui_zoom::ui_zoom_set
        ])
        .on_window_event(|window, event| {
            if window.label() == "main"
                && matches!(
                    event,
                    tauri::WindowEvent::Moved(_) | tauri::WindowEvent::Resized(_)
                )
            {
                let resized = matches!(event, tauri::WindowEvent::Resized(_));
                if resized {
                    window.app_handle().state::<AppState>().player.layout(window);
                    // Entering or leaving full screen is a resize.
                    if let Some(main) = window.app_handle().get_webview_window("main") {
                        player::sync_menu(&main, video_ui_visible(window.app_handle()));
                    }
                }
                // On macOS, addChildWindow keeps the controls anchored during window drags.
                if resized || cfg!(not(target_os = "macos")) {
                    if let Some(controls) = window.app_handle().get_webview_window("player-controls") {
                        if controls.is_visible().unwrap_or(false) {
                            if let Some(main) = window.app_handle().get_webview_window("main") {
                                #[cfg(windows)]
                                {
                                    if resized {
                                        let _ = player::attach_controls_window(&main, &controls);
                                    } else {
                                        let _ = player::move_controls_window(&main, &controls);
                                    }
                                }
                                #[cfg(not(windows))]
                                {
                                    let _ = player::attach_controls_window(&main, &controls);
                                }
                            }
                        }
                    }
                }
            }
            // On Windows the video controls are a window of their own over the library window;
            // whatever activates the library window (full screen, Alt+Tab, the taskbar) gives the
            // keyboard to the library page under the video, so hand it on to the controls.
            #[cfg(windows)]
            if window.label() == "main"
                && matches!(event, tauri::WindowEvent::Focused(true))
                && video_ui_visible(window.app_handle())
                && !player::suppress_focus_handoff()
            {
                if let Some(controls) = window.app_handle().get_webview_window("player-controls") {
                    let _ = controls.set_focus();
                }
            }
            // The library window's title bar looks active while its video controls are.
            #[cfg(windows)]
            if let (true, tauri::WindowEvent::Focused(focused)) = (window.label() == "player-controls", event) {
                if let Some(main) = window.app_handle().get_webview_window("main") {
                    player::show_owner_active(&main, *focused);
                }
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.label() != "main" {
                    return;
                }
                api.prevent_close();
                let app_handle = window.app_handle().clone();
                // A Windows app ends when its window closes; there is no Dock to bring it back.
                // Closing a video still only leaves the video, as on macOS.
                if cfg!(not(target_os = "macos")) {
                    tauri::async_runtime::spawn(async move {
                        if video_ui_visible(&app_handle) {
                            stop_playback(&app_handle).await;
                        } else {
                            quit(&app_handle).await;
                        }
                    });
                    return;
                }
                tauri::async_runtime::spawn(async move {
                    let state = app_handle.state::<AppState>();
                    let current = state
                        .player
                        .current_file_id()
                        .and_then(|id| state.store.get_media_file(&id).ok());
                    let playing_video = current
                        .as_ref()
                        .is_some_and(|file| file.media_kind.as_deref() != Some("music"));
                    // A video still loading has no current file yet, but its controls are up.
                    if playing_video || video_ui_visible(&app_handle) {
                        // Like closing a QuickTime document: leave the video, keep the library.
                        stop_playback(&app_handle).await;
                        return;
                    }
                    if current.is_none() {
                        state.player.cancel_pending_open();
                    }
                    if let Some(webview) = app_handle.get_webview_window("main") {
                        // Like Music: the window goes away, the song keeps playing.
                        let _ = webview.hide();
                    }
                });
            }
        })
        .build(tauri::generate_context!())
        .expect("failed to build Cove")
        .run(|app_handle, event| match event {
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen { .. } => show_main_window(app_handle),
            tauri::RunEvent::Exit => {
                let state = app_handle.state::<AppState>();
                save_current_progress(&state);
                // Quitting some other way (signing out of Windows) left libmpv running;
                // calling destroy_player on the main thread or letting DLL unload run can hang.
                #[cfg(windows)]
                if state.player.is_started() {
                    player::end_process();
                }
                state.player.cleanup();
            }
            _ => {}
        });
}

/// Quit Cove (Windows: closing the library window or 文件 › 退出): stop playback, saving its
/// progress, and end libmpv before the process exits.
pub(crate) async fn quit(app_handle: &tauri::AppHandle) {
    let _ = tokio::time::timeout(Duration::from_secs(2), stop_playback(app_handle)).await;
    #[cfg(windows)]
    app_handle.state::<AppState>().player.shutdown().await;
    app_handle.exit(0);
}

pub(crate) fn show_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

async fn run_self_test(app_handle: &tauri::AppHandle, path: &str) -> Result<()> {
    let window = app_handle
        .get_webview_window("main")
        .ok_or_else(|| NimbusError::Internal("main window is unavailable".into()))?;
    let name = std::path::Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("self-test")
        .to_owned();
    let extension = name.rsplit_once('.').map(|(_, ext)| ext.to_ascii_lowercase()).unwrap_or_default();
    let kind = if media_types::AUDIO_EXTENSIONS.contains(&extension.as_str()) {
        "music"
    } else {
        "movie"
    };
    let stored_path = paths::portable(std::path::Path::new(path));
    let size = std::fs::metadata(path).map(|metadata| metadata.len()).unwrap_or(0);
    let state = app_handle.state::<AppState>();
    if media_types::is_document(&name) {
        let progress = documents::document_open(
            "local".into(),
            stored_path.clone(),
            None,
            name,
            Some(size),
            app_handle.clone(),
            state.clone(),
        )
        .await?;
        eprintln!("Cove reader self-test: page={} of {}", progress.page, progress.page_count);
        return Ok(());
    }
    let file_id = state
        .store
        .ensure_media_file("local", &stored_path, Some(&stored_path), &name, kind, size)?;
    commands::playback::player_open_native(file_id, Some(true), window.clone(), state.clone()).await?;
    let snapshot = state.player.status().await;
    eprintln!(
        "Cove player self-test: kind={kind}, running={}, duration={}",
        snapshot.running, snapshot.duration
    );
    // NIMBUS_TEST_ACTIONS="float,wait,unfloat": player actions to try, two seconds apart.
    for action in std::env::var("NIMBUS_TEST_ACTIONS").unwrap_or_default().split(',').map(str::trim).filter(|action| !action.is_empty()) {
        tokio::time::sleep(Duration::from_secs(2)).await;
        if action == "wait" {
            continue;
        }
        let result = commands::playback::player_control(action.to_owned(), None, window.clone(), state.clone()).await;
        eprintln!("Cove self-test action {action}: {result:?}");
    }
    Ok(())
}

fn describe_file(store: &Store, file_id: &str) -> (String, bool) {
    match store.get_media_file(file_id) {
        Ok(file) => {
            let title = file
                .display_name
                .rsplit_once('.')
                .map(|(stem, _)| stem.to_owned())
                .unwrap_or(file.display_name);
            (title, file.media_kind.as_deref() != Some("music"))
        }
        Err(_) => ("Cove".into(), false),
    }
}

fn save_current_progress(state: &AppState) {
    let snapshot = state.player.cached_status();
    if let Some(id) = snapshot.file_id.filter(|_| snapshot.duration > 0.0) {
        let _ = state.store.save_playback_progress(
            &id,
            snapshot.position,
            snapshot.duration,
            snapshot.speed,
        );
    }
}

/// The video controls are showing: a video is playing, or one is still loading.
pub(crate) fn video_ui_visible(app_handle: &tauri::AppHandle) -> bool {
    app_handle
        .get_webview_window("player-controls")
        .and_then(|controls| controls.is_visible().ok())
        .unwrap_or(false)
}

/// Stop playback, save progress and return the window to the library.
pub(crate) async fn stop_playback(app_handle: &tauri::AppHandle) {
    let state = app_handle.state::<AppState>();
    let player = state.player.clone();
    player.cancel_pending_open();
    save_current_progress(&state);
    let _ = tokio::time::timeout(
        Duration::from_millis(1500),
        player.control("stop".into(), None),
    )
    .await;
    state.proxy.revoke_all().await;
    show_library(app_handle, true).await;
}

/// Tell both windows nothing is playing, hide the video and give the window back to the
/// library. Full screen is left only when it belonged to a video, not to the library.
/// Without `focus`, the library only takes the keyboard back from the video controls,
/// so a failure in the background does not pull Cove to the front.
pub(crate) async fn show_library(app_handle: &tauri::AppHandle, focus: bool) {
    let state = app_handle.state::<AppState>();
    let player = state.player.clone();
    let video_ui = video_ui_visible(app_handle);
    let controls_focused = app_handle
        .get_webview_window("player-controls")
        .and_then(|controls| controls.is_focused().ok())
        .unwrap_or(false);
    let _ = app_handle.emit("nimbus-player-state", player.cached_status());
    let _ = app_handle.emit("nimbus-player-stopped", ());
    if let Some(webview) = app_handle.get_webview_window("main") {
        // The library never stays in the mini-player's small window.
        if player::is_floating() {
            let controls = app_handle.get_webview_window("player-controls");
            let _ = player::set_floating(&webview, controls.as_ref(), false, 0.0);
            let _ = app_handle.emit("player-floating", false);
        }
        let _ = player.set_view_visible(&webview, false).await;
        if video_ui {
            let _ = webview.set_fullscreen(false);
        }
        player::sync_menu(&webview, false);
        if focus || controls_focused {
            let _ = webview.set_focus();
        }
    }
    if let Some(controls) = app_handle.get_webview_window("player-controls") {
        let _ = controls.hide();
        let _ = player::detach_controls_window(&controls);
    }
}
