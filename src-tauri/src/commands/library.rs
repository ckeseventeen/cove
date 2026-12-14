use super::super::*;
use super::accounts::account_token;

#[tauri::command]
pub(crate) fn playback_recent(state: State<'_, AppState>) -> Result<Vec<serde_json::Value>> {
    state.store.recent_playback()
}
#[tauri::command]
pub(crate) fn metadata_cached_movies(
    state: State<'_, AppState>,
) -> Result<std::collections::HashMap<String, serde_json::Value>> {
    super::metadata::launch_movies(&state.store)
}
/// Song details already looked up (title, artist, album, artwork), without lyrics, for the
/// artist and album views.
#[tauri::command]
pub(crate) fn music_metadata_cached(state: State<'_, AppState>) -> Result<std::collections::HashMap<String, serde_json::Value>> {
    Ok(state
        .store
        .cached_payloads("music")?
        .into_iter()
        .filter_map(|(file_id, payload)| {
            let metadata: crate::metadata::MusicMetadata = serde_json::from_str(&payload).ok()?;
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
}

/// 最近添加 / 最常播放 / 最近播放, as lists of song ids in order.
#[tauri::command]
pub(crate) fn music_smart_lists(state: State<'_, AppState>) -> Result<serde_json::Value> {
    let (added, most, recent) = state.store.smart_music_lists()?;
    Ok(serde_json::json!({ "recentlyAdded": added, "mostPlayed": most, "recentlyPlayed": recent }))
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
pub(crate) fn offline_download(file_ids: Vec<String>, state: State<'_, AppState>, app: tauri::AppHandle) -> Result<usize> {
    Ok(crate::offline::enqueue(&app, cloud_files(&state, &file_ids)))
}

#[tauri::command]
pub(crate) fn offline_cancel(file_ids: Vec<String>, app: tauri::AppHandle) -> Result<()> {
    crate::offline::cancel(&app, &file_ids);
    Ok(())
}

#[tauri::command]
pub(crate) fn offline_remove(file_ids: Vec<String>, state: State<'_, AppState>, app: tauri::AppHandle) -> Result<()> {
    let files: Vec<MediaFile> = file_ids.iter().filter_map(|id| state.store.get_media_file(id).ok()).collect();
    crate::offline::remove(&app, &files);
    Ok(())
}

#[tauri::command]
pub(crate) fn offline_list(state: State<'_, AppState>) -> Result<Vec<crate::offline::Progress>> {
    Ok(crate::offline::list(&state))
}

#[tauri::command]
pub(crate) fn metadata_cache_clear(state: State<'_, AppState>) -> Result<()> {
    state.store.clear_metadata()
}

#[tauri::command]
pub(crate) async fn app_status(state: State<'_, AppState>) -> Result<AppStatus> {
    let account_count = state.store.list_accounts()?.len();
    let (baidu_configured, tmdb_configured) = tokio::task::spawn_blocking(|| {
        (
            config::BaiduConfig::load().is_ok(),
            config::TmdbConfig::load().is_ok(),
        )
    })
    .await
    .map_err(|e| NimbusError::Internal(e.to_string()))?;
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
}

#[tauri::command]
pub(crate) async fn service_settings_get() -> Result<ServiceSettings> {
    tokio::task::spawn_blocking(|| ServiceSettings {
        baidu_app_key: config::saved("NIMBUS_BAIDU_APP_KEY").unwrap_or_default(),
        baidu_secret_key_saved: config::saved("NIMBUS_BAIDU_SECRET_KEY").is_some(),
        baidu_redirect_uri: config::saved("NIMBUS_BAIDU_REDIRECT_URI").unwrap_or_default(),
        default_baidu_redirect_uri: config::DEFAULT_BAIDU_REDIRECT_URI,
        tmdb_token_saved: config::saved("NIMBUS_TMDB_READ_ACCESS_TOKEN").is_some(),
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
pub(crate) fn sync_status(state: State<'_, AppState>) -> Result<crate::sync::SyncStatus> {
    crate::sync::status(&state)
}

/// Turns sync between computers on (`account_id` and a folder on it) or off (no account).
#[tauri::command]
pub(crate) fn sync_configure(
    account_id: Option<String>,
    folder: String,
    device_name: String,
    state: State<'_, AppState>,
) -> Result<crate::sync::SyncStatus> {
    crate::sync::configure(&state, account_id, folder, device_name)?;
    crate::sync::status(&state)
}

#[tauri::command]
pub(crate) async fn sync_now(app: tauri::AppHandle) -> Result<crate::sync::SyncStatus> {
    crate::sync::run(&app).await?;
    crate::sync::status(&app.state::<AppState>())
}

#[tauri::command]
pub(crate) fn media_file_list(state: State<'_, AppState>) -> Result<Vec<MediaFile>> {
    state.store.list_media_files()
}

#[tauri::command]
pub(crate) fn media_source_list(state: State<'_, AppState>) -> Result<Vec<MediaSource>> {
    state.store.list_media_sources()
}

#[tauri::command]
pub(crate) fn media_source_add(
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
    state.store.get_account(&account_id)?;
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
    let source = MediaSource {
        id: Uuid::new_v4().to_string(),
        account_id,
        kind,
        remote_root,
        label: label.trim().to_owned(),
        last_scan_at: None,
    };
    state.store.insert_media_source(&source)?;
    crate::auto_scan::watch_local_sources(&app);
    Ok(source)
}

#[tauri::command]
pub(crate) fn media_source_remove(source_id: String, state: State<'_, AppState>, app: tauri::AppHandle) -> Result<()> {
    state.store.delete_media_source(&source_id)?;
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

/// Read a source's folder again and reconcile the library with it.
pub(crate) async fn scan_source(state: &AppState, source_id: &str) -> Result<ScanResult> {
    let source = state.store.get_media_source(source_id)?;
    if source.remote_root == "/" {
        return Err(NimbusError::Validation(
            "为避免遍历整个网盘，根目录不能扫描。请移除这个来源，再选择具体的影视或音乐文件夹。"
                .into(),
        ));
    }
    let stored = state.store.get_account(&source.account_id)?;
    let (mut files, mut result) = if stored.account.provider == "smb" {
        crate::smb::scan(state, &source).await?
    } else if stored.account.provider == "local" {
        let account_id = stored.account.id.clone();
        let root = source.remote_root.clone();
        let kind = source.kind.clone();
        tokio::task::spawn_blocking(move || {
            local_storage::scan_root(&account_id, &root, &kind, 20_000)
        })
        .await
        .map_err(|error| NimbusError::Internal(format!("本地扫描任务失败：{error}")))??
    } else {
        let (_, token) = account_token(&source.account_id, state).await?;
        if stored.account.provider == "webdav" {
            webdav::scan(
                &stored.account.id,
                &stored.account.endpoint,
                &source.remote_root,
                stored.account.username.as_deref().unwrap_or_default(),
                token.as_str(),
                64,
                20_000,
                &source.kind,
            )
            .await?
        } else {
            tokio::time::timeout(
                Duration::from_secs(180),
                direct::scan_root(
                    &stored.account.provider,
                    &stored.account.id,
                    token.as_str(),
                    &source.remote_root,
                    &source.kind,
                    5_000,
                ),
            )
            .await
            .map_err(|_| {
                NimbusError::Validation("扫描超过 3 分钟，已停止，原有索引保留".into())
            })??
        }
    };
    // Folders the scan could not read keep what they had, and the scan still counts as complete.
    if !result.skipped_directories.is_empty() {
        local_storage::keep_skipped(
            &mut files,
            state.store.list_media_files()?,
            &source.id,
            &result.skipped_directories,
        );
        result.media_files = files.len();
    }
    for file in &mut files {
        file.source_id = Some(source.id.clone());
        file.media_kind = Some(source.kind.clone());
    }
    state
        .store
        .replace_source_files(&source, &files, !result.truncated)?;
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
pub(crate) fn playlist_list(state: State<'_, AppState>) -> Result<Vec<model::Playlist>> {
    state.store.list_playlists()
}

#[tauri::command]
pub(crate) fn playlist_create(
    name: String,
    file_ids: Vec<String>,
    state: State<'_, AppState>,
) -> Result<model::Playlist> {
    let id = Uuid::new_v4().to_string();
    state.store.create_playlist(&id, &playlist_name(&name)?, &file_ids)?;
    state
        .store
        .list_playlists()?
        .into_iter()
        .find(|playlist| playlist.id == id)
        .ok_or_else(|| NimbusError::Internal("播放列表创建失败".into()))
}

#[tauri::command]
pub(crate) fn playlist_rename(id: String, name: String, state: State<'_, AppState>) -> Result<()> {
    state.store.rename_playlist(&id, &playlist_name(&name)?)
}

#[tauri::command]
pub(crate) fn playlist_delete(id: String, state: State<'_, AppState>) -> Result<()> {
    state.store.delete_playlist(&id)
}

#[tauri::command]
pub(crate) fn playlist_set_items(
    id: String,
    file_ids: Vec<String>,
    state: State<'_, AppState>,
) -> Result<()> {
    state.store.set_playlist_items(&id, &file_ids)
}
