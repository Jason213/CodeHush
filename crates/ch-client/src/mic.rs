//! 手机端的麦克风：按住说话的时序。iOS 和 Android 共用这一份，采集由应用提供。
//!
//! 全部状态由一个任务独占：界面的按下和松开、采集到的帧、Mac 的应答和通知，都排成一队交给它，
//! 所以“松开时开始的应答还没回来”“等结束时又按下”这些交错，结果只取决于到达的先后。

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use ch_audio::Frame;
use ch_audio::dsp::{Preset, QuietVoice};
use ch_audio::meter::InputMeter;
use ch_channel::DeviceId;
use ch_channel::rt::{self, Instant};
use ch_proto::{Event, MicEndReason, MicKey, Request, Response, TalkPhase};
use tokio::sync::{broadcast, mpsc, oneshot, watch};

use crate::{ClientError, PhoneClient};

/// 按下以后最多等这么久拿到第一帧，等不到就当采集没起来。
const FIRST_FRAME_LIMIT: Duration = Duration::from_millis(1500);
/// 正在收音时这么久没有新帧，就当系统中断了采集。
const STALL_LIMIT: Duration = Duration::from_millis(1500);
/// 每隔这么久核对一次：这一轮用的还是不是会话层正在用的那条连接。
const BINDING_CHECK: Duration = Duration::from_millis(500);
/// 持续收音时断开连接，这段时间内重新连上就自动恢复，过了就要用户自己再打开。
const RESUME_LIMIT: Duration = Duration::from_secs(300);
/// 等“开始说话”的应答时，采到的开头最多留这么多帧(0.5 秒)。
const MAX_PREROLL_FRAMES: usize = 50;

/// 采集把每一帧交给它。可以在任何线程里调用。
pub type FrameSink = Box<dyn FnMut(Frame) + Send>;

/// 采集起不来的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureError {
    /// 没有麦克风权限。
    PermissionDenied,
    /// 系统没有把麦克风打开。
    Failed,
}

/// 手机上的麦克风。应用提供真实的实现，测试用替身。
pub trait Capture: Send + 'static {
    /// 开始采集：之后每 10 毫秒把一帧 48 kHz 单声道的样本交给 `sink`，直到 [`Capture::stop`]。
    ///
    /// # 错误
    /// 没有权限或系统拒绝时返回原因，此时没有在采集。
    fn start(&mut self, sink: FrameSink) -> Result<(), CaptureError>;

    /// 停止采集。没有在采集时什么都不做。
    fn stop(&mut self);
}

/// 麦克风从哪里拿到与 Mac 的连接。
pub trait MicLink: Send + Sync + 'static {
    /// 此刻正在使用的连接，没有连上时为空。
    fn client(&self) -> Option<Arc<PhoneClient>>;

    /// 已配对的是哪一台 Mac，没有配对时为空。断线不影响它。
    fn mac(&self) -> Option<DeviceId>;
}

/// 界面上显示的麦克风状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicPhase {
    /// 麦克风待命。
    Standby,
    /// 正在通知 Mac…
    Starting,
    /// 正在收音。
    Talking,
    /// 正在结束收音…
    Ending,
}

/// 界面需要的麦克风状态。
#[derive(Debug, Clone, PartialEq)]
pub struct MicState {
    /// 当前阶段。
    pub phase: MicPhase,
    /// 输入电平，0 至 1。没有在采集时为 0。
    pub level: f32,
    /// 声音处理的预设。
    pub preset: Preset,
    /// 要告诉用户的话：出错的原因，或被接管之类的通知。下一次按下时清掉。
    pub notice: Option<String>,
    /// 是否选了持续收音。断线后等着恢复时也是真。
    pub continuous: bool,
    /// 持续收音此刻能不能点“开始说话”“停止说话”：已经进入，且没有在等 Mac 应答。
    pub ready: bool,
    /// 持续收音时，Mac 上有应用正在读取“轻码”。
    pub demand: bool,
}

