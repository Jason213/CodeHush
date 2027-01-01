//! 手机端麦克风状态机的测试：真实的 Mac 端服务(系统能力用替身)经内存承载相连，采集用替身。

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ch_channel::{Carrier, CarrierError, DeviceId, Identity, MemoryCarrier, memory_pair};
use ch_client::{
    Capture, CaptureError, FRAME_SAMPLES, FrameSink, Mic, MicLink, MicPhase, MicState, PhoneClient,
};
use ch_cmux::SessionDirectory;
use ch_cmux::testing::FakeCmux;
use ch_host::testing::FakeMic;
use ch_host::{HostKey, HostService, KeyRefusal, PairedDevices, TalkShortcut};
use ch_proto::{MicKey, Request, Response};

const TALK: HostKey = HostKey::Talk(TalkShortcut::RIGHT_COMMAND);

/// 采集的替身：测试往里塞帧，并能看到它是否在采集。
#[derive(Default)]
struct Probe {
    sink: Mutex<Option<FrameSink>>,
    refuse: Mutex<Option<CaptureError>>,
    starts: AtomicUsize,
    /// 一开始采集就立刻交出的帧。
    opening: Mutex<Vec<i16>>,
}

struct FakeCapture(Arc<Probe>);

impl Capture for FakeCapture {
    fn start(&mut self, mut sink: FrameSink) -> Result<(), CaptureError> {
        if let Some(error) = *self.0.refuse.lock().unwrap() {
            return Err(error);
        }
        self.0.starts.fetch_add(1, Ordering::Relaxed);
        for tag in self.0.opening.lock().unwrap().drain(..) {
            sink([tag; FRAME_SAMPLES]);
        }
        *self.0.sink.lock().unwrap() = Some(sink);
        Ok(())
    }

    fn stop(&mut self) {
        *self.0.sink.lock().unwrap() = None;
    }
}

impl Probe {
    fn capturing(&self) -> bool {
        self.sink.lock().unwrap().is_some()
    }

    /// 采到一帧，第一个样本是 `tag`。声音处理用“原声”，样本原样送出。
    fn frame(&self, tag: i16) {
        if let Some(sink) = self.sink.lock().unwrap().as_mut() {
            sink([tag; FRAME_SAMPLES]);
        }
    }
}

/// 会话层的替身：正在用的连接，和已配对的是哪一台 Mac。
struct Link(Mutex<Option<Arc<PhoneClient>>>, Mutex<Option<DeviceId>>);

impl MicLink for Link {
    fn client(&self) -> Option<Arc<PhoneClient>> {
        self.0.lock().unwrap().clone()
    }

    fn mac(&self) -> Option<DeviceId> {
        *self.1.lock().unwrap()
    }
}

/// 手机一侧的承载，可以让 Mac 发来的东西先压着不到，像网络卡住了一样；手机发出去的照常到达。
struct Stalling {
    inner: MemoryCarrier,
    stalled: Arc<AtomicBool>,
}

impl Carrier for Stalling {
    async fn send(&mut self, frame: Vec<u8>) -> Result<(), CarrierError> {
        self.inner.send(frame).await
    }

    async fn recv(&mut self) -> Result<Vec<u8>, CarrierError> {
        while self.stalled.load(Ordering::Relaxed) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        self.inner.recv().await
    }
}

struct World {
    host: Arc<HostService<FakeCmux>>,
    mac: Arc<FakeMic>,
    probe: Arc<Probe>,
    link: Arc<Link>,
    mic: Mic,
    old_mac: AtomicBool,
    identity: Identity,
}

async fn connect_as(host: &Arc<HostService<FakeCmux>>, identity: &Identity) -> Arc<PhoneClient> {
    let payload = host.issue_pairing("Mac", None);
    let (a, b) = memory_pair();
    tokio::spawn(host.clone().serve(b));
    Arc::new(
        PhoneClient::pair(a, identity, &payload, "手机")
            .await
            .unwrap(),
    )
}

async fn connect(host: &Arc<HostService<FakeCmux>>) -> Arc<PhoneClient> {
    connect_as(host, &Identity::generate().unwrap()).await
}

