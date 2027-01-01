//! 线上格式的固定样例。改动协议时必须同步更新 `tests/fixtures`。

use ch_proto::{
    ClientFrame, ErrorCode, Event, Request, Response, ServerFrame, SessionState, decode, encode,
};
use serde_json::{Value, json};

fn fixtures() -> Vec<(String, Vec<u8>)> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut all: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .map(|path| {
            (
                path.file_name().unwrap().to_string_lossy().into_owned(),
                std::fs::read(&path).unwrap(),
            )
        })
        .collect();
    all.sort();
    all
}

#[test]
fn fixtures_round_trip() {
    let all = fixtures();
    assert_eq!(all.len(), 41);
    for (name, bytes) in all {
        let original: Value = serde_json::from_slice(&bytes).unwrap();
        let encoded = if name.starts_with("request_") {
            encode(&decode::<ClientFrame>(&bytes).unwrap_or_else(|error| panic!("{name}: {error}")))
        } else {
            encode(&decode::<ServerFrame>(&bytes).unwrap_or_else(|error| panic!("{name}: {error}")))
        };
        let again: Value =
            serde_json::from_slice(&encoded).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(again, original, "{name}");
    }
}

#[test]
fn unknown_fields_are_ignored() {
    let bytes = json!({
        "kind": "request", "id": 3, "futureField": [1, 2],
        "request": {"type": "sendKey", "surfaceId": "S1", "workspaceId": "W1", "key": "enter", "repeat": 2}
    })
    .to_string();

    let frame: ClientFrame = decode(bytes.as_bytes()).unwrap();

    assert_eq!(
        frame,
        ClientFrame::Request {
            id: 3,
            request: Request::SendKey {
                surface_id: "S1".into(),
                workspace_id: "W1".into(),
                key: ch_proto::Key::Enter
            }
        }
    );
}

#[test]
fn unknown_session_state_becomes_unknown() {
    let bytes = json!({
        "kind": "event",
        "event": {"type": "snapshot", "revision": 1, "cmuxAvailable": true, "inputAllowed": true, "workspaces": [
            {"id": "W1", "title": "t", "sessions": [
                {"surfaceId": "S1", "workspaceId": "W1", "title": "x", "isAgent": true, "state": "hibernated"}
            ]}
        ]}
    })
    .to_string();

    let ServerFrame::Event {
        event: Event::Snapshot(snapshot),
    } = decode(bytes.as_bytes()).unwrap()
    else {
        panic!("应解码为快照事件");
    };

    assert_eq!(
        snapshot.workspaces[0].sessions[0].state,
        SessionState::Unknown
    );
}

#[test]
fn an_agent_this_version_does_not_know_becomes_other() {
    let session = json!({
        "surfaceId": "S1", "workspaceId": "W1", "title": "x", "isAgent": true, "agent": "grok", "state": "idle"
    })
    .to_string();

    let session: ch_proto::Session = decode(session.as_bytes()).unwrap();

    assert_eq!(session.agent, Some(ch_proto::AgentKind::Other));
}

#[test]
fn unknown_event_and_error_code_are_tolerated() {
    let event =
        json!({"kind": "event", "event": {"type": "somethingNew", "payload": 1}}).to_string();
    let error = json!({
        "kind": "response", "id": 4,
        "response": {"type": "error", "code": "quotaExceeded", "message": "新版本的错误"}
    })
    .to_string();

    assert_eq!(
        decode::<ServerFrame>(event.as_bytes()).unwrap(),
        ServerFrame::Event {
            event: Event::Unknown
        }
    );
    assert_eq!(
        decode::<ServerFrame>(error.as_bytes()).unwrap(),
        ServerFrame::Response {
            id: 4,
            response: Response::Error {
                code: ErrorCode::Unknown,
                message: "新版本的错误".into()
            }
        }
    );
}

#[test]
fn unknown_request_type_is_error() {
    let bytes = json!({"kind": "request", "id": 5, "request": {"type": "formatDisk"}}).to_string();

    assert!(decode::<ClientFrame>(bytes.as_bytes()).is_err());
}

#[test]
fn garbage_is_error() {
    assert!(decode::<ServerFrame>(b"\x00\x01not json").is_err());
}