impl Default for MicState {
    fn default() -> Self {
        Self {
            phase: MicPhase::Standby,
            level: 0.0,
            preset: Preset::default(),
            notice: None,
            continuous: false,
            ready: false,
            demand: false,
        }
    }
}

enum Command {
    Press,
    Release,
    Cancel,
    Leave,
    Preset(Preset),
    Continuous(bool),
    Toggle,
}

type Reply = Result<Response, ClientError>;

enum Phase {
    Idle,
    /// 等两件事：Mac 同意把麦克风给这条连接，采集交出第一帧。都到了才发“开始说话”。
    Opening {
        granted: bool,
        heard: bool,
        deadline: Instant,
    },
    /// “开始说话”已经发出，在等应答。`pressed` 记着手指是否还按着。
    Beginning {
        pressed: bool,
    },
    Talking {
        last_frame: Instant,
    },
    /// “结束说话”已经发出，在等应答。`queued` 记着等待期间有没有再按下。
    Ending {
        queued: bool,
    },
}

/// 持续收音的状态。是否在说话只由 Mac 端判断，这里照着它采集。
#[derive(Default)]
struct Continuous {
    /// Mac 已经确认进入。
    entered: bool,
    /// Mac 说现在正在说话。
    talking: bool,
    /// Mac 上有应用正在读取“轻码”。
    demand: bool,
    /// 点了按钮、还在等 Mac 应答：真是开始，假是停止。
    asked: Option<bool>,
    /// 正在采集时，最近一帧的时刻(刚开始采集时是开始的时刻)。
    capturing: Option<Instant>,
}

impl Continuous {
    /// Mac 那边此刻要不要声音。
    fn wanted(&self) -> bool {
        self.talking || self.demand
    }
}

/// 手机端的麦克风。丢弃后停止采集并释放 Mac 上的麦克风。
pub struct Mic {
    commands: mpsc::UnboundedSender<Command>,
    state: watch::Receiver<MicState>,
    link: Arc<dyn MicLink>,
}

impl Mic {
    /// 启动麦克风的状态任务，初始为待命。原生平台上必须在 tokio 运行时里调用。
    pub fn start(link: Arc<dyn MicLink>, capture: Box<dyn Capture>) -> Self {
        let (commands, inbox) = mpsc::unbounded_channel();
        let (frames_tx, frames) = mpsc::unbounded_channel();
        let (state_tx, state) = watch::channel(MicState::default());
        let actor = Actor {
            link: link.clone(),
            capture,
            state: state_tx,
            frames_tx,
            generation: 0,
            phase: Phase::Idle,
            client: None,
            holding: false,
            requested: false,
            events: None,
            continuous: None,
            mac: None,
            resume: None,
            switching: None,
            granting: None,
            talking: None,
            preroll: VecDeque::new(),
            sequence: 0,
            dsp: QuietVoice::new(Preset::default()),
            meter: InputMeter::new(),
        };
        rt::spawn(actor.run(inbox, frames));
        Self {
            commands,
            state,
            link,
        }
    }

    /// 订阅状态。
    pub fn state(&self) -> watch::Receiver<MicState> {
        self.state.clone()
    }

    /// 手指按下“按住说话”。
    pub fn press(&self) {
        let _ = self.commands.send(Command::Press);
    }

    /// 手指松开。
    pub fn release(&self) {
        let _ = self.commands.send(Command::Release);
    }

    /// 立即停止采集：应用退到后台、页面被盖住时调用。Mac 上的麦克风留着。
    pub fn cancel(&self) {
        let _ = self.commands.send(Command::Cancel);
    }

    /// 离开麦克风模式：立即停止采集，并释放 Mac 上的麦克风。
    pub fn leave(&self) {
        let _ = self.commands.send(Command::Leave);
    }

    /// 在按住说话和持续收音之间切换。
    pub fn set_continuous(&self, on: bool) {
        let _ = self.commands.send(Command::Continuous(on));
    }

    /// 持续收音时点“开始说话”或“停止说话”。
    pub fn toggle(&self) {
        let _ = self.commands.send(Command::Toggle);
    }