async fn world_with(mac_has_mic: bool) -> World {
    let cmux = Arc::new(FakeCmux::new());
    let directory = Arc::new(SessionDirectory::new(cmux.clone()));
    directory.refresh_all().await;
    let host = HostService::new(
        cmux,
        directory,
        Identity::generate().unwrap(),
        PairedDevices::in_memory(),
    );
    let mac = FakeMic::new();
    if mac_has_mic {
        host.enable_mic(mac.clone());
    }
    let identity = Identity::generate().unwrap();
    let client = connect_as(&host, &identity).await;
    // 等第一份快照到，状态机靠它知道 Mac 端有没有麦克风功能。
    let mut snapshots = client.snapshots();
    snapshots.wait_for(Option::is_some).await.unwrap();
    let probe = Arc::new(Probe::default());
    let link = Arc::new(Link(
        Mutex::new(Some(client)),
        Mutex::new(Some(DeviceId::random())),
    ));
    let mic = Mic::start(link.clone(), Box::new(FakeCapture(probe.clone())));
    // 用“原声”预设：帧原样通过，测试才能靠样本值认出每一帧。
    mic.set_preset(ch_client::Preset::Raw);
    World {
        host,
        mac,
        probe,
        link,
        mic,
        old_mac: AtomicBool::new(!mac_has_mic),
        identity,
    }
}

async fn world() -> World {
    world_with(true).await
}

impl World {
    fn state(&self) -> MicState {
        self.mic.state().borrow().clone()
    }

    async fn until(&self, phase: MicPhase) {
        let mut state = self.mic.state();
        tokio::time::timeout(
            Duration::from_secs(30),
            state.wait_for(|state| state.phase == phase),
        )
        .await
        .unwrap_or_else(|_| panic!("没有等到 {phase:?}，现在是 {:?}", self.state()))
        .unwrap();
    }

    /// 按下，并一直采到“正在收音”。返回这期间采到的帧数。
    async fn talk(&self) -> i16 {
        self.mic.press();
        settle().await;
        let mut tag = 0;
        while self.state().phase != MicPhase::Talking {
            tag += 1;
            assert!(tag < 100, "迟迟没有进入收音：{:?}", self.state());
            self.probe.frame(tag);
            settle().await;
        }
        tag
    }
}

/// 让两端把已经发出的东西处理完。
async fn settle() {
    tokio::time::sleep(Duration::from_millis(5)).await;
}

#[tokio::test(start_paused = true)]
async fn hold_to_talk_sends_what_was_captured_between_the_two_keys() {
    let world = world().await;

    let opening = world.talk().await;
    assert!(world.probe.capturing());
    assert_eq!(world.mac.keys(), [TALK]);
    world.probe.frame(50);
    world.probe.frame(51);
    world.mic.release();
    world.until(MicPhase::Ending).await;
    world.probe.frame(52);
    world.until(MicPhase::Standby).await;

    assert!(!world.probe.capturing(), "Mac 应答之后才停止采集");
    assert_eq!(world.mac.keys(), [TALK, TALK]);
    // 等“开始”的应答时采到的开头没有丢，松开之后的尾音也送到了。
    let mut expected: Vec<i16> = (1..=opening).collect();
    expected.extend([50, 51, 52]);
    assert_eq!(world.mac.played(), expected);
    assert_eq!(world.state().notice, None);
    assert_eq!(world.state().level, 0.0);
}

#[tokio::test(start_paused = true)]
async fn releasing_before_anything_was_sent_posts_no_key() {
    let world = world().await;

    world.mic.press();
    settle().await;
    assert_eq!(world.state().phase, MicPhase::Starting);
    world.mic.release();
    world.until(MicPhase::Standby).await;
    settle().await;

    assert!(!world.probe.capturing());
    assert_eq!(world.mac.keys(), [HostKey::Return; 0]);
}

#[tokio::test(start_paused = true)]
async fn a_microphone_that_delivers_nothing_gives_up_after_a_second_and_a_half() {
    let world = world().await;

    world.mic.press();
    tokio::time::sleep(Duration::from_millis(1400)).await;
    assert_eq!(world.state().phase, MicPhase::Starting);
    tokio::time::sleep(Duration::from_millis(200)).await;

    assert_eq!(world.state().phase, MicPhase::Standby);
    assert_eq!(
        world.state().notice.as_deref(),
        Some("没有采集到声音，请重试")
    );
    assert!(!world.probe.capturing());
    assert_eq!(world.mac.keys(), [HostKey::Return; 0]);
}