#[test]
fn waiting_lists_sessions_that_need_the_user_with_their_workspace() {
    let session = |id: &str, state: SessionState| ch_proto::Session {
        surface_id: id.to_owned(),
        workspace_id: "W".to_owned(),
        title: id.to_owned(),
        is_agent: true,
        agent: None,
        state,
        question: false,
    };
    let snapshot = ch_proto::Snapshot {
        revision: 1,
        cmux_available: true,
        cmux_refused: false,
        input_allowed: true,
        mic_supported: false,
        folders_supported: false,
        manage_supported: false,
        workspaces: vec![
            ch_proto::Workspace {
                id: "W1".to_owned(),
                title: "接口限流改造".to_owned(),
                directory: "/work/rate-limit".to_owned(),
                sessions: vec![
                    session("S1", SessionState::WaitingForUser),
                    session("S2", SessionState::Running),
                ],
            },
            ch_proto::Workspace {
                id: "W2".to_owned(),
                title: "日志排查".to_owned(),
                directory: String::new(),
                sessions: vec![session("S3", SessionState::WaitingForUser)],
            },
        ],
    };

    let waiting: Vec<(&str, &str)> = snapshot
        .waiting()
        .map(|(workspace, session)| (workspace.title.as_str(), session.surface_id.as_str()))
        .collect();

    assert_eq!(waiting, vec![("接口限流改造", "S1"), ("日志排查", "S3")]);
}

#[test]
fn every_key_has_a_stable_wire_name() {
    use ch_proto::Key;
    let names: Vec<String> = [
        Key::Enter,
        Key::ShiftEnter,
        Key::Escape,
        Key::Digit1,
        Key::Digit2,
        Key::Digit3,
        Key::Up,
        Key::Down,
        Key::Left,
        Key::Right,
        Key::PageUp,
        Key::PageDown,
        Key::Backspace,
    ]
    .iter()
    .map(|key| {
        serde_json::to_value(key)
            .unwrap()
            .as_str()
            .unwrap()
            .to_owned()
    })
    .collect();

    assert_eq!(
        names,
        [
            "enter",
            "shiftEnter",
            "escape",
            "digit1",
            "digit2",
            "digit3",
            "up",
            "down",
            "left",
            "right",
            "pageUp",
            "pageDown",
            "backspace"
        ]
    );
}

#[test]
fn a_screen_from_an_older_mac_has_no_earlier_lines_to_offer() {
    let old = json!({"type": "terminal", "surfaceId": "S1", "text": "❯ "});

    let response: Response = serde_json::from_value(old).unwrap();

    assert_eq!(
        response,
        Response::Terminal {
            surface_id: "S1".to_owned(),
            text: "❯ ".to_owned(),
            more: false,
        }
    );
}

#[test]
fn a_snapshot_says_whether_the_mac_has_the_microphone_feature() {
    let old_mac = json!({
        "kind": "event",
        "event": {"type": "snapshot", "revision": 1, "cmuxAvailable": true, "inputAllowed": true, "workspaces": []}
    });
    let mut new_mac = old_mac.clone();
    new_mac["event"]["micSupported"] = json!(true);

    let ServerFrame::Event {
        event: Event::Snapshot(old),
    } = decode(old_mac.to_string().as_bytes()).unwrap()
    else {
        panic!("应当解出快照");
    };
    let ServerFrame::Event {
        event: Event::Snapshot(new),
    } = decode(new_mac.to_string().as_bytes()).unwrap()
    else {
        panic!("应当解出快照");
    };

    assert!(
        !old.mic_supported,
        "旧版本的 Mac 端不带这个字段，按不支持处理"
    );
    assert!(new.mic_supported);
    // 不支持时不写这个字段，旧版本的手机看到的快照与以前逐字节相同。
    let again: Value = serde_json::from_slice(&encode(&ServerFrame::Event {
        event: Event::Snapshot(old),
    }))
    .unwrap();
    assert_eq!(again, old_mac);
}

