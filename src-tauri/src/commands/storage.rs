use super::super::*;

#[tauri::command]
pub(crate) async fn storage_play_file(
    account_id: String,
    path: String,
    name: String,
    entry_id: Option<String>,
    siblings: Option<Vec<CloudEntry>>,
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
) -> Result<String> {
    let media_kind = if crate::media_types::is_video(&name) {
        "movie"
    } else if crate::media_types::is_audio(&name) {
        "music"
    } else {
        return Err(NimbusError::Validation("不支持直接播放该格式文件".into()));
    };

    let is_local_hint = account_id == "local" || (path.starts_with('/') && !path.contains("://"));
    let path_for_meta = path.clone();
    let size = tokio::task::spawn_blocking(move || {
        if is_local_hint {
            let native = crate::paths::native(&path_for_meta);
            if native.exists() {
                return std::fs::metadata(native).map(|m| m.len()).unwrap_or(0);
            }
        }
        0
    })
    .await
    .map_err(|error| NimbusError::Internal(error.to_string()))?;

    let account = if account_id == "local" {
        None
    } else {
        let store = Arc::clone(&state.store);
        let id = account_id.clone();
        Some(
            tokio::task::spawn_blocking(move || store.get_account(&id))
                .await
                .map_err(|error| NimbusError::Internal(error.to_string()))??,
        )
    };

    let (remote_path, cloud_path) = match account.as_ref() {
        None => (path.clone(), path.clone()),
        Some(stored) => {
            if stored.account.provider == "baidu" {
                let fs_id = if let Some(ref id) =
                    entry_id.filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
                {
                    id.clone()
                } else if let Some(id) = path.strip_prefix("baidu://") {
                    id.to_string()
                } else {
                    let parent_dir = std::path::Path::new(&path)
                        .parent()
                        .and_then(|p| p.to_str())
                        .unwrap_or("/");
                    let parent = if parent_dir.is_empty() {
                        "/"
                    } else {
                        parent_dir
                    };
                    let (_, token) = commands::accounts::account_token(&account_id, &state).await?;
                    let items = direct::browse("baidu", &account_id, token.as_str(), parent)
                        .await
                        .unwrap_or_default();
                    items
                        .into_iter()
                        .find(|e| e.name == name || e.path == path)
                        .map(|e| e.id)
                        .unwrap_or_default()
                };

                if fs_id.is_empty() {
                    return Err(NimbusError::Validation(
                        "未能获取百度网盘文件信息，请刷新后重试".into(),
                    ));
                }
                (format!("baidu://{fs_id}"), path.clone())
            } else if stored.account.provider == "google_drive" {
                let id = cloud_file_id(entry_id)?;
                (
                    format!("https://www.googleapis.com/drive/v3/files/{id}?alt=media&supportsAllDrives=true"),
                    path.clone(),
                )
            } else if stored.account.provider == "onedrive" {
                let id = cloud_file_id(entry_id)?;
                (
                    format!("https://graph.microsoft.com/v1.0/me/drive/items/{id}/content"),
                    path.clone(),
                )
            } else if stored.account.provider == "webdav" {
                // The entry's URL, as a scan stores it; the path alone is not an address.
                let url = entry_id.filter(|id| !id.is_empty()).ok_or_else(|| {
                    NimbusError::Validation("未能获取 WebDAV 文件地址，请刷新后重试".into())
                })?;
                webdav::file_location(&stored.account.endpoint, &url)?
            } else {
                (path.clone(), path.clone())
            }
        }
    };

    let provider = account.map(|stored| stored.account);
    let store = Arc::clone(&state.store);
    let account_id_db = account_id.clone();
    let name_db = name.clone();
    let (file_id, playlist_files) = tokio::task::spawn_blocking(move || -> Result<_> {
        let file_id = store.ensure_media_file(
            &account_id_db,
            &remote_path,
            Some(&cloud_path),
            &name_db,
            media_kind,
            size,
        )?;
        // If siblings are provided, register them and update the player's active playlist
        let mut playlist_files = Vec::new();
        if let Some(entries) = siblings {
            for entry in entries {
                if entry.is_dir {
                    continue;
                }
                let sib_kind = if crate::media_types::is_video(&entry.name) {
                    "movie"
                } else if crate::media_types::is_audio(&entry.name) {
                    "music"
                } else {
                    continue;
                };
                let (sib_remote, sib_cloud) = match provider.as_ref() {
                    Some(acc) if acc.provider == "baidu" => {
                        if !entry.id.is_empty() && entry.id.chars().all(|c| c.is_ascii_digit()) {
                            (format!("baidu://{}", entry.id), entry.path.clone())
                        } else {
                            (entry.path.clone(), entry.path.clone())
                        }
                    }
                    // As for the opened file: without an id the address would be the drive root.
                    Some(acc) if acc.provider == "google_drive" => {
                        match cloud_file_id(Some(entry.id.clone())) {
                            Ok(id) => (
                                format!("https://www.googleapis.com/drive/v3/files/{id}?alt=media&supportsAllDrives=true"),
                                entry.path.clone(),
                            ),
                            Err(_) => continue,
                        }
                    }
                    Some(acc) if acc.provider == "onedrive" => {
                        match cloud_file_id(Some(entry.id.clone())) {
                            Ok(id) => (
                                format!("https://graph.microsoft.com/v1.0/me/drive/items/{id}/content"),
                                entry.path.clone(),
                            ),
                            Err(_) => continue,
                        }
                    }
                    Some(acc) if acc.provider == "webdav" => {
                        match webdav::file_location(&acc.endpoint, &entry.id) {
                            Ok(location) => location,
                            Err(_) => continue,
                        }
                    }
                    _ => (entry.path.clone(), entry.path.clone()),
                };

                if let Ok(sib_id) = store.ensure_media_file(
                    &account_id_db,
                    &sib_remote,
                    Some(&sib_cloud),
                    &entry.name,
                    sib_kind,
                    entry.size,
                ) {
                    if let Ok(media_file) = store.get_media_file(&sib_id) {
                        playlist_files.push(media_file);
                    }
                }
            }
        }
        Ok((file_id, playlist_files))
    })
    .await
    .map_err(|error| NimbusError::Internal(error.to_string()))??;

    state.player.set_playlist(playlist_files);

    // Videos resume where they were left; songs start at the top, as from the library.
    let from_start = Some(media_kind == "music");
    commands::playback::player_open_native(file_id.clone(), from_start, window, state).await?;
    Ok(file_id)
}

