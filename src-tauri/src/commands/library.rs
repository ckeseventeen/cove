use super::super::*;
use super::accounts::account_token;

#[tauri::command]
pub(crate) async fn playback_recent(
    state: State<'_, AppState>,
) -> Result<Vec<serde_json::Value>> {
    let store = Arc::clone(&state.store);
    tokio::task::spawn_blocking(move || store.recent_playback())
        .await
        .map_err(|error| NimbusError::Internal(error.to_string()))?
}
#[tauri::command]
pub(crate) async fn metadata_cached_movies(
    state: State<'_, AppState>,
) -> Result<std::collections::HashMap<String, serde_json::Value>> {
    let store = Arc::clone(&state.store);
    tokio::task::spawn_blocking(move || super::metadata::launch_movies(&store))
        .await
        .map_err(|error| NimbusError::Internal(error.to_string()))?
}
/// Song details already looked up (title, artist, album, artwork), without lyrics, for the
/// artist and album views.
#[tauri::command]
pub(crate) async fn music_metadata_cached(
    state: State<'_, AppState>,
) -> Result<std::collections::HashMap<String, serde_json::Value>> {
    let store = Arc::clone(&state.store);
    tokio::task::spawn_blocking(move || {
        Ok(store
            .cached_payloads("music")?
            .into_iter()
            .filter_map(|(file_id, payload)| {
                let metadata: crate::metadata::MusicMetadata =
                    serde_json::from_str(&payload).ok()?;
                Some((
                    file_id,
                    serde_json::json!({
                        "title": metadata.title,
                        "artist": metadata.artist,
                        "album": metadata.album,
                        "artworkUrl": metadata.artwork_url,
                    }),
                ))
            })
            .collect())
    })
    .await
    .map_err(|error| NimbusError::Internal(error.to_string()))?
}

/// 最近添加 / 最常播放 / 最近播放, as lists of song ids in order.
#[tauri::command]
pub(crate) async fn music_smart_lists(state: State<'_, AppState>) -> Result<serde_json::Value> {
    let store = Arc::clone(&state.store);
    tokio::task::spawn_blocking(move || {
        let (added, most, recent) = store.smart_music_lists()?;
        Ok(serde_json::json!({ "recentlyAdded": added, "mostPlayed": most, "recentlyPlayed": recent }))
    })
    .await
    .map_err(|error| NimbusError::Internal(error.to_string()))?
}

fn cloud_files(state: &AppState, file_ids: &[String]) -> Vec<MediaFile> {
    file_ids
        .iter()
        .filter_map(|id| state.store.get_media_file(id).ok())
        .filter(|file| {
            state
                .store
                .get_account(&file.account_id)
                .is_ok_and(|account| !matches!(account.account.provider.as_str(), "local" | "smb"))
        })
        .collect()
}

/// Download videos from the cloud to watch without streaming; returns how many were queued.
#[tauri::command]
pub(crate) async fn offline_download(
    file_ids: Vec<String>,
    app: tauri::AppHandle,
) -> Result<usize> {
    tokio::task::spawn_blocking(move || {
        let state = app.state::<AppState>();
        crate::offline::enqueue(&app, cloud_files(&state, &file_ids))
    })
    .await
    .map_err(|error| NimbusError::Internal(error.to_string()))
}

#[tauri::command]
pub(crate) async fn offline_cancel(file_ids: Vec<String>, app: tauri::AppHandle) -> Result<()> {
    tokio::task::spawn_blocking(move || {
        crate::offline::cancel(&app, &file_ids);
    })
    .await
    .map_err(|error| NimbusError::Internal(error.to_string()))
}

#[tauri::command]
pub(crate) async fn offline_remove(file_ids: Vec<String>, app: tauri::AppHandle) -> Result<()> {
    tokio::task::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let files: Vec<MediaFile> = file_ids
            .iter()
            .filter_map(|id| state.store.get_media_file(id).ok())
            .collect();
        crate::offline::remove(&app, &files);
    })
    .await
    .map_err(|error| NimbusError::Internal(error.to_string()))
}