    /// 换声音处理的预设。
    pub fn set_preset(&self, preset: Preset) {
        let _ = self.commands.send(Command::Preset(preset));
    }

    /// 向 Mac 的焦点窗口发回车、换行或退格。不要求正在说话。
    ///
    /// # 错误
    /// 没有连上、Mac 拒绝或没有应答时返回给用户看的原因。
    pub async fn key(&self, key: MicKey) -> Result<(), String> {
        let Some(client) = self.link.client() else {
            return Err("还没有连上 Mac".to_owned());
        };
        supported(&client)?;
        match client.request(Request::MicKey { key }).await {
            Ok(Response::Done) => Ok(()),
            Ok(Response::Error { message, .. }) => Err(message),
            Ok(_) | Err(ClientError::Timeout) => Err("Mac 没有应答，请重试".to_owned()),
            Err(_) => Err("与 Mac 的连接已中断".to_owned()),
        }
    }
}

impl Drop for Mic {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Leave);
    }
}

struct Actor {
    link: Arc<dyn MicLink>,
    capture: Box<dyn Capture>,
    state: watch::Sender<MicState>,
    frames_tx: mpsc::UnboundedSender<(u64, Frame)>,
    /// 每停一次采集加一：上一次采集迟到的帧靠它认出来并丢掉。
    generation: u64,
    phase: Phase,
    /// 这次说话用的连接。一轮说话从头到尾只用同一条，中途重连出来的新连接不接手。
    client: Option<Arc<PhoneClient>>,
    /// `client` 这条连接是否已经拿到了 Mac 上的麦克风。
    holding: bool,
    /// 已经向 `client` 这条连接发过申请、还不知道结果。离开时要连它一起释放，否则迟到的申请会让 Mac 白白开着输出。
    requested: bool,
    events: Option<broadcast::Receiver<Event>>,
    /// 正在持续收音。为空时是按住说话。
    continuous: Option<Continuous>,
    /// `client` 连的是哪一台 Mac。断线后留着，恢复持续收音时要核对。
    mac: Option<DeviceId>,
    /// 持续收音时断了线：在这个时刻之前重新连上同一台 Mac 就恢复。
    resume: Option<Instant>,
    /// 进入持续收音的请求，等应答。
    switching: Option<oneshot::Receiver<Reply>>,
    granting: Option<oneshot::Receiver<Reply>>,
    talking: Option<oneshot::Receiver<Reply>>,
    preroll: VecDeque<Frame>,
    sequence: u32,
    dsp: QuietVoice,
    meter: InputMeter,
}

/// 发出请求：排队在这里立即完成(先后顺序就此确定)，应答在另一个任务里等，状态任务不停下来等 Mac。
fn ask(client: &Arc<PhoneClient>, request: Request) -> oneshot::Receiver<Reply> {
    let (done, reply) = oneshot::channel();
    let pending = client.submit_in_order(request);
    rt::spawn(async move {
        let _ = done.send(pending.await);
    });
    reply
}

/// 发出请求，不关心应答。
fn tell(client: &Arc<PhoneClient>, request: Request) {
    let pending = client.submit_in_order(request);
    rt::spawn(async move {
        let _ = pending.await;
    });
}

/// 这条连接对面的 Mac 能不能用麦克风：要等第一份状态到了，并且它明确说有这个功能。
fn supported(client: &PhoneClient) -> Result<(), &'static str> {
    match client
        .snapshots()
        .borrow()
        .as_ref()
        .map(|snapshot| snapshot.mic_supported)
    {
        Some(true) => Ok(()),
        Some(false) => Err("Mac 端版本过旧，请先更新 Mac 上的轻码"),
        None => Err("还没有收到 Mac 的状态，请稍后再试"),
    }
}

fn capture_failure(error: CaptureError) -> &'static str {
    match error {
        CaptureError::PermissionDenied => "没有麦克风权限，请在系统设置中允许访问。",
        CaptureError::Failed => "无法启动麦克风，请重试",
    }
}

