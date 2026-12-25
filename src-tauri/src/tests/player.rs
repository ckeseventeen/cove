use super::*;
use std::os::unix::net::UnixListener;

fn test_socket_path(tag: &str) -> PathBuf {
    // macOS sockaddr_un.sun_path is limited to 104 bytes; keep test socket paths well under it.
    let id = &uuid::Uuid::new_v4().simple().to_string()[..12];
    native::runtime_dir().join(format!("cove-{tag}-{id}.sock"))
}

fn server(lines: Vec<Value>) -> (PathBuf, std::thread::JoinHandle<()>) {
    let path = test_socket_path("ipc");
    let listener = UnixListener::bind(&path).unwrap();
    let thread = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut input = String::new();
        reader.read_line(&mut input).unwrap();
        let mut stream = stream;
        for line in lines {
            writeln!(stream, "{line}").unwrap();
        }
    });
    (path, thread)
}
#[test]
fn command_error_is_not_reported_as_success() {
    let (path, thread) = server(vec![json!({"request_id":1,"error":"invalid parameter"})]);
    assert!(send(&path, json!(["set_property", "sid", -1])).is_err());
    thread.join().unwrap();
    fs::remove_file(path).unwrap();
}
#[test]
fn unrelated_events_are_ignored_until_matching_reply() {
    let (path, thread) = server(vec![
        json!({"event":"file-loaded"}),
        json!({"request_id":99,"error":"success"}),
        json!({"request_id":1,"error":"success","data":42}),
    ]);
    assert_eq!(query(&path, "time-pos").unwrap(), json!(42));
    thread.join().unwrap();
    fs::remove_file(path).unwrap();
}
#[test]
fn closed_connection_returns_error() {
    let (path, thread) = server(vec![]);
    assert!(send(&path, json!(["stop"])).is_err());
    thread.join().unwrap();
    fs::remove_file(path).unwrap();
}
#[test]
fn regenerated_subtitle_replaces_only_its_own_track() {
    let tracks = json!([
        {"id": 1, "type": "video"},
        {"id": 1, "type": "sub", "external": false},
        {"id": 2, "type": "sub", "external": true, "external-filename": "/s/a.srt"},
        {"id": 3, "type": "sub", "external": true, "external-filename": "/s/b.srt"},
        {"id": 1, "type": "audio", "external-filename": "/s/a.srt"},
    ]);
    assert_eq!(subtitle_tracks_from(&tracks, "/s/a.srt"), vec![2]);
    assert!(subtitle_tracks_from(&Value::Null, "/s/a.srt").is_empty());
}
#[test]
fn cancelled_open_does_not_wait_for_timeout() {
    assert_eq!(
        wait_for_media(Path::new("/nonexistent"), "test", &AtomicU64::new(2), 1),
        MediaWait::Cancelled
    );
}
#[test]
fn a_replaced_open_is_not_reported_as_a_timeout() {
    assert!(is_cancelled(&cancelled()));
    assert!(!is_cancelled(&NimbusError::Validation(
        "媒体连接超时，请检查网盘网络后重试".into()
    )));
    assert_eq!(cancelled().to_string(), OPEN_CANCELLED);
}
#[test]
fn folder_playlist_is_dropped_when_another_file_plays() {
    let file = |id: &str| crate::model::MediaFile {
        id: id.into(),
        account_id: "local".into(),
        remote_path: format!("/music/{id}.flac"),
        cloud_path: None,
        display_name: format!("{id}.flac"),
        size: 0,
        etag: None,
        mime_type: None,
        source_id: None,
        source_ids: Vec::new(),
        media_kind: Some("music".into()),
    };
    let player = PlayerController::new();
    player.set_playlist(vec![file("a"), file("b")]);
    player.keep_playlist_for("b");
    assert_eq!(player.playlist().len(), 2);
    player.keep_playlist_for("library-film");
    assert!(player.playlist().is_empty());
}

#[tokio::test]
async fn old_subtitle_job_never_targets_new_file() {
    let player = PlayerController::new();
    *player.current_file_id.lock() = Some("new-file".into());
    assert!(!player
        .add_subtitle_for_file("old-file", "/tmp/unused.srt")
        .await
        .unwrap());
    assert_eq!(player.current_file_id().as_deref(), Some("new-file"));
}

#[test]
fn found_chinese_subtitles_replace_only_a_foreign_or_missing_track() {
    let tracks = |selected: Value| json!([{"id": 1, "type": "video"}, selected]);
    assert!(should_switch_to(&json!([{"id": 1, "type": "video"}]), "chi"));
    assert!(should_switch_to(&json!([{"id": 1, "type": "video"}]), "eng"));
    assert!(should_switch_to(&tracks(json!({"id": 2, "type": "sub", "selected": true, "lang": "eng"})), "chi"));
    assert!(!should_switch_to(&tracks(json!({"id": 2, "type": "sub", "selected": true, "lang": "chi"})), "chi"));
    assert!(!should_switch_to(&tracks(json!({"id": 2, "type": "sub", "selected": true, "lang": "zh-Hant"})), "chi"));
    assert!(!should_switch_to(&tracks(json!({"id": 2, "type": "sub", "selected": true, "title": "AI 字幕"})), "chi"));
    assert!(!should_switch_to(&tracks(json!({"id": 2, "type": "sub", "selected": true, "lang": "eng"})), "eng"));
}