#[tokio::test(start_paused = true)]
async fn a_refused_start_key_stops_the_capture_and_plays_nothing() {
    let world = world().await;
    world.mac.refuse(Some(KeyRefusal::ScreenLocked));

    world.mic.press();
    settle().await;
    world.probe.frame(1);
    world.until(MicPhase::Standby).await;

    assert_eq!(world.state().notice.as_deref(), Some("Mac 已锁屏"));
    assert!(!world.probe.capturing());
    assert_eq!(world.mac.played(), [0i16; 0]);
}

#[tokio::test(start_paused = true)]
async fn letting_go_while_the_start_is_in_flight_still_posts_a_matching_pair() {
    let world = world().await;

    world.mic.press();
    settle().await;
    // 第一帧一到就发“开始”；应答回来之前松开。
    world.probe.frame(1);
    world.mic.release();
    world.until(MicPhase::Standby).await;

    assert_eq!(world.mac.keys(), [TALK, TALK], "开始和结束成对");
    assert!(!world.probe.capturing());
}

#[tokio::test(start_paused = true)]
async fn a_press_during_the_ending_waits_its_turn_and_is_dropped_if_released_first() {
    let world = world().await;
    world.talk().await;
    // 让结束的按键等 1.3 秒，留出再按一次的时间。
    world.mac.unread.store(48_000, Ordering::Relaxed);

    // 等待期间按下又松开：作废。
    world.mic.release();
    world.until(MicPhase::Ending).await;
    world.mic.press();
    world.mic.release();
    world.until(MicPhase::Standby).await;
    settle().await;
    assert_eq!(world.mac.keys(), [TALK, TALK]);
    assert!(!world.probe.capturing());

    // 等待期间按下并一直按着：上一轮结束后开始新的一轮。
    world.talk().await;
    world.mic.release();
    world.until(MicPhase::Ending).await;
    world.mic.press();
    world.until(MicPhase::Starting).await;
    assert_eq!(world.mac.keys().len(), 4, "上一轮的结束已经发出");
    world.probe.frame(1);
    world.until(MicPhase::Talking).await;
    assert_eq!(world.mac.keys().len(), 5);
}

#[tokio::test(start_paused = true)]
async fn leaving_the_page_stops_the_capture_at_once_and_closes_the_round() {
    let world = world().await;
    world.talk().await;

    world.mic.cancel();
    settle().await;

    assert!(!world.probe.capturing(), "不等 Mac 应答就停止采集");
    assert_eq!(world.state().phase, MicPhase::Standby);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(world.mac.keys(), [TALK, TALK], "已经开始的一轮补发了结束");
    assert_eq!(
        world.mac.open.load(Ordering::Relaxed),
        1,
        "只是取消，Mac 上的麦克风还留着"
    );

    // 离开麦克风模式才释放。
    world.mic.leave();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(world.mac.open.load(Ordering::Relaxed), 0);
}

#[tokio::test(start_paused = true)]
async fn a_capture_that_goes_silent_ends_the_round_with_a_notice() {
    let world = world().await;
    world.talk().await;

    tokio::time::sleep(Duration::from_millis(1600)).await;
    world.until(MicPhase::Standby).await;

    assert_eq!(
        world.state().notice.as_deref(),
        Some("系统音频中断了收音。")
    );
    assert_eq!(world.mac.keys(), [TALK, TALK]);
    assert!(!world.probe.capturing());
}

#[tokio::test(start_paused = true)]
async fn being_taken_over_stops_the_capture_and_the_next_press_takes_it_back() {
    let world = world().await;
    world.talk().await;
    let other = connect(&world.host).await;

    assert_eq!(
        other.request_in_order(Request::MicStart).await.unwrap(),
        Response::Done
    );
    world.until(MicPhase::Standby).await;

    assert!(!world.probe.capturing());
    assert!(
        world
            .state()
            .notice
            .is_some_and(|notice| notice.contains("后来连接的手机"))
    );
    let keys = world.mac.keys().len();
    world.talk().await;
    assert_eq!(world.mac.keys().len(), keys + 1, "重新接管后开始了新的一轮");
}