async fn settled(pending: &mut Option<oneshot::Receiver<Reply>>) -> Reply {
    match pending {
        Some(reply) => {
            let result = reply.await.unwrap_or(Err(ClientError::Closed));
            *pending = None;
            result
        }
        None => std::future::pending().await,
    }
}

fn failure(reply: &Reply) -> String {
    match reply {
        Ok(Response::Error { message, .. }) => message.clone(),
        Err(ClientError::Closed | ClientError::Channel(_)) => "与 Mac 的连接已中断".to_owned(),
        _ => "Mac 没有应答，请重试".to_owned(),
    }
}

impl Actor {
    async fn run(
        mut self,
        mut inbox: mpsc::UnboundedReceiver<Command>,
        mut frames: mpsc::UnboundedReceiver<(u64, Frame)>,
    ) {
        let mut binding = rt::interval(BINDING_CHECK);
        binding.set_missed_tick_behavior(rt::MissedTickBehavior::Delay);
        loop {
            let deadline = match self.phase {
                Phase::Opening {
                    heard: false,
                    deadline,
                    ..
                } => Some(deadline),
                Phase::Talking { last_frame } => Some(last_frame + STALL_LIMIT),
                _ => self
                    .continuous
                    .as_ref()
                    .and_then(|now| now.capturing)
                    .map(|last_frame| last_frame + STALL_LIMIT),
            };
            let client = self.client.clone();
            tokio::select! {
                // 按固定的先后看各个来源：同时到的一帧和一次松开，先算这一帧，结果不随机。
                biased;
                Some((generation, frame)) = frames.recv() => {
                    if generation == self.generation {
                        self.frame(frame);
                    }
                }
                command = inbox.recv() => match command {
                    Some(command) => self.command(command),
                    None => {
                        self.leave();
                        return;
                    }
                },
                // 事件排在应答前面看：Mac 总是先报告状态再应答，两者都到了时要先更新状态。
                event = async {
                    match self.events.as_mut() {
                        Some(events) => events.recv().await,
                        None => std::future::pending().await,
                    }
                } => match event {
                    Ok(Event::MicEnded { reason }) => self.lost(reason),
                    Ok(Event::MicState { talking, demand }) => self.mac_state(talking, demand),
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => self.events = None,
                },
                reply = settled(&mut self.granting) => self.granted(reply),
                reply = settled(&mut self.switching) => self.switched(reply),
                reply = settled(&mut self.talking) => self.talk_replied(reply),
                () = async {
                    match deadline {
                        Some(at) => rt::sleep_until(at).await,
                        None => std::future::pending().await,
                    }
                } => self.timed_out(),
                () = async {
                    match &client {
                        Some(client) => client.closed().await,
                        None => std::future::pending().await,
                    }
                } => self.disconnected(),
                // 会话层探测超时后会直接换一条连接，旧连接不一定马上报告关闭：
                // 这里主动核对，不让采集挂在一条已经被放弃的连接上。
                _ = binding.tick(), if client.is_some() || self.resume.is_some() => {
                    self.try_resume();
                    let current = self.link.client();
                    let replaced = client.is_some_and(|bound| {
                        !current.is_some_and(|now| Arc::ptr_eq(&now, &bound))
                    });
                    if replaced {
                        self.disconnected();
                    }
                }
            }
            self.publish();
        }
    }

    fn publish(&self) {
        let phase = match self.phase {
            Phase::Idle => match &self.continuous {
                Some(now) => match now.asked {
                    Some(true) => MicPhase::Starting,
                    Some(false) => MicPhase::Ending,
                    None if now.talking => MicPhase::Talking,
                    None => MicPhase::Standby,
                },
                None => MicPhase::Standby,
            },
            Phase::Opening { .. } | Phase::Beginning { .. } => MicPhase::Starting,
            Phase::Talking { .. } => MicPhase::Talking,
            Phase::Ending { .. } => MicPhase::Ending,
        };
        self.state.send_if_modified(|state| {
            let continuous = self.continuous.is_some() || self.resume.is_some();
            let ready = self
                .continuous
                .as_ref()
                .is_some_and(|now| now.entered && now.asked.is_none());
            let demand = self.continuous.as_ref().is_some_and(|now| now.demand);
            let changed = (state.phase, state.continuous, state.ready, state.demand)
                != (phase, continuous, ready, demand);
            state.phase = phase;
            state.continuous = continuous;
            state.ready = ready;
            state.demand = demand;
            changed
        });
    }