/// Google Drive and OneDrive address files by id; without one the request would hit the drive root.
fn cloud_file_id(entry_id: Option<String>) -> Result<String> {
    entry_id
        .map(|id| id.trim().to_owned())
        .filter(|id| !id.is_empty() && crate::direct::is_item_id(id))
        .ok_or_else(|| NimbusError::Validation("未能获取云盘文件信息，请刷新后重试".into()))
}

fn existing_local_path(path: &str) -> Result<std::path::PathBuf> {
    let path = crate::paths::native(path);
    if !path.is_absolute() {
        return Err(NimbusError::Validation("需要本机绝对路径".into()));
    }
    path.canonicalize()
        .map_err(|error| NimbusError::Validation(format!("文件不存在或无法访问：{error}")))
}

async fn open_local(path: String, reveal: bool) -> Result<()> {
    tokio::task::spawn_blocking(move || {
        let path = existing_local_path(&path)?;
        if reveal {
            crate::opener::reveal(&path)
        } else {
            crate::opener::open_path(&path)
        }
    })
    .await
    .map_err(|error| NimbusError::Internal(error.to_string()))?
}

#[tauri::command]
pub(crate) async fn open_native_path(path: String) -> Result<()> {
    open_local(path, false).await
}
#[tauri::command]
pub(crate) async fn reveal_native_path(path: String) -> Result<()> {
    open_local(path, true).await
}

fn text_preview(path: &str) -> Result<String> {
    use std::io::Read;
    const LIMIT: u64 = 5 * 1024 * 1024;
    let path = existing_local_path(path)?;
    let file = std::fs::File::open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(NimbusError::Validation("只能预览普通文件".into()));
    }
    if metadata.len() > LIMIT {
        return Err(NimbusError::Validation(
            "文件大于 5MB，请使用系统默认应用打开".into(),
        ));
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        return Err(NimbusError::Validation(
            "文件读取期间变大，请使用系统默认应用打开".into(),
        ));
    }
    String::from_utf8(bytes).map_err(|_| {
        NimbusError::Validation("该文件不是 UTF-8 文本内容，请使用系统默认应用打开".into())
    })
}
#[tauri::command]
pub(crate) async fn read_text_preview(path: String) -> Result<String> {
    tokio::task::spawn_blocking(move || text_preview(&path))
        .await
        .map_err(|error| NimbusError::Internal(error.to_string()))?
}

#[cfg(test)]
mod file_flow_tests {
    use super::*;
    #[test]
    fn preview_text_and_reject_unsupported_files() {
        let root = std::env::temp_dir().join(format!("cove-preview-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("note.txt");
        std::fs::write(&file, "个人 Space\n测试文档").unwrap();
        assert_eq!(
            text_preview(file.to_str().unwrap()).unwrap(),
            "个人 Space\n测试文档"
        );
        assert!(text_preview(root.to_str().unwrap()).is_err());
        std::fs::write(&file, [0xff, 0xfe]).unwrap();
        assert!(text_preview(file.to_str().unwrap()).is_err());
        let large = std::fs::File::create(&file).unwrap();
        large.set_len(5 * 1024 * 1024 + 1).unwrap();
        assert!(text_preview(file.to_str().unwrap()).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn system_open_requires_existing_absolute_file() {
        assert!(existing_local_path("https://example.com").is_err());
        assert!(existing_local_path("-a").is_err());
        assert!(existing_local_path("/this-file-must-not-exist-cove-test").is_err());
    }
    #[test]
    fn cloud_playback_requires_a_file_id() {
        assert!(cloud_file_id(None).is_err());
        assert!(cloud_file_id(Some("  ".into())).is_err());
        assert!(cloud_file_id(Some("../secret".into())).is_err());
        assert!(cloud_file_id(Some("id?alt=json".into())).is_err());
        assert!(cloud_file_id(Some("id#frag".into())).is_err());
        assert!(cloud_file_id(Some("bad id".into())).is_err());
        assert_eq!(cloud_file_id(Some("abc".into())).unwrap(), "abc");
        assert_eq!(cloud_file_id(Some("D4648F06C91D9D3D!54927".into())).unwrap(), "D4648F06C91D9D3D!54927");
    }
}