#[test]
fn failed_media_returns_immediately_on_idle_active() {
    let path = test_socket_path("fail");
    let listener = UnixListener::bind(&path).unwrap();
    let thread = std::thread::spawn(move || {
        let Ok((stream, _)) = listener.accept() else { return };
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut stream = stream;
        let mut idle_calls = 0usize;
        // First poll sees idle-active = false, then second sees idle-active = true.
        loop {
            let mut input = String::new();
            if reader.read_line(&mut input).unwrap_or(0) == 0 {
                break;
            }
            let request: Value = serde_json::from_str(&input).unwrap();
            let request_id = request.get("request_id").and_then(Value::as_u64).unwrap_or(1);
            let data = if input.contains("idle-active") {
                idle_calls += 1;
                json!(idle_calls >= 2)
            } else {
                Value::Null
            };
            let _ = writeln!(stream, "{}", json!({"request_id":request_id,"error":"success","data":data}));
            if idle_calls >= 2 && !input.contains("idle-active") {
                break;
            }
        }
    });
    assert_eq!(
        wait_for_media(&path, "https://example.com/missing.mp4", &AtomicU64::new(1), 1),
        MediaWait::Failed
    );
    thread.join().unwrap();
    let _ = fs::remove_file(path);
}

#[test]
fn read_status_populates_subtitle_delay_and_scale() {
    let path = test_socket_path("sub");
    let listener = UnixListener::bind(&path).unwrap();
    let thread = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut out = stream;
        let replies = [
            json!({"request_id":1,"error":"success","data":[]}),
            json!({"request_id":2,"error":"success","data":false}),
            json!({"request_id":3,"error":"success","data":false}),
            json!({"request_id":4,"error":"success","data":12.5}),
            json!({"request_id":5,"error":"success","data":120.0}),
            json!({"request_id":6,"error":"success","data":1.25}),
            json!({"request_id":7,"error":"success","data":80.0}),
            json!({"request_id":8,"error":"success","data":-1.5}),
            json!({"request_id":9,"error":"success","data":1.3}),
        ];
        let mut line = String::new();
        for reply in replies {
            line.clear();
            let _ = reader.read_line(&mut line);
            writeln!(out, "{reply}").unwrap();
        }
    });
    let status = read_status(&path).unwrap();
    assert_eq!(status.sub_delay, -1.5);
    assert_eq!(status.sub_scale, 1.3);
    thread.join().unwrap();
    let _ = fs::remove_file(path);
}

#[test]
fn ipc_client_reuses_connection_and_increments_request_ids() {
    let path = test_socket_path("reuse");
    let listener = UnixListener::bind(&path).unwrap();
    let thread = std::thread::spawn(move || {
        // Accept only once: all three commands must arrive on this single connection.
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut out = stream;
        let mut ids = Vec::new();
        for reply_data in [json!(10), Value::Null, json!(30)] {
            let mut line = String::new();
            assert!(reader.read_line(&mut line).unwrap() > 0);
            let req: Value = serde_json::from_str(&line).unwrap();
            let id = req["request_id"].as_u64().unwrap();
            ids.push(id);
            writeln!(
                out,
                "{}",
                json!({"request_id": id, "error": "success", "data": reply_data})
            )
            .unwrap();
        }
        ids
    });

    let mut client = IpcClient::new(path.clone());
    assert_eq!(client.query("time-pos").unwrap(), json!(10));
    client.send(json!(["set_property", "pause", false])).unwrap();
    assert_eq!(client.query("volume").unwrap(), json!(30));
    assert_eq!(thread.join().unwrap(), vec![1, 2, 3]);
    let _ = fs::remove_file(path);
}

#[test]
fn ipc_client_reconnects_once_when_first_connection_drops() {
    let path = test_socket_path("reconn");
    let listener = UnixListener::bind(&path).unwrap();
    let thread = std::thread::spawn(move || {
        let (first, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(first.try_clone().unwrap());
        let mut out = first;
        let mut line = String::new();
        assert!(reader.read_line(&mut line).unwrap() > 0);
        let req1: Value = serde_json::from_str(&line).unwrap();
        let id1 = req1["request_id"].as_u64().unwrap();
        writeln!(out, "{}", json!({"request_id": id1, "error": "success", "data": 1})).unwrap();

        // Read the second request then drop the connection before sending a reply.
        line.clear();
        assert!(reader.read_line(&mut line).unwrap() > 0);
        drop(reader);
        drop(out);

        let (second, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(second.try_clone().unwrap());
        let mut out = second;
        line.clear();
        assert!(reader.read_line(&mut line).unwrap() > 0);
        let req2: Value = serde_json::from_str(&line).unwrap();
        let id2 = req2["request_id"].as_u64().unwrap();
        writeln!(out, "{}", json!({"request_id": id2, "error": "success", "data": 99})).unwrap();
    });

    let mut client = IpcClient::new(path.clone());
    assert_eq!(client.query("time-pos").unwrap(), json!(1));
    assert_eq!(client.query("volume").unwrap(), json!(99));
    thread.join().unwrap();
    let _ = fs::remove_file(path);
}