    fn notice(&self, text: impl Into<String>) {
        self.state
            .send_modify(|state| state.notice = Some(text.into()));
    }

    fn command(&mut self, command: Command) {
        match command {
            // 持续收音时没有“按住说话”。
            Command::Press if self.continuous.is_some() || self.resume.is_some() => {}
            Command::Press => match &mut self.phase {
                Phase::Idle => self.press(),
                Phase::Ending { queued } => *queued = true,
                _ => {}
            },
            Command::Release => match &mut self.phase {
                // “开始说话”还没发出：直接停，不发任何按键。
                Phase::Opening { .. } => self.stop(),
                Phase::Beginning { pressed } => *pressed = false,
                Phase::Talking { .. } => self.end(),
                Phase::Ending { queued } => *queued = false,
                Phase::Idle => {}
            },
            Command::Continuous(true) => self.enter_continuous(),
            Command::Continuous(false) => self.leave_continuous(),
            Command::Toggle => self.toggle(),
            Command::Cancel => self.cancel(),
            Command::Leave => self.leave(),
            Command::Preset(preset) => {
                self.dsp.set_preset(preset);
                self.state.send_modify(|state| state.preset = preset);
            }
        }
    }

    fn press(&mut self) {
        self.state.send_modify(|state| state.notice = None);
        let Some(client) = self.link.client() else {
            self.notice("还没有连上 Mac");
            return;
        };
        if let Err(reason) = supported(&client) {
            self.notice(reason);
            return;
        }
        let (frames, generation) = (self.frames_tx.clone(), self.generation);
        let started = self.capture.start(Box::new(move |frame| {
            let _ = frames.send((generation, frame));
        }));
        if let Err(error) = started {
            self.notice(capture_failure(error));
            return;
        }
        self.hold(&client);
        self.phase = Phase::Opening {
            granted: self.holding,
            heard: false,
            deadline: Instant::now() + FIRST_FRAME_LIMIT,
        };
    }

    /// 用这条连接，并确保它持有 Mac 上的麦克风：还没有就排一个申请。
    fn hold(&mut self, client: &Arc<PhoneClient>) {
        // 换了连接(重连过)就要重新申请：Mac 上的持有者是一条连接。
        let same = self
            .client
            .as_ref()
            .is_some_and(|bound| Arc::ptr_eq(bound, client));
        if !same {
            self.holding = false;
            self.requested = false;
            self.events = Some(client.mic_events());
            self.client = Some(client.clone());
            self.mac = self.link.mac();
        }
        if !self.holding {
            self.granting = Some(ask(client, Request::MicStart));
            self.requested = true;
        }
    }

    /// 进入持续收音：申请麦克风，再请 Mac 切换。之后什么时候采集由 Mac 报告的状态决定。
    fn enter_continuous(&mut self) {
        if self.continuous.is_some() || !matches!(self.phase, Phase::Idle) {
            return;
        }
        self.resume = None;
        self.state.send_modify(|state| state.notice = None);
        let Some(client) = self.link.client() else {
            self.notice("还没有连上 Mac");
            return;
        };
        if let Err(reason) = supported(&client) {
            self.notice(reason);
            return;
        }
        self.hold(&client);
        self.switching = Some(ask(&client, Request::MicMode { continuous: true }));
        self.continuous = Some(Continuous::default());
    }

    fn switched(&mut self, reply: Reply) {
        let Some(now) = self.continuous.as_mut() else {
            return;
        };
        if reply
            .as_ref()
            .is_ok_and(|response| *response == Response::Done)
        {
            now.entered = true;
        } else {
            self.leave_continuous();
            self.notice(failure(&reply));
        }
    }