#[tokio::test(start_paused = true)]
async fn a_dropped_connection_stops_the_capture() {
    let world = world().await;
    world.talk().await;

    // Mac 撤销配对并断开这条连接。
    world.host.revoke(world.identity.device_id).unwrap();
    world.until(MicPhase::Standby).await;
    world.link.0.lock().unwrap().take();

    assert!(!world.probe.capturing());
    assert_eq!(world.state().notice.as_deref(), Some("与 Mac 的连接已中断"));
    world.mic.press();
    settle().await;
    assert_eq!(world.state().notice.as_deref(), Some("还没有连上 Mac"));
}

#[tokio::test(start_paused = true)]
async fn without_permission_nothing_is_asked_of_the_mac() {
    let world = world().await;
    *world.probe.refuse.lock().unwrap() = Some(CaptureError::PermissionDenied);

    world.mic.press();
    settle().await;

    assert_eq!(world.state().phase, MicPhase::Standby);
    assert_eq!(
        world.state().notice.as_deref(),
        Some("没有麦克风权限，请在系统设置中允许访问。")
    );
    assert_eq!(
        world.mac.open.load(Ordering::Relaxed),
        0,
        "没有向 Mac 申请麦克风"
    );
}

#[tokio::test(start_paused = true)]
async fn an_old_mac_is_recognised_before_anything_is_captured() {
    let world = world_with(false).await;
    assert!(world.old_mac.load(Ordering::Relaxed));

    world.mic.press();
    settle().await;

    assert_eq!(world.probe.starts.load(Ordering::Relaxed), 0, "不开始采集");
    assert!(
        world
            .state()
            .notice
            .is_some_and(|notice| notice.contains("版本过旧"))
    );
}

#[tokio::test(start_paused = true)]
async fn the_microphone_is_requested_once_and_kept_for_later_rounds() {
    let world = world().await;

    world.talk().await;
    world.mic.release();
    world.until(MicPhase::Standby).await;
    world.talk().await;
    world.mic.release();
    world.until(MicPhase::Standby).await;

    assert_eq!(world.mac.keys().len(), 4);
    assert_eq!(
        world.mac.open.load(Ordering::Relaxed),
        1,
        "两轮之间输出一直开着"
    );
    assert_eq!(
        world.mac.cleared.load(Ordering::Relaxed),
        2,
        "每一轮开始时清一次残留"
    );
}

#[tokio::test(start_paused = true)]
async fn editing_keys_go_to_the_mac_and_refusals_come_back_as_text() {
    let world = world().await;

    assert_eq!(world.mic.key(MicKey::Return).await, Ok(()));
    assert_eq!(world.mac.keys(), [HostKey::Return]);
    world.host.set_input_allowed(false);
    assert_eq!(
        world.mic.key(MicKey::Backspace).await,
        Err("Mac 已关闭手机输入".to_owned())
    );
}

#[tokio::test(start_paused = true)]
async fn leaving_before_the_mac_answered_the_request_still_releases_the_microphone() {
    let world = world().await;

    // 按下后马上离开：申请已经发出，应答还没回来。
    world.mic.press();
    world.mic.leave();
    tokio::time::sleep(Duration::from_millis(200)).await;

    assert!(!world.probe.capturing());
    assert_eq!(
        world.mac.open.load(Ordering::Relaxed),
        0,
        "迟到的申请没有让 Mac 一直开着输出"
    );
    assert_eq!(*world.host.mic_holder().unwrap().borrow(), None);
}

