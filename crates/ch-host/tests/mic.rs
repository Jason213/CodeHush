//! 麦克风会话的端到端测试：手机端的连接经内存承载连到 Mac 端服务，系统能力用替身。

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use ch_channel::{Identity, memory_pair};
use ch_client::PhoneClient;
use ch_cmux::SessionDirectory;
use ch_cmux::testing::FakeCmux;
use ch_host::testing::FakeMic;
use ch_host::{HostKey, HostService, PairedDevices, TalkShortcut};
use ch_proto::{ErrorCode, Event, MicEndReason, MicKey, Request, Response, TalkPhase};

const TALK: HostKey = HostKey::Talk(TalkShortcut::RIGHT_COMMAND);

struct World {
    host: Arc<HostService<FakeCmux>>,
    mic: Arc<FakeMic>,
}

async fn world(with_mic: bool) -> World {
    let cmux = Arc::new(FakeCmux::new());
    let directory = Arc::new(SessionDirectory::new(cmux.clone()));
    directory.refresh_all().await;
    let host = HostService::new(
        cmux,
        directory,
        Identity::generate().unwrap(),
        PairedDevices::in_memory(),
    );
    let mic = FakeMic::new();
    if with_mic {
        host.enable_mic(mic.clone());
    }
    World { host, mic }
}

impl World {
    async fn phone(&self) -> (PhoneClient, Identity) {
        let identity = Identity::generate().unwrap();
        let payload = self.host.issue_pairing("Mac", None);
        let (a, b) = memory_pair();
        tokio::spawn(self.host.clone().serve(b));
        let client = PhoneClient::pair(a, &identity, &payload, "手机")
            .await
            .unwrap();
        (client, identity)
    }
}

fn frame(tag: i16) -> [i16; 480] {
    [tag; 480]
}

fn talk(phase: TalkPhase) -> Request {
    Request::MicTalk { phase }
}

fn code(response: Response) -> ErrorCode {
    match response {
        Response::Error { code, .. } => code,
        other => panic!("应当是错误应答，实际是 {other:?}"),
    }
}

/// 让两端把已经发出的信息处理完。
async fn settle() {
    tokio::time::sleep(Duration::from_millis(50)).await;
}

#[tokio::test(start_paused = true)]
async fn audio_and_talk_requests_reach_the_mac_in_the_order_they_were_sent() {
    let world = world(true).await;
    let (phone, _) = world.phone().await;

    assert_eq!(
        phone.request_in_order(Request::MicStart).await.unwrap(),
        Response::Done
    );
    phone.send_audio(0, &frame(9));
    assert_eq!(
        phone
            .request_in_order(talk(TalkPhase::Begin))
            .await
            .unwrap(),
        Response::Done
    );
    for (sequence, tag) in [1, 2, 3].into_iter().enumerate() {
        phone.send_audio(sequence as u32, &frame(tag));
    }
    assert_eq!(
        phone.request_in_order(talk(TalkPhase::End)).await.unwrap(),
        Response::Done
    );
    phone.send_audio(3, &frame(4));
    settle().await;

    assert_eq!(
        world.mic.played(),
        [1, 2, 3],
        "开始之前和结束之后的帧不播放"
    );
    assert_eq!(world.mic.keys(), [TALK, TALK]);
}

#[tokio::test(start_paused = true)]
async fn while_the_end_key_waits_for_the_tail_the_mac_still_reads_and_answers() {
    let world = world(true).await;
    let (phone, _) = world.phone().await;
    let phone = Arc::new(phone);
    phone.request_in_order(Request::MicStart).await.unwrap();
    phone
        .request_in_order(talk(TalkPhase::Begin))
        .await
        .unwrap();
    phone.send_audio(0, &frame(1));
    settle().await;
    // 输出里还有 1 秒没播：结束的按键要等 1.3 秒。
    world.mic.unread.store(48_000, Ordering::Relaxed);

    let ending = tokio::spawn({
        let phone = phone.clone();
        async move { phone.request_in_order(talk(TalkPhase::End)).await.unwrap() }
    });
    settle().await;
    phone.send_audio(1, &frame(2));
    let ping = tokio::time::timeout(Duration::from_millis(200), phone.request(Request::Ping)).await;

    assert_eq!(
        ping.unwrap().unwrap(),
        Response::Pong,
        "等尾音期间探测照常应答"
    );
    assert!(!ending.is_finished(), "尾音没播完，结束还不能应答");
    assert_eq!(world.mic.played(), [1, 2], "等尾音期间到的帧照常播放");
    assert_eq!(world.mic.keys(), [TALK]);
    assert_eq!(ending.await.unwrap(), Response::Done);
    assert_eq!(world.mic.keys(), [TALK, TALK]);
}