    /// 回到按住说话。开着的一轮由 Mac 收尾。
    fn leave_continuous(&mut self) {
        self.resume = None;
        self.switching = None;
        if self.continuous.is_none() {
            return;
        }
        self.stop_continuous();
        if let Some(client) = &self.client {
            tell(client, Request::MicMode { continuous: false });
        }
    }

    /// 停止持续收音的采集，丢掉没发出的帧。不向 Mac 发任何东西。
    fn stop_continuous(&mut self) {
        self.continuous = None;
        self.switching = None;
        if let Some(client) = &self.client {
            client.drop_queued_audio();
        }
        self.stop();
    }

    /// 点“开始说话”或“停止说话”。快捷键由 Mac 发，尾音也由它等。
    fn toggle(&mut self) {
        let (Some(now), Some(client)) = (self.continuous.as_mut(), self.client.clone()) else {
            return;
        };
        if !now.entered || now.asked.is_some() {
            return;
        }
        let start = !now.talking;
        now.asked = Some(start);
        self.state.send_modify(|state| state.notice = None);
        // 开始时不等 Mac 应答就先采集，开头留着，应答成功后一起发出去。
        self.follow();
        if self.continuous.is_none() {
            // 麦克风打不开，已经退出持续收音并说明了原因：不让 Mac 白白开关一次听写。
            return;
        }
        let phase = if start {
            TalkPhase::Begin
        } else {
            TalkPhase::End
        };
        self.talking = Some(ask(&client, Request::MicTalk { phase }));
    }

    /// Mac 报告了它那边的状态。
    fn mac_state(&mut self, talking: bool, demand: bool) {
        if let Some(now) = self.continuous.as_mut() {
            now.talking = talking;
            now.demand = demand;
            self.follow();
        }
    }

    /// 让采集跟上当前的需要：该采集时开始，不需要了就停。
    fn follow(&mut self) {
        let Some(now) = self.continuous.as_mut() else {
            return;
        };
        let needed = now.wanted() || now.asked == Some(true);
        match (needed, now.capturing.is_some()) {
            (true, false) => {
                let (frames, generation) = (self.frames_tx.clone(), self.generation);
                let started = self.capture.start(Box::new(move |frame| {
                    let _ = frames.send((generation, frame));
                }));
                match started {
                    Ok(()) => {
                        // 新的一段采集从 0 计数，Mac 靠它知道这不是迟到的帧。
                        self.sequence = 0;
                        self.preroll.clear();
                        now.capturing = Some(Instant::now());
                    }
                    Err(error) => {
                        self.leave_continuous();
                        self.notice(capture_failure(error));
                    }
                }
            }
            (false, true) => {
                now.capturing = None;
                self.halt_capture();
            }
            // Mac 同意了：留着的开头马上发，不等下一帧，紧接着的“停止”才不会越过它。
            (true, true) if now.wanted() => self.flush_preroll(),
            _ => {}
        }
    }

    /// 断线后等着恢复持续收音：连上了就重新进入，等太久就放弃。
    fn try_resume(&mut self) {
        let Some(until) = self.resume else {
            return;
        };
        if self.link.mac() != self.mac {
            // 配对撤销了，或换了一台 Mac：用户没有答应过向那一台送声音。
            self.resume = None;
            self.state.send_modify(|state| state.notice = None);
        } else if Instant::now() >= until {
            self.resume = None;
            self.notice("持续收音已结束，请重新打开");
        } else if self
            .link
            .client()
            .is_some_and(|client| supported(&client).is_ok())
        {
            self.enter_continuous();
        }
    }