#[tauri::command]
pub(crate) async fn offline_list(app: tauri::AppHandle) -> Result<Vec<crate::offline::Progress>> {
    tokio::task::spawn_blocking(move || crate::offline::list(&app.state::<AppState>()))
        .await
        .map_err(|error| NimbusError::Internal(error.to_string()))
}

#[tauri::command]
pub(crate) async fn metadata_cache_clear(state: State<'_, AppState>) -> Result<()> {
    let store = Arc::clone(&state.store);
    tokio::task::spawn_blocking(move || store.clear_metadata())
        .await
        .map_err(|error| NimbusError::Internal(error.to_string()))?
}

#[tauri::command]
pub(crate) async fn app_status(state: State<'_, AppState>) -> Result<AppStatus> {
    let store = Arc::clone(&state.store);
    let (account_count, baidu_configured, tmdb_configured) =
        tokio::task::spawn_blocking(move || -> Result<_> {
            Ok((
                store.list_accounts()?.len(),
                config::BaiduConfig::load().is_ok(),
                config::TmdbConfig::load().is_ok(),
            ))
        })
        .await
        .map_err(|e| NimbusError::Internal(e.to_string()))??;
    Ok(AppStatus {
        platform: if cfg!(windows) { "Windows" } else { "macOS" }.into(),
        database_ready: true,
        account_count,
        baidu_configured,
        tmdb_configured,
        mpv_available: player::is_available(),
    })
}

/// What 设置 › 服务 has saved; secrets are only reported as saved, never sent back.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ServiceSettings {
    baidu_app_key: String,
    baidu_secret_key_saved: bool,
    baidu_redirect_uri: String,
    default_baidu_redirect_uri: &'static str,
    tmdb_token_saved: bool,
    google_client_id: String,
    google_client_secret_saved: bool,
    onedrive_client_id: String,
}

#[tauri::command]
pub(crate) async fn service_settings_get() -> Result<ServiceSettings> {
    tokio::task::spawn_blocking(|| ServiceSettings {
        baidu_app_key: config::saved("NIMBUS_BAIDU_APP_KEY").unwrap_or_default(),
        baidu_secret_key_saved: config::saved("NIMBUS_BAIDU_SECRET_KEY").is_some(),
        baidu_redirect_uri: config::saved("NIMBUS_BAIDU_REDIRECT_URI").unwrap_or_default(),
        default_baidu_redirect_uri: config::DEFAULT_BAIDU_REDIRECT_URI,
        tmdb_token_saved: config::saved("NIMBUS_TMDB_READ_ACCESS_TOKEN").is_some(),
        google_client_id: config::saved("NIMBUS_GOOGLE_CLIENT_ID").unwrap_or_default(),
        google_client_secret_saved: config::saved("NIMBUS_GOOGLE_CLIENT_SECRET").is_some(),
        onedrive_client_id: config::saved("NIMBUS_ONEDRIVE_CLIENT_ID").unwrap_or_default(),
    })
    .await
    .map_err(|e| NimbusError::Internal(e.to_string()))
}

/// Saves settings by their NIMBUS_* names; an empty value removes the saved one, and a name left
/// out keeps what is saved.
#[tauri::command]
pub(crate) async fn service_settings_save(values: std::collections::HashMap<String, String>) -> Result<()> {
    if let Some(uri) = values.get("NIMBUS_BAIDU_REDIRECT_URI").filter(|uri| !uri.trim().is_empty()) {
        let redirect = url::Url::parse(uri.trim()).map_err(|_| NimbusError::Validation("百度回调地址不是有效的网址".into()))?;
        if redirect.scheme() != "http"
            || !matches!(redirect.host_str(), Some("127.0.0.1" | "localhost"))
            || redirect.port().is_none()
        {
            return Err(NimbusError::Validation(
                "百度回调地址必须是带端口的本机 HTTP 地址，例如 http://127.0.0.1:53682/oauth/baidu/callback".into(),
            ));
        }
    }
    tokio::task::spawn_blocking(move || config::save(values))
        .await
        .map_err(|e| NimbusError::Internal(e.to_string()))?
}