#[tokio::test(start_paused = true)]
async fn a_connection_replaced_by_the_session_layer_stops_the_capture() {
    let world = world().await;
    world.talk().await;

    // 会话层探测超时后换了一条连接；旧连接自己还没有报告关闭。
    let replacement = connect(&world.host).await;
    *world.link.0.lock().unwrap() = Some(replacement);
    for _ in 0..80 {
        world.probe.frame(1);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    assert!(!world.probe.capturing(), "不在一条被放弃的连接上继续采集");
    assert_eq!(world.state().phase, MicPhase::Standby);
    assert_eq!(world.state().notice.as_deref(), Some("与 Mac 的连接已中断"));
}

#[tokio::test(start_paused = true)]
async fn without_a_connection_nothing_is_captured_and_keys_are_refused() {
    let world = world().await;
    world.link.0.lock().unwrap().take();

    world.mic.press();
    settle().await;

    assert_eq!(world.probe.starts.load(Ordering::Relaxed), 0);
    assert_eq!(world.state().notice.as_deref(), Some("还没有连上 Mac"));
    assert_eq!(
        world.mic.key(MicKey::Return).await,
        Err("还没有连上 Mac".to_owned())
    );
}

// ---- 持续收音 ----

impl World {
    /// 进入持续收音，等到可以点按钮。
    async fn continuous(&self) {
        self.mic.set_continuous(true);
        let mut state = self.mic.state();
        tokio::time::timeout(Duration::from_secs(5), state.wait_for(|state| state.ready))
            .await
            .unwrap_or_else(|_| panic!("没有进入持续收音：{:?}", self.state()))
            .unwrap();
    }

    /// 连续采若干帧，每帧隔 10 毫秒。
    async fn feed(&self, count: usize, tag: i16) {
        for _ in 0..count {
            self.probe.frame(tag);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn continuous_mode_captures_nothing_until_someone_needs_it() {
    let world = world().await;

    world.continuous().await;

    let state = world.state();
    assert!(state.continuous && !state.demand);
    assert_eq!(state.phase, MicPhase::Standby);
    assert!(!world.probe.capturing(), "没人需要时麦克风是关着的");
    assert_eq!(world.mac.keys(), [TALK; 0]);
    assert_eq!(
        world.mac.open.load(Ordering::Relaxed),
        1,
        "Mac 上的麦克风已经持有"
    );
}

#[tokio::test(start_paused = true)]
async fn an_app_reading_the_device_starts_and_stops_the_capture() {
    let world = world().await;
    world.continuous().await;

    world.mac.set_input_in_use(true);
    settle().await;
    assert!(world.probe.capturing());
    assert!(world.state().demand);
    assert_eq!(
        world.state().phase,
        MicPhase::Standby,
        "没有在说话，只是有应用在读取"
    );
    world.feed(15, 3).await;
    settle().await;
    assert_eq!(world.mac.played().len(), 15);
    world.mac.set_input_in_use(false);
    settle().await;

    assert!(!world.probe.capturing());
    assert_eq!(world.state().level, 0.0);
    assert_eq!(world.mac.keys(), [TALK; 0], "按需采集不发快捷键");
}

#[tokio::test(start_paused = true)]
async fn the_button_starts_and_stops_talking_with_one_key_each() {
    let world = world().await;
    world.continuous().await;

    world.mic.toggle();
    settle().await;
    assert!(world.probe.capturing(), "不等应答就先采集");
    world.until(MicPhase::Talking).await;
    assert_eq!(world.mac.keys(), [TALK]);
    world.feed(15, 4).await;
    world.mic.toggle();
    settle().await;
    assert!(world.probe.capturing(), "Mac 还在等尾音，继续采集");
    world.probe.frame(5);
    world.until(MicPhase::Standby).await;

    assert!(!world.probe.capturing());
    assert_eq!(world.mac.keys(), [TALK, TALK]);
    assert_eq!(
        world.mac.played().last(),
        Some(&5),
        "停止之后到的尾音也送到了"
    );
}

#[tokio::test(start_paused = true)]
async fn the_keyboard_shortcut_on_the_mac_drives_the_phone() {
    let world = world().await;
    world.continuous().await;

    world.mac.press_shortcut();
    world.until(MicPhase::Talking).await;
    assert!(world.probe.capturing());
    world.feed(15, 6).await;
    world.mac.press_shortcut();
    world.until(MicPhase::Standby).await;

    assert!(!world.probe.capturing());
    assert_eq!(world.mac.played().len(), 15);
    // 开始那一次焦点应用自己收到了；结束那一次被拦下，等尾音播完由 Mac 补发。
    assert_eq!(world.mac.keys(), [TALK]);
}

#[tokio::test(start_paused = true)]
async fn talking_and_an_app_reading_are_independent_reasons_to_capture() {
    let world = world().await;
    world.continuous().await;
    world.mac.set_input_in_use(true);
    settle().await;
    world.mic.toggle();
    world.until(MicPhase::Talking).await;
    world.feed(12, 1).await;

    world.mic.toggle();
    world.until(MicPhase::Standby).await;
    assert!(
        world.probe.capturing(),
        "停止说话之后，应用还在读取，继续采集"
    );
    world.mac.set_input_in_use(false);
    settle().await;

    assert!(!world.probe.capturing());
}

#[tokio::test(start_paused = true)]
async fn a_refused_start_puts_the_button_back_and_stops_the_capture() {
    let world = world().await;
    world.continuous().await;
    world.mac.refuse(Some(KeyRefusal::ScreenLocked));

    world.mic.toggle();
    settle().await;

    let state = world.state();
    assert_eq!(state.notice.as_deref(), Some("Mac 已锁屏"));
    assert_eq!(state.phase, MicPhase::Standby);
    assert!(state.ready, "可以再点");
    assert!(!world.probe.capturing());
    assert_eq!(world.mac.played(), [0i16; 0]);
}

#[tokio::test(start_paused = true)]
async fn a_microphone_that_cannot_start_leaves_continuous_mode_and_closes_the_round() {
    let world = world().await;
    world.continuous().await;
    *world.probe.refuse.lock().unwrap() = Some(CaptureError::Failed);

    // Mac 键盘上开始了听写，手机却打不开麦克风：退出持续收音，由 Mac 把听写关掉。
    world.mac.press_shortcut();
    tokio::time::sleep(Duration::from_millis(100)).await;

    assert!(!world.state().continuous);
    assert_eq!(
        world.state().notice.as_deref(),
        Some("无法启动麦克风，请重试")
    );
    assert_eq!(world.mac.keys(), [TALK]);
}

/// 手机打不开麦克风时，点“开始说话”不能让 Mac 白白开关一次听写。
#[tokio::test(start_paused = true)]
async fn the_button_asks_the_mac_only_after_the_microphone_started() {
    let world = world().await;
    world.continuous().await;
    *world.probe.refuse.lock().unwrap() = Some(CaptureError::PermissionDenied);

    world.mic.toggle();
    tokio::time::sleep(Duration::from_millis(100)).await;

    assert_eq!(world.mac.keys(), []);
    assert!(!world.state().continuous);
    assert_eq!(
        world.state().notice.as_deref(),
        Some("没有麦克风权限，请在系统设置中允许访问。")
    );
}

#[tokio::test(start_paused = true)]
async fn a_capture_that_goes_silent_leaves_continuous_mode() {
    let world = world().await;
    world.continuous().await;
    world.mac.set_input_in_use(true);
    settle().await;
    world.feed(5, 1).await;

    tokio::time::sleep(Duration::from_millis(1600)).await;

    assert!(!world.state().continuous);
    assert_eq!(
        world.state().notice.as_deref(),
        Some("系统音频中断了收音。")
    );
    assert!(!world.probe.capturing());
}

#[tokio::test(start_paused = true)]
async fn leaving_the_page_ends_continuous_mode_and_releases_the_mac() {
    let world = world().await;
    world.continuous().await;
    world.mic.toggle();
    world.until(MicPhase::Talking).await;

    world.mic.leave();
    tokio::time::sleep(Duration::from_millis(100)).await;

    assert!(!world.state().continuous);
    assert!(!world.probe.capturing());
    assert_eq!(world.mac.keys(), [TALK, TALK], "开着的一轮由 Mac 收尾");
    assert_eq!(world.mac.open.load(Ordering::Relaxed), 0);
    assert_eq!(world.mac.watched(), None, "不再监听键盘");
}

#[tokio::test(start_paused = true)]
async fn continuous_mode_comes_back_after_a_short_disconnection() {
    let world = world().await;
    world.continuous().await;

    // 断线：会话层先拿不到连接，过一会儿又连上了。
    *world.link.0.lock().unwrap() = None;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(world.state().continuous, "还在等着恢复");
    assert!(!world.state().ready);
    assert_eq!(
        world.state().notice.as_deref(),
        Some("正在重连，连上后恢复持续收音模式")
    );
    let again = connect(&world.host).await;
    again.snapshots().wait_for(Option::is_some).await.unwrap();
    *world.link.0.lock().unwrap() = Some(again);
    tokio::time::sleep(Duration::from_secs(1)).await;

    assert!(world.state().ready);
    assert_eq!(world.state().notice, None);
    world.mac.set_input_in_use(true);
    settle().await;
    assert!(world.probe.capturing());
}

#[tokio::test(start_paused = true)]
async fn continuous_mode_does_not_come_back_after_five_minutes_or_after_leaving() {
    let world = world().await;
    world.continuous().await;
    let client = world.link.0.lock().unwrap().take();
    tokio::time::sleep(Duration::from_secs(301)).await;
    assert!(!world.state().continuous);
    *world.link.0.lock().unwrap() = client;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!world.state().continuous, "超过期限不再自动恢复");

    // 等待恢复期间离开页面，也不再恢复。
    let world = self::world().await;
    world.continuous().await;
    let client = world.link.0.lock().unwrap().take();
    tokio::time::sleep(Duration::from_secs(1)).await;
    world.mic.leave();
    *world.link.0.lock().unwrap() = client;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!world.state().continuous);
}

#[tokio::test(start_paused = true)]
async fn hold_to_talk_still_works_after_leaving_continuous_mode() {
    let world = world().await;
    world.continuous().await;
    world.mic.press();
    settle().await;
    assert!(!world.probe.capturing(), "持续收音时没有按住说话");

    world.mic.set_continuous(false);
    settle().await;
    world.talk().await;
    world.mic.release();
    world.until(MicPhase::Standby).await;

    assert_eq!(world.mac.keys(), [TALK, TALK]);
}

#[tokio::test(start_paused = true)]
async fn continuous_mode_never_moves_on_to_another_mac() {
    // Mac 撤销了配对，手机回到未配对，5 分钟之内又配上了另一台。
    let world = world().await;
    world.continuous().await;
    *world.link.0.lock().unwrap() = None;
    *world.link.1.lock().unwrap() = None;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!world.state().continuous, "没有配对就不再等着恢复");
    assert_eq!(world.state().notice, None);

    // 直接换成了另一台，中间没有看到“未配对”。
    let world = self::world().await;
    world.continuous().await;
    let client = world.link.0.lock().unwrap().take();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(world.state().continuous);
    *world.link.1.lock().unwrap() = Some(DeviceId::random());
    *world.link.0.lock().unwrap() = client;
    tokio::time::sleep(Duration::from_secs(2)).await;

    assert!(!world.state().continuous, "不能自己开始向另一台 Mac 送声音");
    world.mac.set_input_in_use(true);
    settle().await;
    assert!(!world.probe.capturing());
}

#[tokio::test(start_paused = true)]
async fn the_opening_is_sent_as_soon_as_the_mac_agrees() {
    let world = world().await;
    world.continuous().await;

    // 两帧在 Mac 应答之前就采到了。
    *world.probe.opening.lock().unwrap() = vec![1, 2];
    world.mic.toggle();
    world.until(MicPhase::Talking).await;
    // 之后一帧也没有再采到，就点了停止。
    world.mic.toggle();
    world.until(MicPhase::Standby).await;

    assert_eq!(world.mac.played(), [1, 2], "开头已经采到的不能丢");
}

#[tokio::test(start_paused = true)]
async fn a_request_that_was_never_answered_does_not_leave_the_mac_holding_the_microphone() {
    for continuous in [false, true] {
        let world = world().await;
        let stalled = Arc::new(AtomicBool::new(false));
        let (a, b) = memory_pair();
        tokio::spawn(world.host.clone().serve(b));
        let carrier = Stalling {
            inner: a,
            stalled: stalled.clone(),
        };
        let payload = world.host.issue_pairing("Mac", None);
        let client = PhoneClient::pair(carrier, &world.identity, &payload, "手机")
            .await
            .unwrap();
        client.snapshots().wait_for(Option::is_some).await.unwrap();
        *world.link.0.lock().unwrap() = Some(Arc::new(client));
        let holder = world.host.mic_holder().unwrap();
        stalled.store(true, Ordering::Relaxed);

        // Mac 收到了申请，也给了，应答却没有在时限内回来。
        if continuous {
            world.mic.set_continuous(true);
        } else {
            world.mic.press();
            settle().await;
            world.probe.frame(1);
        }
        settle().await;
        assert!(holder.borrow().is_some());
        tokio::time::sleep(Duration::from_secs(11)).await;
        world.mic.leave();
        settle().await;

        assert!(holder.borrow().is_none(), "持续收音={continuous}");
    }
}