    fn frame(&mut self, mut frame: Frame) {
        // 电平取处理之前的信号。
        if let Some(level) = self.meter.push(&frame) {
            self.state.send_modify(|state| state.level = level);
        }
        self.dsp.process(&mut frame);
        match &mut self.phase {
            Phase::Opening { heard, .. } => {
                *heard = true;
                self.keep(frame);
                self.begin_if_ready();
            }
            Phase::Beginning { .. } => self.keep(frame),
            Phase::Talking { last_frame } => {
                *last_frame = Instant::now();
                self.send(&frame);
            }
            // 松开以后到 Mac 应答之前的尾音照常发。
            Phase::Ending { .. } => self.send(&frame),
            Phase::Idle => {
                let Some(now) = self.continuous.as_mut() else {
                    return;
                };
                now.capturing = Some(Instant::now());
                if now.wanted() {
                    self.flush_preroll();
                    self.send(&frame);
                } else {
                    self.keep(frame);
                }
            }
        }
    }

    /// 等“开始说话”的应答时把采到的开头留下，最多 0.5 秒。
    fn keep(&mut self, frame: Frame) {
        if self.preroll.len() == MAX_PREROLL_FRAMES {
            self.preroll.pop_front();
        }
        self.preroll.push_back(frame);
    }

    /// 把留着的开头按顺序发出去。
    fn flush_preroll(&mut self) {
        while let Some(frame) = self.preroll.pop_front() {
            self.send(&frame);
        }
    }

    fn send(&mut self, frame: &Frame) {
        if let Some(client) = &self.client {
            client.send_audio(self.sequence, frame);
            self.sequence = self.sequence.wrapping_add(1);
        }
    }

    fn begin_if_ready(&mut self) {
        if let Phase::Opening {
            granted: true,
            heard: true,
            ..
        } = self.phase
            && let Some(client) = &self.client
        {
            self.talking = Some(ask(
                client,
                Request::MicTalk {
                    phase: TalkPhase::Begin,
                },
            ));
            self.phase = Phase::Beginning { pressed: true };
        }
    }

    fn granted(&mut self, reply: Reply) {
        self.requested = false;
        let done = reply
            .as_ref()
            .is_ok_and(|response| *response == Response::Done);
        // 没有等到应答，但 Mac 可能已经把麦克风给了这台手机：排在申请后面释放一次，不留下没人用的占用。
        if matches!(reply, Err(ClientError::Timeout))
            && let Some(client) = &self.client
        {
            tell(client, Request::MicStop);
        }
        if !matches!(self.phase, Phase::Opening { .. }) {
            // 应答回来时这次按下已经作废，或者是为持续收音申请的。成功了就是持有着，离开时要释放。
            self.holding = done;
            if !done && self.continuous.is_some() {
                self.stop_continuous();
                self.notice(failure(&reply));
            }
            return;
        }
        if done {
            self.holding = true;
            if let Phase::Opening { granted, .. } = &mut self.phase {
                *granted = true;
            }
            self.begin_if_ready();
        } else {
            self.stop();
            self.notice(failure(&reply));
        }
    }

    fn talk_replied(&mut self, reply: Reply) {
        if let Some(now) = self.continuous.as_mut() {
            // 是否在说话已经由 Mac 的状态事件更新过，这里只结束等待，出错时说明原因。
            let asked = now.asked.take();
            if !reply
                .as_ref()
                .is_ok_and(|response| *response == Response::Done)
            {
                let reason = failure(&reply);
                self.notice(if asked == Some(false) {
                    format!("请在 Mac 上确认听写是否已结束({reason})")
                } else {
                    reason
                });
            }
            self.follow();
            return;
        }
        match self.phase {
            Phase::Beginning { pressed } => {
                if reply
                    .as_ref()
                    .is_ok_and(|response| *response == Response::Done)
                {
                    // 这一轮从 0 计数；先把留着的开头按顺序发出去。
                    self.sequence = 0;
                    self.flush_preroll();
                    self.phase = Phase::Talking {
                        last_frame: Instant::now(),
                    };
                    if !pressed {
                        // 等应答的时候已经松开了：开始和结束要成对。
                        self.end();
                    }
                } else {
                    // 结果不明(超时)时让 Mac 按这一轮的实际状态收尾：没开始过就什么都不发。
                    if matches!(reply, Err(ClientError::Timeout)) {
                        self.close_round();
                    }
                    self.stop();
                    self.notice(failure(&reply));
                }
            }
            Phase::Ending { queued } => {
                self.stop();
                if !reply
                    .as_ref()
                    .is_ok_and(|response| *response == Response::Done)
                {
                    self.notice(format!(
                        "请在 Mac 上确认听写是否已结束({})",
                        failure(&reply)
                    ));
                }
                if queued {
                    self.press();
                }
            }
            _ => {}
        }
    }