#[tauri::command]
pub(crate) async fn sync_status(app: tauri::AppHandle) -> Result<crate::sync::SyncStatus> {
    tokio::task::spawn_blocking(move || crate::sync::status(&app.state::<AppState>()))
        .await
        .map_err(|error| NimbusError::Internal(error.to_string()))?
}

/// Turns sync between computers on (`account_id` and a folder on it) or off (no account).
#[tauri::command]
pub(crate) async fn sync_configure(
    account_id: Option<String>,
    folder: String,
    device_name: String,
    app: tauri::AppHandle,
) -> Result<crate::sync::SyncStatus> {
    tokio::task::spawn_blocking(move || {
        let state = app.state::<AppState>();
        crate::sync::configure(&state, account_id, folder, device_name)?;
        crate::sync::status(&state)
    })
    .await
    .map_err(|error| NimbusError::Internal(error.to_string()))?
}

#[tauri::command]
pub(crate) async fn sync_now(app: tauri::AppHandle) -> Result<crate::sync::SyncStatus> {
    crate::sync::run(&app).await?;
    tokio::task::spawn_blocking(move || crate::sync::status(&app.state::<AppState>()))
        .await
        .map_err(|error| NimbusError::Internal(error.to_string()))?
}

#[tauri::command]
pub(crate) async fn media_file_list(state: State<'_, AppState>) -> Result<Vec<MediaFile>> {
    let store = Arc::clone(&state.store);
    tokio::task::spawn_blocking(move || store.list_media_files())
        .await
        .map_err(|error| NimbusError::Internal(error.to_string()))?
}

#[tauri::command]
pub(crate) async fn media_source_list(state: State<'_, AppState>) -> Result<Vec<MediaSource>> {
    let store = Arc::clone(&state.store);
    tokio::task::spawn_blocking(move || store.list_media_sources())
        .await
        .map_err(|error| NimbusError::Internal(error.to_string()))?
}

#[tauri::command]
pub(crate) async fn media_source_add(
    account_id: String,
    kind: String,
    remote_root: String,
    label: String,
    state: State<'_, AppState>,
    app: tauri::AppHandle,
) -> Result<MediaSource> {
    if !matches!(kind.as_str(), "movie" | "music" | "document" | "course") {
        return Err(NimbusError::Validation("媒体类型只能是影视、音乐、文档或课程".into()));
    }
    // "/电影/" and "/电影" are one folder; keep one spelling so it can only be added once.
    let remote_root = match remote_root.trim().trim_end_matches('/') {
        "" => "/".to_owned(),
        root => root.to_owned(),
    };
    if remote_root == "/" {
        return Err(NimbusError::Validation(
            "不能把整个网盘设为媒体库，请选择具体文件夹".into(),
        ));
    }
    let store = Arc::clone(&state.store);
    let source = tokio::task::spawn_blocking(move || -> Result<MediaSource> {
        store.get_account(&account_id)?;
        let source = MediaSource {
            id: Uuid::new_v4().to_string(),
            account_id,
            kind,
            remote_root,
            label: label.trim().to_owned(),
            last_scan_at: None,
        };
        store.insert_media_source(&source)?;
        Ok(source)
    })
    .await
    .map_err(|error| NimbusError::Internal(error.to_string()))??;
    crate::auto_scan::watch_local_sources(&app);
    Ok(source)
}

#[tauri::command]
pub(crate) async fn media_source_remove(
    source_id: String,
    state: State<'_, AppState>,
    app: tauri::AppHandle,
) -> Result<()> {
    let store = Arc::clone(&state.store);
    tokio::task::spawn_blocking(move || store.delete_media_source(&source_id))
        .await
        .map_err(|error| NimbusError::Internal(error.to_string()))??;
    crate::auto_scan::watch_local_sources(&app);
    Ok(())
}