#[test]
fn every_microphone_name_on_the_wire_is_stable() {
    use ch_proto::{MicEndReason, MicKey, TalkPhase};
    let name = |value: Value| value.as_str().unwrap().to_owned();

    assert_eq!(
        name(serde_json::to_value(TalkPhase::Begin).unwrap()),
        "begin"
    );
    assert_eq!(name(serde_json::to_value(TalkPhase::End).unwrap()), "end");
    assert_eq!(
        name(serde_json::to_value(MicKey::Return).unwrap()),
        "return"
    );
    assert_eq!(
        name(serde_json::to_value(MicKey::ShiftReturn).unwrap()),
        "shiftReturn"
    );
    assert_eq!(
        name(serde_json::to_value(MicKey::Backspace).unwrap()),
        "backspace"
    );
    for (key, expected) in [
        (MicKey::Digit1, "digit1"),
        (MicKey::Digit2, "digit2"),
        (MicKey::Digit3, "digit3"),
        (MicKey::Digit4, "digit4"),
        (MicKey::Digit5, "digit5"),
    ] {
        assert_eq!(name(serde_json::to_value(key).unwrap()), expected);
    }
    assert_eq!(
        name(serde_json::to_value(MicEndReason::TakenOver).unwrap()),
        "takenOver"
    );
    assert_eq!(
        name(serde_json::to_value(MicEndReason::OutputFailed).unwrap()),
        "outputFailed"
    );
    for (code, expected) in [
        (ErrorCode::MicUnavailable, "micUnavailable"),
        (ErrorCode::MicNotHeld, "micNotHeld"),
        (ErrorCode::NeedsAccessibility, "needsAccessibility"),
        (ErrorCode::MacLocked, "macLocked"),
    ] {
        assert_eq!(name(serde_json::to_value(code).unwrap()), expected);
    }
    // 以后新增的原因，旧版本读成“不认识”，不会解码失败。
    let later: MicEndReason = serde_json::from_value(json!("macSleeping")).unwrap();
    assert_eq!(later, MicEndReason::Unknown);
}

#[test]
fn what_a_mac_can_do_is_told_apart_by_its_snapshot() {
    let old = json!({"revision": 1, "cmuxAvailable": true, "inputAllowed": true, "workspaces": []});
    let mut new = old.clone();
    new["foldersSupported"] = json!(true);
    new["manageSupported"] = json!(true);

    let old_mac: ch_proto::Snapshot = decode(old.to_string().as_bytes()).unwrap();
    let new_mac: ch_proto::Snapshot = decode(new.to_string().as_bytes()).unwrap();

    // 旧版的 Mac 端收到不认识的请求不会应答，手机要先看这一项，不能靠等超时。
    assert!(!old_mac.folders_supported && !old_mac.manage_supported);
    assert!(new_mac.folders_supported && new_mac.manage_supported);
}

#[test]
fn an_audio_frame_has_a_fixed_binary_layout() {
    use ch_proto::{AUDIO_FRAME_BYTES, AUDIO_FRAME_SAMPLES, decode_audio, encode_audio};
    let mut samples = [0i16; AUDIO_FRAME_SAMPLES];
    samples[0] = 1;
    samples[1] = -2;
    samples[479] = 0x1234;

    let bytes = encode_audio(0x0102_0304, &samples);

    assert_eq!(bytes.len(), AUDIO_FRAME_BYTES);
    assert_eq!(AUDIO_FRAME_BYTES, 965);
    // 类型 0x01，序号大端，样本小端。
    assert_eq!(
        bytes[..9],
        [0x01, 0x01, 0x02, 0x03, 0x04, 0x01, 0x00, 0xFE, 0xFF]
    );
    assert_eq!(bytes[963..], [0x34, 0x12]);
    assert_eq!(decode_audio(&bytes), Some((0x0102_0304, samples)));
}

#[test]
fn only_an_exact_audio_frame_is_taken_as_audio() {
    use ch_proto::{AUDIO_FRAME_SAMPLES, decode_audio, encode_audio};
    let frame = encode_audio(7, &[3i16; AUDIO_FRAME_SAMPLES]);

    assert_eq!(decode_audio(&frame[..964]), None, "短一个字节");
    assert_eq!(
        decode_audio(&[frame.clone(), vec![0]].concat()),
        None,
        "长一个字节"
    );
    let mut other_kind = frame.clone();
    other_kind[0] = 0x02;
    assert_eq!(decode_audio(&other_kind), None, "别的二进制类型");
    assert_eq!(decode_audio(&[]), None);
    // JSON 信息以花括号开头，不会被当成音频；音频帧也解不成 JSON。
    let json = encode(&ClientFrame::Request {
        id: 1,
        request: Request::Ping,
    });
    assert_eq!(decode_audio(&json), None);
    assert!(decode::<ClientFrame>(&frame).is_err());
}