    fn timed_out(&mut self) {
        match self.phase {
            Phase::Opening { heard: false, .. } => {
                self.stop();
                self.notice("没有采集到声音，请重试");
            }
            Phase::Talking { .. } => {
                self.notice("系统音频中断了收音。");
                self.end();
            }
            Phase::Idle if self.continuous.is_some() => {
                self.leave_continuous();
                self.notice("系统音频中断了收音。");
            }
            _ => {}
        }
    }

    /// 发“结束说话”，继续采集直到 Mac 应答。
    fn end(&mut self) {
        if let Some(client) = &self.client {
            self.talking = Some(ask(
                client,
                Request::MicTalk {
                    phase: TalkPhase::End,
                },
            ));
            self.phase = Phase::Ending { queued: false };
        }
    }

    /// 不等应答地补发一次“结束说话”。Mac 对没有开着的一轮直接应答成功，不会多发按键。
    fn close_round(&self) {
        if let Some(client) = &self.client {
            tell(
                client,
                Request::MicTalk {
                    phase: TalkPhase::End,
                },
            );
        }
    }

    /// 停止采集，回到待命。不向 Mac 发任何东西。
    fn stop(&mut self) {
        self.halt_capture();
        self.talking = None;
        self.phase = Phase::Idle;
    }

    /// 停止采集并把电平归零。
    fn halt_capture(&mut self) {
        self.capture.stop();
        self.generation += 1;
        self.preroll.clear();
        self.meter.reset();
        self.state.send_modify(|state| state.level = 0.0);
    }

    /// 立即停止：页面被盖住、退到后台。已经发过“开始说话”的补发一次结束。
    fn cancel(&mut self) {
        self.leave_continuous();
        let began = matches!(self.phase, Phase::Beginning { .. } | Phase::Talking { .. });
        if matches!(self.phase, Phase::Idle) {
            return;
        }
        if let Some(client) = &self.client {
            client.drop_queued_audio();
        }
        if began {
            self.close_round();
        }
        self.stop();
    }

    fn leave(&mut self) {
        self.cancel();
        // 申请还没有应答的也一并释放：它排在申请后面，Mac 先处理申请再处理释放。
        if (self.holding || self.requested)
            && let Some(client) = &self.client
        {
            tell(client, Request::MicStop);
        }
        self.holding = false;
        self.requested = false;
        self.granting = None;
    }

    fn lost(&mut self, reason: MicEndReason) {
        self.resume = None;
        if self.continuous.is_some() {
            self.stop_continuous();
        }
        self.holding = false;
        self.requested = false;
        self.granting = None;
        if !matches!(self.phase, Phase::Idle) {
            self.stop();
        }
        self.notice(match reason {
            MicEndReason::TakenOver => "Mac 当前使用后来连接的手机。再次按住说话可以重新接管。",
            MicEndReason::OutputFailed => "Mac 的虚拟麦克风暂时不可用。",
            MicEndReason::Stalled => "Mac 没有收到声音，已结束这一轮。",
            MicEndReason::Unknown => "Mac 结束了麦克风会话。",
        });
    }

    fn disconnected(&mut self) {
        self.holding = false;
        self.requested = false;
        self.granting = None;
        self.client = None;
        self.events = None;
        if self.continuous.is_some() {
            self.stop_continuous();
            self.resume = Some(Instant::now() + RESUME_LIMIT);
            self.notice("正在重连，连上后恢复持续收音模式");
        } else if !matches!(self.phase, Phase::Idle) {
            self.stop();
            self.notice("与 Mac 的连接已中断");
        }
    }
}