#[tauri::command]
pub(crate) async fn media_source_scan(
    source_id: String,
    app: tauri::AppHandle,
) -> Result<ScanResult> {
    crate::auto_scan::scan(&app, &source_id, false).await
}

#[tauri::command]
pub(crate) async fn media_source_scan_cancel(source_id: String) -> bool {
    crate::auto_scan::cancel(&source_id)
}

/// Read a source's folder again and reconcile the library with it.
pub(crate) async fn scan_source(
    state: &AppState,
    source_id: &str,
    cancel: Arc<std::sync::atomic::AtomicBool>,
    on_progress: Arc<dyn Fn(usize, usize) + Send + Sync>,
) -> Result<ScanResult> {
    let store_lookup = Arc::clone(&state.store);
    let source_id_owned = source_id.to_owned();
    let (source, stored) = tokio::task::spawn_blocking(move || -> Result<_> {
        let source = store_lookup.get_media_source(&source_id_owned)?;
        if source.remote_root == "/" {
            return Err(NimbusError::Validation(
                "为避免遍历整个网盘，根目录不能扫描。请移除这个来源，再选择具体的影视或音乐文件夹。"
                    .into(),
            ));
        }
        let stored = store_lookup.get_account(&source.account_id)?;
        Ok((source, stored))
    })
    .await
    .map_err(|error| NimbusError::Internal(format!("读取媒体来源失败：{error}")))??;

    let cancelled = || NimbusError::Validation(crate::auto_scan::SCAN_CANCELLED.into());
    let (mut files, mut result) = if stored.account.provider == "smb" {
        let deadline = std::time::Instant::now() + Duration::from_secs(120);
        let progress = Arc::clone(&on_progress);
        let cancel_task = Arc::clone(&cancel);
        match tokio::time::timeout(
            Duration::from_secs(125),
            crate::smb::scan(state, &source, cancel_task, deadline, move |dirs, files| {
                progress(dirs, files);
            }),
        )
        .await
        {
            Ok(res) => res?,
            Err(_) => {
                cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                return Err(NimbusError::Validation(
                    "扫描超过 2 分钟，已停止，原有索引保留。请选择更具体的子文件夹后重试。".into(),
                ));
            }
        }
    } else if stored.account.provider == "local" {
        let account_id = stored.account.id.clone();
        let root = source.remote_root.clone();
        let kind = source.kind.clone();
        let deadline = std::time::Instant::now() + Duration::from_secs(120);
        let cancel_task = Arc::clone(&cancel);
        let progress = Arc::clone(&on_progress);
        match tokio::time::timeout(
            Duration::from_secs(125),
            tokio::task::spawn_blocking(move || {
                local_storage::scan_root_with_cancel(
                    &account_id,
                    &root,
                    &kind,
                    20_000,
                    &cancel_task,
                    Some(deadline),
                    |dirs, files| progress(dirs, files),
                )
            }),
        )
        .await
        {
            Ok(joined) => joined
                .map_err(|error| NimbusError::Internal(format!("本地扫描任务失败：{error}")))??,
            Err(_) => {
                cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                return Err(NimbusError::Validation(
                    "扫描超过 2 分钟，已停止，原有索引保留。请选择更具体的子文件夹后重试。".into(),
                ));
            }
        }
    } else {
        let (_, token) = account_token(&source.account_id, state).await?;
        if stored.account.provider == "webdav" {
            let progress = Arc::clone(&on_progress);
            match tokio::time::timeout(
                Duration::from_secs(120),
                webdav::scan_with_cancel(
                    &stored.account.id,
                    &stored.account.endpoint,
                    &source.remote_root,
                    stored.account.username.as_deref().unwrap_or_default(),
                    token.as_str(),
                    64,
                    20_000,
                    &source.kind,
                    &cancel,
                    |dirs, files| progress(dirs, files),
                ),
            )
            .await
            {
                Ok(res) => res?,
                Err(_) => {
                    cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                    return Err(NimbusError::Validation(
                        "扫描超过 2 分钟，已停止，原有索引保留".into(),
                    ));
                }
            }
        } else {
            let progress = Arc::clone(&on_progress);
            match tokio::time::timeout(
                Duration::from_secs(180),
                direct::scan_root_with_cancel(
                    &stored.account.provider,
                    &stored.account.id,
                    token.as_str(),
                    &source.remote_root,
                    &source.kind,
                    5_000,
                    &cancel,
                    |dirs, files| progress(dirs, files),
                ),
            )
            .await
            {
                Ok(res) => res?,
                Err(_) => {
                    cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                    return Err(NimbusError::Validation(
                        "扫描超过 3 分钟，已停止，原有索引保留".into(),
                    ));
                }
            }
        }
    };
    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
        return Err(cancelled());
    }
    let store = Arc::clone(&state.store);
    let source_for_save = source.clone();
    let result = tokio::task::spawn_blocking(move || -> Result<ScanResult> {
        // Folders the scan could not read keep what they had, and the scan still counts as complete.
        if !result.skipped_directories.is_empty() {
            local_storage::keep_skipped(
                &mut files,
                store.list_media_files()?,
                &source_for_save.id,
                &result.skipped_directories,
            );
            result.media_files = files.len();
        }
        for file in &mut files {
            file.source_id = Some(source_for_save.id.clone());
            file.media_kind = Some(source_for_save.kind.clone());
        }
        store.replace_source_files(&source_for_save, &files, !result.truncated)?;
        Ok(result)
    })
    .await
    .map_err(|error| NimbusError::Internal(format!("写入资料库失败：{error}")))??;
    Ok(result)
}