#[tokio::test(start_paused = true)]
async fn the_snapshot_says_whether_this_mac_has_the_microphone_feature() {
    let with = world(true).await;
    let (phone, _) = with.phone().await;
    let Response::Snapshot(snapshot) = phone.request(Request::GetSnapshot).await.unwrap() else {
        panic!("应返回快照");
    };
    assert!(snapshot.mic_supported);

    let without = world(false).await;
    let (phone, _) = without.phone().await;
    let Response::Snapshot(snapshot) = phone.request(Request::GetSnapshot).await.unwrap() else {
        panic!("应返回快照");
    };
    assert!(!snapshot.mic_supported);
    for request in [
        Request::MicStart,
        talk(TalkPhase::Begin),
        Request::MicKey {
            key: MicKey::Return,
        },
    ] {
        assert_eq!(
            code(phone.request(request).await.unwrap()),
            ErrorCode::MicUnavailable
        );
    }
    phone.send_audio(0, &frame(1));
    settle().await;
    assert_eq!(
        phone.request(Request::Ping).await.unwrap(),
        Response::Pong,
        "音频帧被忽略，连接不受影响"
    );
}

#[tokio::test(start_paused = true)]
async fn the_connection_that_lost_the_microphone_is_told_why() {
    let world = world(true).await;
    let (first, _) = world.phone().await;
    let (second, _) = world.phone().await;
    let mut ended = first.mic_events();
    first.request_in_order(Request::MicStart).await.unwrap();
    first
        .request_in_order(talk(TalkPhase::Begin))
        .await
        .unwrap();

    assert_eq!(
        second.request_in_order(Request::MicStart).await.unwrap(),
        Response::Done
    );

    assert_eq!(
        ended.recv().await.unwrap(),
        Event::MicEnded {
            reason: MicEndReason::TakenOver
        }
    );
    assert_eq!(
        world.mic.keys(),
        [TALK, TALK],
        "被接管的那一轮由 Mac 补发结束"
    );
    assert_eq!(
        code(first.request_in_order(talk(TalkPhase::End)).await.unwrap()),
        ErrorCode::MicNotHeld
    );
}

#[tokio::test(start_paused = true)]
async fn a_phone_that_disconnects_while_talking_has_its_round_closed() {
    let world = world(true).await;
    let (phone, _) = world.phone().await;
    phone.request_in_order(Request::MicStart).await.unwrap();
    phone
        .request_in_order(talk(TalkPhase::Begin))
        .await
        .unwrap();

    drop(phone);
    settle().await;

    assert_eq!(world.mic.keys(), [TALK, TALK]);
    assert_eq!(world.mic.open.load(Ordering::Relaxed), 0, "输出已经关闭");
    let holder = world.host.mic_holder().unwrap();
    assert_eq!(*holder.borrow(), None);
}

#[tokio::test(start_paused = true)]
async fn revoking_the_pairing_ends_the_round_without_posting_a_key() {
    let world = world(true).await;
    let (phone, identity) = world.phone().await;
    phone.request_in_order(Request::MicStart).await.unwrap();
    phone
        .request_in_order(talk(TalkPhase::Begin))
        .await
        .unwrap();

    world.host.revoke(identity.device_id).unwrap();
    settle().await;

    assert_eq!(world.mic.keys(), [TALK], "配对被撤销后不再替它发键");
    assert_eq!(world.mic.open.load(Ordering::Relaxed), 0);
}

#[tokio::test(start_paused = true)]
async fn editing_keys_work_without_holding_the_microphone() {
    let world = world(true).await;
    let (phone, _) = world.phone().await;

    let reply = phone
        .request(Request::MicKey {
            key: MicKey::Backspace,
        })
        .await
        .unwrap();

    assert_eq!(reply, Response::Done);
    assert_eq!(world.mic.keys(), [HostKey::Backspace]);
    world.host.set_input_allowed(false);
    let refused = phone
        .request(Request::MicKey {
            key: MicKey::Return,
        })
        .await
        .unwrap();
    assert_eq!(code(refused), ErrorCode::InputDisabled);
}