fn playlist_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(NimbusError::Validation("播放列表名称不能为空".into()));
    }
    Ok(name.chars().take(100).collect())
}

#[tauri::command]
pub(crate) async fn playlist_list(state: State<'_, AppState>) -> Result<Vec<model::Playlist>> {
    let store = Arc::clone(&state.store);
    tokio::task::spawn_blocking(move || store.list_playlists())
        .await
        .map_err(|error| NimbusError::Internal(error.to_string()))?
}

#[tauri::command]
pub(crate) async fn playlist_create(
    name: String,
    file_ids: Vec<String>,
    state: State<'_, AppState>,
) -> Result<model::Playlist> {
    let name = playlist_name(&name)?;
    let store = Arc::clone(&state.store);
    tokio::task::spawn_blocking(move || {
        let id = Uuid::new_v4().to_string();
        store.create_playlist(&id, &name, &file_ids)?;
        store
            .list_playlists()?
            .into_iter()
            .find(|playlist| playlist.id == id)
            .ok_or_else(|| NimbusError::Internal("播放列表创建失败".into()))
    })
    .await
    .map_err(|error| NimbusError::Internal(error.to_string()))?
}

#[tauri::command]
pub(crate) async fn playlist_rename(
    id: String,
    name: String,
    state: State<'_, AppState>,
) -> Result<()> {
    let name = playlist_name(&name)?;
    let store = Arc::clone(&state.store);
    tokio::task::spawn_blocking(move || store.rename_playlist(&id, &name))
        .await
        .map_err(|error| NimbusError::Internal(error.to_string()))?
}

#[tauri::command]
pub(crate) async fn playlist_delete(id: String, state: State<'_, AppState>) -> Result<()> {
    let store = Arc::clone(&state.store);
    tokio::task::spawn_blocking(move || store.delete_playlist(&id))
        .await
        .map_err(|error| NimbusError::Internal(error.to_string()))?
}

#[tauri::command]
pub(crate) async fn playlist_set_items(
    id: String,
    file_ids: Vec<String>,
    state: State<'_, AppState>,
) -> Result<()> {
    let store = Arc::clone(&state.store);
    tokio::task::spawn_blocking(move || store.set_playlist_items(&id, &file_ids))
        .await
        .map_err(|error| NimbusError::Internal(error.to_string()))?
}
