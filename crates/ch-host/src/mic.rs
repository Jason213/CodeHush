//! 麦克风会话：谁持有虚拟麦克风、一轮说话的状态、播放管线，以及说话快捷键的发出时机。
//!
//! 全部状态由一个任务独占，各条连接只向它发命令，所以音频帧、开始、结束、接管之间的先后就是命令到达的先后。
//! 等尾音的延后也在这个任务里计时，不占用任何一条连接收信息的循环。

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ch_audio::Frame;
use ch_audio::jitter::JitterBuffer;
use ch_audio::playout::{BacklogTrimmer, end_key_delay, pending_millis};
use ch_channel::DeviceId;
use ch_proto::{ErrorCode, Event, MicEndReason, MicKey, Response, ServerFrame, TalkPhase};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

/// 相邻两次实际发键的最小间隔。
const KEY_SPACING: Duration = Duration::from_millis(30);
/// 一轮说话开着却这么久收不到帧，就当手机那边已经不在了。
const STALL_LIMIT: Duration = Duration::from_secs(2);
/// 持续收音时放宽到这么久：在 Mac 键盘上按下快捷键之后，手机才得到通知、开始采集。
const CONTINUOUS_STALL_LIMIT: Duration = Duration::from_secs(5);
/// 最近这么久内收到过帧，就算声音还在流动：这时结束说话要等尾音。
const FLOWING: Duration = Duration::from_millis(200);

/// 说话快捷键：一个按键和同时按住的修饰键。不发送快捷键用 `None` 表示。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", from = "SavedShortcut")]
pub struct TalkShortcut {
    /// macOS 的虚拟键码。可以是修饰键本身，例如单按右⌘。
    pub key_code: u16,
    /// 同时按住的修饰键，用 CoreGraphics 的通用修饰位表示；`key_code` 是修饰键时包含它自己。
    pub modifiers: u64,
}

/// 设置文件里的说话快捷键。能录制之前只有两个固定的选项，存的是名称。
#[derive(Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
enum SavedShortcut {
    Named(NamedShortcut),
    Recorded { key_code: u16, modifiers: u64 },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum NamedShortcut {
    RightCommand,
    RightControl,
}

impl From<SavedShortcut> for TalkShortcut {
    fn from(saved: SavedShortcut) -> Self {
        match saved {
            SavedShortcut::Named(NamedShortcut::RightCommand) => Self::RIGHT_COMMAND,
            SavedShortcut::Named(NamedShortcut::RightControl) => Self::RIGHT_CONTROL,
            SavedShortcut::Recorded {
                key_code,
                modifiers,
            } => Self {
                key_code,
                modifiers,
            },
        }
    }
}

impl TalkShortcut {
    /// 单按右⌘。
    pub const RIGHT_COMMAND: Self = Self {
        key_code: 54,
        modifiers: 0x0010_0000,
    };
    /// 单按右⌃。
    pub const RIGHT_CONTROL: Self = Self {
        key_code: 62,
        modifiers: 0x0004_0000,
    };
}

/// 可以让 Mac 发给焦点窗口的键。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostKey {
    /// 说话快捷键。
    Talk(TalkShortcut),
    /// 回车。
    Return,
    /// Shift+回车。
    ShiftReturn,
    /// 退格。
    Backspace,
    /// 数字 1 至 5。
    Digit(u8),
}

/// 持续收音时 Mac 一侧的动静。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MacEvent {
    /// 有没有应用正在读取“轻码”。
    InputInUse(bool),
    /// 用户在键盘上按了说话快捷键 `key`。它是监听时的那个键，设置随后可能已经换了。
    /// `swallowed` 表示按键被拦下了，焦点应用还没收到，要由这里补发。
    ShortcutPressed { key: TalkShortcut, swallowed: bool },
}

/// 正在使用麦克风的手机，和它选的收音模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MicHolder {
    /// 手机的设备标识。
    pub device_id: DeviceId,
    /// 是否在持续收音；否则是按住说话。
    pub continuous: bool,
}

/// 系统没有把按键发出去的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyRefusal {
    /// 屏幕锁着。
    ScreenLocked,
    /// 应用没有辅助功能权限。
    NeedsAccessibility,
    /// 其他原因。
    Failed,
}

/// 已经打开并在播放的虚拟麦克风输出。丢弃时停止。
pub trait MicOutput: Send {
    /// 写入一帧。输出已经不再取样本(设备出了问题)时返回 `false`。
    fn write(&mut self, frame: &Frame) -> bool;
    /// 已写入但还没有被设备读走的样本数。
    fn buffered_samples(&self) -> usize;
    /// 丢掉还没播的样本，播放不停。
    fn clear(&mut self);
}

/// Mac 上与麦克风有关的系统能力。应用提供真实的实现，测试用替身。
pub trait MicBackend: Send + Sync + 'static {
    /// 打开并启动虚拟麦克风的输出。
    ///
    /// # 错误
    /// 打不开时返回给用户看的原因，例如没有安装驱动。
    fn open_output(&self) -> Result<Box<dyn MicOutput>, String>;

    /// 向焦点窗口发出一次按键。
    ///
    /// # 错误
    /// 锁屏、没有辅助功能权限或系统拒绝时返回原因，此时什么都没有发出。
    fn post(&self, key: HostKey) -> Result<(), KeyRefusal>;

    /// 开始留意有没有应用在读取“轻码”，丢弃返回值时停止。先报告一次当前的情况，之后有变化才报告。
    ///
    /// 没法留意(例如没有安装驱动)时返回空，此时什么都不会报告。
    fn watch_input(&self, on_change: Box<dyn Fn(bool) + Send + Sync>) -> Option<Box<dyn Send>>;

    /// 开始监听键盘上的说话快捷键 `key`，丢弃返回值时停止。没有辅助功能权限时返回空。
    ///
    /// `may_swallow` 在识别到按下的那一刻调用，返回真时把这次按键拦下；它不会阻塞，可以在系统的事件回调里调用。
    /// 每次按键都报告给 `on_press`，参数是有没有拦下。停止时用户还按着一次已经拦下的，也要在停止之前报告，否则这次按键就丢了。
    fn watch_shortcut(
        &self,
        key: TalkShortcut,
        may_swallow: Box<dyn Fn() -> bool + Send + Sync>,
        on_press: Box<dyn Fn(bool) + Send + Sync>,
    ) -> Option<Box<dyn Send>>;
}

/// 配对已被撤销的手机。撤销在这里立刻生效：连接循环收到通知再退出要晚一拍，这期间它排着的按键不能发出去。
pub(crate) type Barred = Arc<std::sync::Mutex<Vec<DeviceId>>>;

fn is_barred(barred: &Barred, device: DeviceId) -> bool {
    barred
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .contains(&device)
}

fn error(code: ErrorCode, message: &str) -> Response {
    Response::Error {
        code,
        message: message.to_owned(),
    }
}

/// 发键前先看这台手机的配对还在不在、“允许手机输入和答复”开没开，再交给系统；被拒时给出应答手机的内容。
fn post_key(
    backend: &dyn MicBackend,
    revoked: bool,
    input_allowed: bool,
    key: HostKey,
) -> Result<(), Response> {
    if revoked {
        return Err(error(ErrorCode::MicNotHeld, "这台手机的配对已撤销"));
    }
    if !input_allowed {
        return Err(error(ErrorCode::InputDisabled, "Mac 已关闭手机输入"));
    }
    backend.post(key).map_err(|refusal| match refusal {
        KeyRefusal::ScreenLocked => error(ErrorCode::MacLocked, "Mac 已锁屏"),
        KeyRefusal::NeedsAccessibility => error(
            ErrorCode::NeedsAccessibility,
            "请在 Mac 上允许轻码使用辅助功能",
        ),
        KeyRefusal::Failed => error(ErrorCode::Internal, "按键没有发出"),
    })
}

/// 对一次请求的应答该送到哪里。
///
/// 应答和状态事件走同一条队：手机总是先看到“现在是什么状态”，再看到请求的结果。
pub(crate) struct Reply {
    pub(crate) id: u64,
    pub(crate) out: mpsc::UnboundedSender<ServerFrame>,
}

impl Reply {
    fn send(self, response: Response) {
        let _ = self.out.send(ServerFrame::Response {
            id: self.id,
            response,
        });
    }
}

fn done(result: &Result<(), Response>) -> Response {
    match result {
        Ok(()) => Response::Done,
        Err(response) => response.clone(),
    }
}

/// 一条连接发来的麦克风请求。
pub(crate) enum MicRequest {
    Start,
    Stop,
    Talk(TalkPhase),
    /// 持续收音的开关。
    Mode(bool),
}

enum Command {
    Request {
        conn: u64,
        device: DeviceId,
        request: MicRequest,
        reply: Reply,
    },
    /// Mac 一侧的动静。`watch` 是留意它的那一次的编号，过期的不理会。
    Mac {
        watch: u64,
        event: MacEvent,
    },
    Frame {
        conn: u64,
        sequence: u32,
        frame: Box<Frame>,
    },
    Gone {
        conn: u64,
        revoked: bool,
    },
}

/// 麦克风会话的入口，可以克隆给每条连接。
#[derive(Clone)]
pub(crate) struct MicHub {
    commands: mpsc::UnboundedSender<Command>,
    backend: Arc<dyn MicBackend>,
    input_allowed: watch::Receiver<bool>,
    holder: watch::Receiver<Option<MicHolder>>,
    barred: Barred,
}

impl MicHub {
    /// 启动管理麦克风会话的任务。必须在 tokio 运行时里调用。
    pub(crate) fn start(
        backend: Arc<dyn MicBackend>,
        input_allowed: watch::Receiver<bool>,
        shortcut: watch::Receiver<Option<TalkShortcut>>,
        barred: Barred,
    ) -> Self {
        let (commands, inbox) = mpsc::unbounded_channel();
        let (holder_tx, holder) = watch::channel(None);
        let actor = Actor {
            commands: commands.downgrade(),
            watches: 0,
            flow: Arc::default(),
            backend: backend.clone(),
            input_allowed: input_allowed.clone(),
            shortcut,
            holder: holder_tx,
            barred: barred.clone(),
            held: None,
            last_key: None,
            inbox,
            backlog: VecDeque::new(),
            epoch: Instant::now(),
        };
        tokio::spawn(actor.run());
        Self {
            commands,
            backend,
            input_allowed,
            holder,
            barred,
        }
    }

    /// 交给会话任务处理。应答经 `reply` 送出，说话快捷键要等尾音，可能晚 1.5 秒才来；
    /// 之后与麦克风有关的事件也送到 `reply` 的那条队里。
    pub(crate) fn request(&self, conn: u64, device: DeviceId, request: MicRequest, reply: Reply) {
        let _ = self.commands.send(Command::Request {
            conn,
            device,
            request,
            reply,
        });
    }

    /// 一帧音频。不是持有者发来的，或不在一轮说话之内的，会被丢掉。
    pub(crate) fn frame(&self, conn: u64, sequence: u32, frame: Frame) {
        let _ = self.commands.send(Command::Frame {
            conn,
            sequence,
            frame: Box::new(frame),
        });
    }

    /// 一条连接结束了。`revoked` 表示原因是配对被撤销，这时不替它补发结束的按键。
    pub(crate) fn gone(&self, conn: u64, revoked: bool) {
        let _ = self.commands.send(Command::Gone { conn, revoked });
    }

    /// 回车、换行、退格和数字：立即发给焦点窗口，不要求持有麦克风。
    pub(crate) fn press(&self, device: DeviceId, key: MicKey) -> Response {
        let key = match key {
            MicKey::Return => HostKey::Return,
            MicKey::ShiftReturn => HostKey::ShiftReturn,
            MicKey::Backspace => HostKey::Backspace,
            MicKey::Digit1 => HostKey::Digit(1),
            MicKey::Digit2 => HostKey::Digit(2),
            MicKey::Digit3 => HostKey::Digit(3),
            MicKey::Digit4 => HostKey::Digit(4),
            MicKey::Digit5 => HostKey::Digit(5),
        };
        done(&post_key(
            &*self.backend,
            is_barred(&self.barred, device),
            *self.input_allowed.borrow(),
            key,
        ))
    }

    /// 此刻持有麦克风的手机。
    pub(crate) fn holder(&self) -> watch::Receiver<Option<MicHolder>> {
        self.holder.clone()
    }
}

/// 键盘监听要不要拦下说话快捷键，取决于此刻有没有尾音要等。会话任务更新它，系统的事件回调读它。
#[derive(Default)]
struct Flow {
    /// 一轮说话开着。
    talking: bool,
    /// 上一次“结束”还在等尾音：紧跟着的按键要排在它后面，不能先到。
    ending: bool,
    last_frame: Option<std::time::Instant>,
}

impl Flow {
    fn should_swallow(&self) -> bool {
        let flowing = self.last_frame.is_some_and(|at| at.elapsed() <= FLOWING);
        self.ending || (self.talking && flowing)
    }
}

type SharedFlow = Arc<Mutex<Flow>>;

fn lock_flow(flow: &SharedFlow) -> std::sync::MutexGuard<'_, Flow> {
    flow.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 一次“开始”或“结束”是谁要的。
enum Asker {
    /// 手机的请求，做完要应答。
    Phone(Reply),
    /// 用户自己在键盘上按的这个键，按键被拦下了，由这里补发。它不受“允许手机输入和答复”的限制。
    Keyboard(TalkShortcut),
}

/// 排在“结束”后面的事，等它的按键发出以后按到达的先后处理。
enum Queued {
    /// 用户按了说话快捷键，已经拦下。焦点应用少收到一次都不行，所以不能与别的抵消。
    Press(TalkShortcut),
    Begin(Reply),
    End(Reply),
}

impl Asker {
    fn answer(self, response: Response) {
        if let Self::Phone(reply) = self {
            reply.send(response);
        }
    }
}

/// 正在等尾音播完的“结束”。
struct Ending {
    due: Instant,
    key: TalkShortcut,
    /// 是用户自己按的：补发时不看手机的权限。
    own: bool,
    askers: Vec<Asker>,
}

/// 持续收音期间对 Mac 一侧的留意，丢弃时停止。
struct Watching {
    /// 这一次持续收音的编号：上一次留下的动静靠它认出来。
    id: u64,
    _input: Option<Box<dyn Send>>,
    /// 换快捷键时只换这一个，“有没有应用在读取”不受影响。
    keyboard: Option<Box<dyn Send>>,
}

/// 一条连接持有麦克风期间的状态。
struct Held {
    conn: u64,
    device: DeviceId,
    out: mpsc::UnboundedSender<ServerFrame>,
    output: Box<dyn MicOutput>,
    jitter: JitterBuffer,
    trimmer: BacklogTrimmer,
    /// 这一轮是否开着：外层的 `Some` 表示开着，里层是开始时实际发出的快捷键(没有发键时为空)。
    round: Option<Option<TalkShortcut>>,
    /// 是否还在播放这一轮的帧：从开始成功，到结束的按键发出或被拒。持续收音时一直为真，手机只在需要时才发帧。
    playing: bool,
    /// 是否在持续收音。
    continuous: bool,
    /// Mac 上是否有应用在读取“轻码”。只在持续收音时留意。
    demand: bool,
    /// 上次告诉手机的状态：是否在说话、是否有应用在读取。
    told: Option<(bool, bool)>,
    /// 留意 Mac 一侧动静的凭据，只在持续收音时有。
    watching: Option<Watching>,
    /// 这一轮最近一次有动静的时刻：开始，或收到一帧。
    active_at: Instant,
    /// 这一轮是否收到过帧。
    heard: bool,
    /// 持续收音时最近一帧的序号。
    last_sequence: Option<u32>,
    ending: Option<Ending>,
    queue: VecDeque<Queued>,
    /// 已经有结果、要等状态报告之后再发的应答。
    answers: Vec<(Asker, Response)>,
}

impl Held {
    /// 持续收音时把当前状态告诉手机，没有变化就不发。
    fn tell_state(&mut self) {
        // 等尾音期间仍算在说话：手机要继续采集，直到结束的按键发出。
        let now = (self.round.is_some() || self.ending.is_some(), self.demand);
        if self.continuous && self.told != Some(now) {
            self.told = Some(now);
            let (talking, demand) = now;
            let _ = self.out.send(ServerFrame::Event {
                event: Event::MicState { talking, demand },
            });
        }
    }

    /// 先报告状态，再把攒着的应答发出去：手机收到应答时不能还照着旧状态，否则会又点一次。
    fn settle(&mut self) {
        self.tell_state();
        for (asker, response) in self.answers.drain(..) {
            asker.answer(response);
        }
    }

    /// 排着队的事都做完以后，会不会有一轮开着。
    fn open_after_queue(&self) -> bool {
        self.queue.iter().fold(false, |open, item| match item {
            Queued::Press(_) => !open,
            Queued::Begin(_) => true,
            Queued::End(_) => false,
        })
    }

    /// 播完抖动缓冲里剩下的帧。
    fn drain(&mut self) {
        for frame in self.jitter.finish() {
            self.output.write(&frame);
        }
    }
}

struct Actor {
    inbox: mpsc::UnboundedReceiver<Command>,
    /// 收尾时从 `inbox` 里先取出来、还没处理的命令，排在 `inbox` 前面。
    backlog: VecDeque<Command>,
    /// 给 Mac 一侧的动静用的入口。用弱引用：最后一条连接的入口没有了，任务就该结束。
    commands: mpsc::WeakUnboundedSender<Command>,
    /// 已经开始过几次留意，用来给每一次编号。
    watches: u64,
    flow: SharedFlow,
    backend: Arc<dyn MicBackend>,
    input_allowed: watch::Receiver<bool>,
    shortcut: watch::Receiver<Option<TalkShortcut>>,
    holder: watch::Sender<Option<MicHolder>>,
    barred: Barred,
    held: Option<Held>,
    last_key: Option<Instant>,
    /// 抖动缓冲要的到达时刻以它为起点。
    epoch: Instant,
}

impl Actor {
    async fn run(mut self) {
        let mut shortcut = self.shortcut.clone();
        loop {
            self.run_queue().await;
            self.share_flow();
            if let Some(command) = self.backlog.pop_front() {
                self.handle(command).await;
                continue;
            }
            let wake = self.wake_at();
            tokio::select! {
                command = self.inbox.recv() => match command {
                    Some(command) => self.handle(command).await,
                    None => {
                        self.release(None, true).await;
                        return;
                    }
                },
                () = async {
                    match wake {
                        Some(at) => tokio::time::sleep_until(at).await,
                        None => std::future::pending().await,
                    }
                } => self.on_timer().await,
                // 持续收音时在 Mac 上换了快捷键：改为监听新的那个。
                Ok(()) = shortcut.changed() => {
                    self.rewatch_keyboard();
                }
            }
        }
    }

    /// 把键盘监听要看的情况更新一遍。
    fn share_flow(&self) {
        let mut flow = lock_flow(&self.flow);
        flow.talking = self.held.as_ref().is_some_and(|held| held.round.is_some());
        flow.ending = self.held.as_ref().is_some_and(|held| held.ending.is_some());
    }

    /// 开始留意 Mac 一侧的动静。
    fn watch(&mut self) {
        self.watches += 1;
        let id = self.watches;
        let input = self
            .backend
            .watch_input(self.report(id, MacEvent::InputInUse));
        let keyboard = self.watch_keyboard(id);
        if let Some(held) = self.held.as_mut() {
            held.watching = Some(Watching {
                id,
                _input: input,
                keyboard,
            });
        }
    }

    /// 换了快捷键：改为监听新的那个。没有在留意时什么都不做。
    fn rewatch_keyboard(&mut self) {
        let Some(watching) = self.held.as_mut().and_then(|held| held.watching.as_mut()) else {
            return;
        };
        // 先停掉旧的，同一时间只有一处监听键盘。
        watching.keyboard = None;
        let id = watching.id;
        let keyboard = self.watch_keyboard(id);
        if let Some(watching) = self.held.as_mut().and_then(|held| held.watching.as_mut()) {
            watching.keyboard = keyboard;
        }
    }

    /// 按当前的设置监听键盘；选了“不发送”，或没有辅助功能权限时返回空。
    fn watch_keyboard(&self, id: u64) -> Option<Box<dyn Send>> {
        let key = (*self.shortcut.borrow())?;
        let flow = self.flow.clone();
        self.backend.watch_shortcut(
            key,
            Box::new(move || lock_flow(&flow).should_swallow()),
            self.report(id, move |swallowed| MacEvent::ShortcutPressed {
                key,
                swallowed,
            }),
        )
    }

    /// 把系统回调里报告的一个真假值变成 `event`，送进会话任务的队。
    fn report(
        &self,
        watch: u64,
        event: impl Fn(bool) -> MacEvent + Send + Sync + 'static,
    ) -> Box<dyn Fn(bool) + Send + Sync> {
        let commands = self.commands.clone();
        Box::new(move |value| {
            if let Some(commands) = commands.upgrade() {
                let _ = commands.send(Command::Mac {
                    watch,
                    event: event(value),
                });
            }
        })
    }

    /// 下一次要自己醒来的时刻：结束的按键到点，或一轮说话断流的期限。
    fn wake_at(&self) -> Option<Instant> {
        let held = self.held.as_ref()?;
        match &held.ending {
            Some(ending) => Some(ending.due),
            None => held.round.map(|_| held.active_at + Self::stall_limit(held)),
        }
    }

    fn stall_limit(held: &Held) -> Duration {
        if held.continuous {
            CONTINUOUS_STALL_LIMIT
        } else {
            STALL_LIMIT
        }
    }

    async fn on_timer(&mut self) {
        let Some(held) = self.held.as_ref() else {
            return;
        };
        let now = Instant::now();
        if held.ending.as_ref().is_some_and(|ending| ending.due <= now) {
            self.finish_ending().await;
        } else if held.ending.is_none()
            && held.round.is_some()
            && held.active_at + Self::stall_limit(held) <= now
        {
            self.release(Some(MicEndReason::Stalled), true).await;
        }
    }

    /// 保证与上一次发键至少隔开 30 毫秒。
    fn space(&self) -> impl Future<Output = ()> + Send + 'static {
        let last = self.last_key;
        async move {
            if let Some(last) = last {
                tokio::time::sleep_until(last + KEY_SPACING).await;
            }
        }
    }

    fn post(&mut self, device: DeviceId, key: HostKey) -> Result<(), Response> {
        let result = post_key(
            &*self.backend,
            is_barred(&self.barred, device),
            *self.input_allowed.borrow(),
            key,
        );
        if result.is_ok() {
            self.last_key = Some(Instant::now());
        }
        result
    }

    /// 按“是谁要的”发说话快捷键：手机要的受手机的权限约束，用户自己按的只是把拦下的那一次还给焦点应用。
    fn post_talk(&mut self, own: bool, key: TalkShortcut) -> Result<(), Response> {
        if own {
            self.last_key = Some(Instant::now());
            return self
                .backend
                .post(HostKey::Talk(key))
                .map_err(|_| error(ErrorCode::Internal, "按键没有发出"));
        }
        match self.held.as_ref().map(|held| held.device) {
            Some(device) => self.post(device, HostKey::Talk(key)),
            None => Err(error(ErrorCode::MicNotHeld, "麦克风会话已结束")),
        }
    }

    async fn handle(&mut self, command: Command) {
        match command {
            Command::Frame {
                conn,
                sequence,
                frame,
            } => self.frame(conn, sequence, *frame).await,
            Command::Gone { conn, revoked } => {
                if self.holds(conn) {
                    self.release(None, !revoked).await;
                }
            }
            Command::Mac { watch, event } => self.mac_event(watch, event).await,
            Command::Request {
                conn,
                device,
                request,
                reply,
            } => match request {
                MicRequest::Start => {
                    let response = self.start(conn, device, reply.out.clone()).await;
                    reply.send(response);
                }
                MicRequest::Stop => {
                    if self.holds(conn) {
                        self.release(None, true).await;
                    }
                    reply.send(Response::Done);
                }
                MicRequest::Talk(_) | MicRequest::Mode(_) if !self.holds(conn) => {
                    reply.send(error(ErrorCode::MicNotHeld, "这台手机没有在使用麦克风"));
                }
                MicRequest::Talk(TalkPhase::Begin) => self.begin(Asker::Phone(reply)).await,
                MicRequest::Talk(TalkPhase::End) => self.end(Asker::Phone(reply)),
                MicRequest::Mode(continuous) => {
                    self.set_mode(continuous).await;
                    reply.send(Response::Done);
                }
            },
        }
    }

    /// 在按住说话和持续收音之间切换。开着的一轮先关掉。
    async fn set_mode(&mut self, continuous: bool) {
        if self
            .held
            .as_ref()
            .is_some_and(|held| held.continuous == continuous)
        {
            return;
        }
        self.close_round(true).await;
        let Some(held) = self.held.as_mut() else {
            return;
        };
        held.continuous = continuous;
        held.playing = continuous;
        held.demand = false;
        held.told = None;
        held.last_sequence = None;
        held.watching = None;
        held.jitter.reset();
        held.trimmer.reset();
        held.output.clear();
        self.holder.send_replace(Some(MicHolder {
            device_id: held.device,
            continuous,
        }));
        if continuous {
            held.tell_state();
            self.watch();
        }
    }

    async fn mac_event(&mut self, watch: u64, event: MacEvent) {
        let current = self.held.as_mut().filter(|held| {
            held.watching
                .as_ref()
                .is_some_and(|watching| watching.id == watch)
        });
        // 已经不留意了。这里只会是输入状态：按键在收尾时全部结算过(见 [`Self::close_round`])。
        let Some(held) = current else {
            return;
        };
        match event {
            MacEvent::InputInUse(in_use) => {
                held.demand = in_use;
                held.tell_state();
            }
            MacEvent::ShortcutPressed {
                key,
                swallowed: true,
            } => {
                if held.ending.is_some() {
                    held.queue.push_back(Queued::Press(key));
                } else {
                    self.toggle(key).await;
                }
            }
            // 焦点应用已经收到了这次按键：只更新状态，不再发键。
            MacEvent::ShortcutPressed {
                key,
                swallowed: false,
            } => {
                if let Some(ending) = held.ending.take() {
                    // 焦点应用收到的这一次就当是“结束”，等着发的那一次不用再发。
                    // 但它要是用户先前按下、被拦住的，就还欠着，排到最前面补上。
                    if ending.own {
                        held.queue.push_front(Queued::Press(ending.key));
                    }
                    held.playing = held.continuous;
                    held.answers.extend(
                        ending
                            .askers
                            .into_iter()
                            .map(|asker| (asker, Response::Done)),
                    );
                    // 后面还排着事的话，等 [`Self::run_queue`] 做完再报告和应答。
                    if held.queue.is_empty() {
                        held.settle();
                    }
                    return;
                }
                if held.round.take().is_some() {
                    held.drain();
                } else {
                    held.round = Some(Some(key));
                    held.heard = false;
                    held.active_at = Instant::now();
                }
                held.tell_state();
            }
        }
    }

    /// 用户按了一次说话快捷键，已经拦下：在说话就结束，没在说话就开始，两种都把这个键还给焦点应用。
    async fn toggle(&mut self, key: TalkShortcut) {
        if self.held.as_ref().is_some_and(|held| held.round.is_some()) {
            self.end(Asker::Keyboard(key));
        } else {
            self.begin(Asker::Keyboard(key)).await;
        }
    }

    /// 依次处理排着队的事，直到又有一个“结束”要等尾音。
    async fn run_queue(&mut self) {
        let mut ran = false;
        while let Some(next) = self
            .held
            .as_mut()
            .filter(|held| held.ending.is_none())
            .and_then(|held| held.queue.pop_front())
        {
            ran = true;
            match next {
                Queued::Press(key) => self.toggle(key).await,
                Queued::Begin(reply) => self.begin(Asker::Phone(reply)).await,
                Queued::End(reply) => self.end(Asker::Phone(reply)),
            }
        }
        // 排在后面的“开始”没能成功的话，手机还以为在说话：补报一次。
        if ran && let Some(held) = self.held.as_mut() {
            held.settle();
        }
    }

    fn holds(&self, conn: u64) -> bool {
        self.held.as_ref().is_some_and(|held| held.conn == conn)
    }

    async fn start(
        &mut self,
        conn: u64,
        device: DeviceId,
        out: mpsc::UnboundedSender<ServerFrame>,
    ) -> Response {
        if self.holds(conn) {
            return Response::Done;
        }
        // 接管：先替原来的持有者收尾，再为新的打开输出。打开失败时没有持有者。
        self.release(Some(MicEndReason::TakenOver), true).await;
        match self.backend.open_output() {
            Ok(output) => {
                self.held = Some(Held {
                    conn,
                    device,
                    out,
                    output,
                    jitter: JitterBuffer::new(),
                    trimmer: BacklogTrimmer::new(),
                    round: None,
                    playing: false,
                    continuous: false,
                    demand: false,
                    told: None,
                    watching: None,
                    active_at: Instant::now(),
                    heard: false,
                    last_sequence: None,
                    ending: None,
                    queue: VecDeque::new(),
                    answers: Vec::new(),
                });
                self.holder.send_replace(Some(MicHolder {
                    device_id: device,
                    continuous: false,
                }));
                Response::Done
            }
            Err(reason) => error(ErrorCode::MicUnavailable, &reason),
        }
    }

    async fn begin(&mut self, asker: Asker) {
        let Some(held) = self.held.as_mut() else {
            return;
        };
        if held.round.is_some() {
            // 重发的“开始”：这一轮已经开着，不再发键。
            asker.answer(Response::Done);
            return;
        }
        let asker = match asker {
            // 上一轮的结束键还在等尾音：排在它后面。
            Asker::Phone(reply) if held.ending.is_some() => {
                held.queue.push_back(Queued::Begin(reply));
                return;
            }
            asker => asker,
        };
        self.space().await;
        let (shortcut, own) = match asker {
            Asker::Keyboard(key) => (Some(key), true),
            Asker::Phone(_) => (*self.shortcut.borrow(), false),
        };
        let posted = match shortcut {
            Some(key) => self.post_talk(own, key),
            None => Ok(()),
        };
        if posted.is_ok()
            && let Some(held) = self.held.as_mut()
        {
            if !held.continuous {
                // 新的一轮：上一轮没播完的样本不能混进来。持续收音时别的应用可能正在读，不能清。
                held.output.clear();
                held.jitter.reset();
                held.trimmer.reset();
            }
            held.round = Some(shortcut);
            held.playing = true;
            held.heard = false;
            held.active_at = Instant::now();
        }
        // 没能开始也要报告：它要是接在一次“结束”后面，手机还以为在说话。
        if let Some(held) = self.held.as_mut() {
            held.tell_state();
        }
        asker.answer(done(&posted));
    }

    /// 结束开着的一轮。按键不在这里发：到了 `Ending::due`(没有尾音要等时就是现在)由 [`Self::on_timer`] 发出。
    fn end(&mut self, asker: Asker) {
        let Some(held) = self.held.as_mut() else {
            return;
        };
        let asker = match asker {
            Asker::Phone(reply) if held.ending.is_some() => {
                // 排着队的“开始”还没轮到就被结束了：两个都不发键。
                let mut cancelled = false;
                while let Some(item) = held.queue.pop_back() {
                    if let Queued::Begin(begin) = item {
                        begin.send(error(ErrorCode::BadRequest, "已取消"));
                        cancelled = true;
                    } else {
                        held.queue.push_back(item);
                        break;
                    }
                }
                if held.open_after_queue() {
                    // 前面还排着用户自己按的“开始”：等它开始了再结束。
                    held.queue.push_back(Queued::End(reply));
                } else if cancelled {
                    reply.send(Response::Done);
                } else if let Some(ending) = held.ending.as_mut() {
                    // 重发的“结束”：与正在等的那一次共用结果。
                    ending.askers.push(Asker::Phone(reply));
                }
                return;
            }
            asker => asker,
        };
        let Some(round) = held.round.take() else {
            asker.answer(Response::Done);
            return;
        };
        // 不足起播数量的短句也要播完。
        held.drain();
        // 用户自己按的，还给焦点应用的就是按下的那个键；手机要的，用这一轮开始时发出的那个键。
        let (key, own) = match asker {
            Asker::Keyboard(key) => (Some(key), true),
            Asker::Phone(_) => (round, false),
        };
        let Some(key) = key else {
            // 这一轮没有发过键(选了“不发送”)：没有要等的按键。
            held.playing = held.continuous;
            held.tell_state();
            asker.answer(Response::Done);
            return;
        };
        let now = Instant::now();
        let pending = pending_millis(0, held.output.buffered_samples());
        let since_last_frame = held.heard.then(|| now - held.active_at);
        let delay = end_key_delay(pending, since_last_frame).unwrap_or(Duration::ZERO);
        held.ending = Some(Ending {
            due: now + delay,
            key,
            own,
            askers: vec![asker],
        });
    }

    /// 结束的按键到点了：发键、告诉手机、应答。排着队的事随后由 [`Self::run_queue`] 接着做。
    async fn finish_ending(&mut self) {
        let Some(ending) = self.held.as_mut().and_then(|held| held.ending.take()) else {
            return;
        };
        self.space().await;
        let posted = self.post_talk(ending.own, ending.key);
        if let Some(held) = self.held.as_mut() {
            held.playing = held.continuous;
            held.answers.extend(
                ending
                    .askers
                    .into_iter()
                    .map(|asker| (asker, done(&posted))),
            );
            // 紧接着又要开始时不报告中间的“没在说话”，免得手机停下采集又马上重启。
            if held.queue.is_empty() {
                held.settle();
            }
        }
    }

    /// 立即关掉开着的一轮，把说话快捷键的账结清。
    ///
    /// 说话快捷键在听写软件里是开关，多按一次就把状态翻过来。所以先停止监听键盘，把已经报告、
    /// 还没处理的按键一起取出来，再按先后算：用户按下、被拦住的一次不少地还回去；算完听写还开着，
    /// 才替手机补一次把它关掉。`may_post` 为假时(配对被撤销)不补这一次。
    async fn close_round(&mut self, may_post: bool) {
        let Some(held) = self.held.as_mut() else {
            return;
        };
        let queue = std::mem::take(&mut held.queue);
        let mut open = held.round.is_some() || held.ending.is_some();
        // 听写要是开着，关它用的键：打开它的那一个。
        let mut key = held.round.take().flatten();
        let mut askers = Vec::new();
        // 用户按过的，以及是否被拦下。
        let mut presses = Vec::new();
        if let Some(ending) = held.ending.take() {
            key = Some(ending.key);
            askers = ending.askers;
            if ending.own {
                presses.push((ending.key, true));
            }
        }
        let ended = error(ErrorCode::MicNotHeld, "麦克风会话已结束");
        for item in queue {
            match item {
                Queued::Press(key) => presses.push((key, true)),
                Queued::Begin(reply) | Queued::End(reply) => reply.send(ended.clone()),
            }
        }
        if let Some(watching) = held.watching.as_mut() {
            let current = watching.id;
            // 停下来以后不会再有新的按键，正按着的那一次也已经报告。
            watching.keyboard = None;
            while let Ok(command) = self.inbox.try_recv() {
                match command {
                    Command::Mac {
                        watch,
                        event: MacEvent::ShortcutPressed { key, swallowed },
                    } if watch == current => presses.push((key, swallowed)),
                    other => self.backlog.push_back(other),
                }
            }
        }

        for (pressed, swallowed) in presses {
            if swallowed {
                self.space().await;
                let _ = self.post_talk(true, pressed);
            }
            open = !open;
            key = Some(pressed);
        }
        let closed = match key.filter(|_| open) {
            Some(key) if may_post => {
                self.space().await;
                self.post_talk(false, key)
            }
            Some(_) => Err(ended),
            None => Ok(()),
        };
        for asker in askers {
            asker.answer(done(&closed));
        }
    }

    async fn frame(&mut self, conn: u64, sequence: u32, frame: Frame) {
        let Some(held) = self.held.as_mut() else {
            return;
        };
        if held.conn != conn || !held.playing {
            return;
        }
        let now = Instant::now();
        held.active_at = now;
        held.heard = true;
        lock_flow(&self.flow).last_frame = Some(std::time::Instant::now());
        // 持续收音时手机每次重新开始采集都从 0 计数。帧在有序的通道上到达，序号没有变大就是新的一段，
        // 不能当成迟到的帧。不能只认 0：网络卡住时，手机会丢掉排在最前面的几帧。
        let restarted = held.last_sequence.is_some_and(|last| sequence <= last);
        held.last_sequence = Some(sequence);
        if held.continuous && restarted {
            held.jitter.reset();
            held.trimmer.reset();
        }
        if held.ending.is_some() {
            // 松开之后、结束的按键发出之前的尾音：抖动缓冲在收到“结束”时已经排空，这里按到达的顺序直接播。
            if !held.output.write(&frame) {
                self.release(Some(MicEndReason::OutputFailed), true).await;
            }
            return;
        }
        held.jitter.insert(sequence, frame, now - self.epoch);
        let mut failed = false;
        while let Some(ready) = held.jitter.pop() {
            let pending = pending_millis(
                held.jitter.buffered_frames(),
                held.output.buffered_samples(),
            );
            if !held
                .trimmer
                .should_drop(&ready, pending, held.jitter.target_frames())
            {
                failed |= !held.output.write(&ready);
            }
        }
        if failed {
            self.release(Some(MicEndReason::OutputFailed), true).await;
        }
    }

    /// 结束当前持有者的麦克风会话：关掉开着的一轮，停止输出，清除持有者。
    ///
    /// `may_post` 为假时(配对被撤销)不替它补发结束的按键。`notify` 不为空时把原因告诉那条连接。
    async fn release(&mut self, notify: Option<MicEndReason>, may_post: bool) {
        self.close_round(may_post).await;
        let Some(held) = self.held.take() else {
            return;
        };
        self.holder.send_replace(None);
        if let Some(reason) = notify {
            let _ = held.out.send(ServerFrame::Event {
                event: Event::MicEnded { reason },
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use tokio::sync::oneshot;

    use super::*;
    use crate::testing::FakeMic as Fake;

    struct World {
        hub: MicHub,
        fake: Arc<Fake>,
        input_allowed: watch::Sender<bool>,
        shortcut: watch::Sender<Option<TalkShortcut>>,
        barred: Barred,
    }

    /// 一条连接在测试里的样子。
    struct Phone {
        hub: MicHub,
        conn: u64,
        device: DeviceId,
        out: mpsc::UnboundedSender<ServerFrame>,
        events: mpsc::UnboundedReceiver<ServerFrame>,
    }

    const TALK: HostKey = HostKey::Talk(TalkShortcut::RIGHT_COMMAND);

    fn world() -> World {
        let fake = Fake::new();
        let input_allowed = watch::channel(true).0;
        let shortcut = watch::channel(Some(TalkShortcut::RIGHT_COMMAND)).0;
        let barred = Barred::default();
        let hub = MicHub::start(
            fake.clone(),
            input_allowed.subscribe(),
            shortcut.subscribe(),
            barred.clone(),
        );
        World {
            hub,
            fake,
            input_allowed,
            shortcut,
            barred,
        }
    }

    impl World {
        fn phone(&self, conn: u64) -> Phone {
            let (out, events) = mpsc::unbounded_channel();
            Phone {
                hub: self.hub.clone(),
                conn,
                device: DeviceId::random(),
                out,
                events,
            }
        }
    }

    impl Phone {
        /// 发一个请求。应答在真实的连接里与事件走同一条队；测试里把应答单独取出来，事件留在 `events`。
        fn ask(&self, request: MicRequest) -> oneshot::Receiver<Response> {
            let (out, mut frames) = mpsc::unbounded_channel();
            let (tx, rx) = oneshot::channel();
            let events = self.out.clone();
            tokio::spawn(async move {
                let mut tx = Some(tx);
                while let Some(frame) = frames.recv().await {
                    match frame {
                        ServerFrame::Response { response, .. } => {
                            if let Some(tx) = tx.take() {
                                let _ = tx.send(response);
                            }
                        }
                        event => {
                            let _ = events.send(event);
                        }
                    }
                }
            });
            self.hub
                .request(self.conn, self.device, request, Reply { id: 1, out });
            rx
        }

        /// 下一个事件。
        async fn event(&mut self) -> Event {
            match self.events.recv().await {
                Some(ServerFrame::Event { event }) => event,
                other => panic!("应当是事件，实际是 {other:?}"),
            }
        }

        /// 到此刻为止收到的持续收音状态：是否在说话、是否有应用在读取。
        fn states(&mut self) -> Vec<(bool, bool)> {
            let mut states = Vec::new();
            while let Ok(frame) = self.events.try_recv() {
                if let ServerFrame::Event {
                    event: Event::MicState { talking, demand },
                } = frame
                {
                    states.push((talking, demand));
                }
            }
            states
        }

        async fn mode(&self, continuous: bool) -> Response {
            self.ask(MicRequest::Mode(continuous)).await.unwrap()
        }

        async fn start(&self) -> Response {
            self.ask(MicRequest::Start).await.unwrap()
        }
        async fn begin(&self) -> Response {
            self.ask(MicRequest::Talk(TalkPhase::Begin)).await.unwrap()
        }
        async fn end(&self) -> Response {
            self.ask(MicRequest::Talk(TalkPhase::End)).await.unwrap()
        }
        /// 发一帧，第一个样本是 `tag`，方便认出它。
        fn frame(&self, sequence: u32, tag: i16) {
            self.hub
                .frame(self.conn, sequence, [tag; ch_audio::FRAME_SAMPLES]);
        }
    }

    /// 让会话任务把已经发出的命令处理完。
    async fn settle() {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }

    /// 等过两次发键之间的最小间隔：紧跟在开始之后的收尾要隔开 30 毫秒才发结束的按键。
    async fn past_key_spacing() {
        tokio::time::sleep(KEY_SPACING + Duration::from_millis(1)).await;
    }

    fn code(response: &Response) -> ErrorCode {
        match response {
            Response::Error { code, .. } => *code,
            other => panic!("应当是错误应答，实际是 {other:?}"),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn frames_play_only_between_begin_and_the_end_key() {
        let world = world();
        let phone = world.phone(1);
        assert_eq!(phone.start().await, Response::Done);

        phone.frame(0, 1);
        settle().await;
        assert_eq!(world.fake.played(), [0i16; 0], "还没开始说话，帧不播放");

        assert_eq!(phone.begin().await, Response::Done);
        phone.frame(0, 2);
        phone.frame(1, 3);
        assert_eq!(phone.end().await, Response::Done);
        phone.frame(2, 4);
        settle().await;

        assert_eq!(world.fake.played(), [2, 3], "结束的按键发出以后的帧不播放");
        assert_eq!(world.fake.keys(), [TALK, TALK]);
    }

    #[tokio::test(start_paused = true)]
    async fn playing_starts_once_ten_frames_are_buffered_and_a_short_utterance_plays_at_the_end() {
        let world = world();
        let phone = world.phone(1);
        phone.start().await;
        phone.begin().await;

        for sequence in 0..9 {
            phone.frame(sequence, sequence as i16 + 1);
        }
        settle().await;
        assert_eq!(world.fake.played(), [0i16; 0], "攒够 100 毫秒之前不播");
        phone.frame(9, 10);
        phone.frame(10, 11);
        settle().await;
        assert_eq!(world.fake.played(), (1..=11).collect::<Vec<i16>>());
        phone.end().await;

        // 下一轮只有 3 帧：到结束时全部播出，序号又从 0 开始也不会被当成迟到的帧。
        phone.begin().await;
        for sequence in 0..3 {
            phone.frame(sequence, 20 + sequence as i16);
        }
        phone.end().await;
        assert_eq!(world.fake.played()[11..], [20, 21, 22]);
    }

    #[tokio::test(start_paused = true)]
    async fn the_end_key_waits_for_the_tail_while_frames_keep_playing() {
        let world = world();
        let phone = world.phone(1);
        phone.start().await;
        phone.begin().await;
        phone.frame(0, 1);
        settle().await;
        // 输出里还有 100 毫秒没播：结束的按键要等 100 + 300 毫秒。
        world.fake.unread.store(4800, Ordering::Relaxed);
        let asked = Instant::now();

        let mut ending = phone.ask(MicRequest::Talk(TalkPhase::End));
        phone.frame(1, 2);
        assert!(
            tokio::time::timeout(Duration::from_millis(390), &mut ending)
                .await
                .is_err(),
            "尾音没播完之前不能应答"
        );
        assert_eq!(world.fake.keys(), [TALK], "尾音没播完之前不能发结束的按键");
        assert_eq!(world.fake.played(), [1, 2], "等待期间到的帧照常播放");

        assert_eq!(ending.await.unwrap(), Response::Done);
        assert_eq!(world.fake.keys(), [TALK, TALK]);
        let posted = world.fake.key_times()[1].1;
        assert_eq!(posted - asked, Duration::from_millis(400));
    }

    #[tokio::test(start_paused = true)]
    async fn with_nothing_flowing_the_end_key_goes_at_once() {
        let world = world();
        let phone = world.phone(1);
        phone.start().await;
        phone.begin().await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        let asked = Instant::now();

        assert_eq!(phone.end().await, Response::Done);

        let posted = world.fake.key_times()[1].1;
        assert_eq!(posted, asked);
    }

    #[tokio::test(start_paused = true)]
    async fn repeated_begin_and_end_never_post_a_second_key() {
        let world = world();
        let phone = world.phone(1);
        phone.start().await;

        assert_eq!(
            phone.end().await,
            Response::Done,
            "没有开着的一轮，结束不发键"
        );
        assert_eq!(world.fake.keys(), [TALK; 0]);
        assert_eq!(phone.begin().await, Response::Done);
        assert_eq!(phone.begin().await, Response::Done, "重发的开始");
        assert_eq!(world.fake.keys(), [TALK]);

        // 重发的结束与正在等尾音的那一次共用结果。
        world.fake.unread.store(4800, Ordering::Relaxed);
        let first = phone.ask(MicRequest::Talk(TalkPhase::End));
        let second = phone.ask(MicRequest::Talk(TalkPhase::End));
        assert_eq!(first.await.unwrap(), Response::Done);
        assert_eq!(second.await.unwrap(), Response::Done);
        assert_eq!(phone.end().await, Response::Done);
        assert_eq!(world.fake.keys(), [TALK, TALK]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_refused_begin_opens_no_round() {
        let world = world();
        let phone = world.phone(1);
        phone.start().await;
        world.fake.refuse(Some(KeyRefusal::ScreenLocked));

        assert_eq!(code(&phone.begin().await), ErrorCode::MacLocked);
        phone.frame(0, 1);
        settle().await;

        assert_eq!(world.fake.played(), [0i16; 0], "被拒的那一轮不播放");
        // 解锁后再按是新的一轮，照常发开始的按键。
        world.fake.refuse(None);
        assert_eq!(phone.begin().await, Response::Done);
        assert_eq!(world.fake.keys(), [TALK]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_refused_end_still_closes_the_round_and_is_never_made_up_later() {
        let world = world();
        let phone = world.phone(1);
        phone.start().await;
        phone.begin().await;
        world.input_allowed.send_replace(false);

        assert_eq!(code(&phone.end().await), ErrorCode::InputDisabled);

        world.input_allowed.send_replace(true);
        assert_eq!(
            phone.end().await,
            Response::Done,
            "那一轮已经关闭，再结束不发键"
        );
        assert_eq!(world.fake.keys(), [TALK]);
        // 下一次按下是新的一轮。
        assert_eq!(phone.begin().await, Response::Done);
        assert_eq!(world.fake.keys(), [TALK, TALK]);
        // 释放麦克风时只替新的一轮收尾一次。
        phone.ask(MicRequest::Stop).await.unwrap();
        assert_eq!(world.fake.keys(), [TALK, TALK, TALK]);
    }

    #[tokio::test(start_paused = true)]
    async fn with_no_shortcut_rounds_still_work_and_nothing_is_posted() {
        let world = world();
        world.shortcut.send_replace(None);
        // 连辅助功能权限都没有也不要紧：根本不发键。
        world.fake.refuse(Some(KeyRefusal::NeedsAccessibility));
        let phone = world.phone(1);
        phone.start().await;

        assert_eq!(phone.begin().await, Response::Done);
        phone.frame(0, 1);
        assert_eq!(phone.end().await, Response::Done);
        phone.ask(MicRequest::Stop).await.unwrap();

        assert_eq!(world.fake.played(), [1]);
        assert_eq!(world.fake.keys(), [TALK; 0]);
    }

    #[tokio::test(start_paused = true)]
    async fn the_round_keeps_the_shortcut_it_began_with() {
        let world = world();
        let phone = world.phone(1);
        phone.start().await;
        phone.begin().await;

        world
            .shortcut
            .send_replace(Some(TalkShortcut::RIGHT_CONTROL));
        phone.end().await;
        phone.begin().await;

        let control = HostKey::Talk(TalkShortcut::RIGHT_CONTROL);
        assert_eq!(world.fake.keys(), [TALK, TALK, control]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_new_round_discards_what_the_last_one_left_unplayed() {
        let world = world();
        let phone = world.phone(1);
        phone.start().await;

        phone.begin().await;
        phone.end().await;
        phone.begin().await;

        assert_eq!(
            world.fake.cleared.load(Ordering::Relaxed),
            2,
            "每一轮开始时清一次输出"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_begin_right_after_an_end_goes_after_the_end_key_without_extra_delay() {
        let world = world();
        let phone = world.phone(1);
        phone.start().await;
        phone.begin().await;
        phone.frame(0, 1);
        settle().await;
        let asked = Instant::now();

        let ending = phone.ask(MicRequest::Talk(TalkPhase::End));
        let next = phone.ask(MicRequest::Talk(TalkPhase::Begin));
        phone.frame(0, 9);
        assert_eq!(ending.await.unwrap(), Response::Done);
        assert_eq!(next.await.unwrap(), Response::Done);
        phone.frame(0, 2);
        settle().await;

        let keys = world.fake.key_times();
        assert_eq!(keys.len(), 3);
        assert_eq!(
            keys[1].1 - asked,
            Duration::from_millis(300),
            "结束等了尾音的余量"
        );
        assert_eq!(
            keys[2].1 - keys[1].1,
            KEY_SPACING,
            "紧跟着的开始只隔最小间隔"
        );
        // 新一轮的那一帧还在抖动缓冲里攒着，到这一轮结束时播出。
        assert_eq!(world.fake.played(), [1, 9]);
        phone.end().await;
        assert_eq!(world.fake.played(), [1, 9, 2]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_queued_begin_that_is_released_early_posts_nothing() {
        let world = world();
        let phone = world.phone(1);
        phone.start().await;
        phone.begin().await;
        phone.frame(0, 1);
        settle().await;

        let ending = phone.ask(MicRequest::Talk(TalkPhase::End));
        let next = phone.ask(MicRequest::Talk(TalkPhase::Begin));
        let cancelled = phone.ask(MicRequest::Talk(TalkPhase::End));

        assert_eq!(cancelled.await.unwrap(), Response::Done);
        assert_eq!(code(&next.await.unwrap()), ErrorCode::BadRequest);
        assert_eq!(ending.await.unwrap(), Response::Done);
        assert_eq!(
            world.fake.keys(),
            [TALK, TALK],
            "排队后又取消的那一轮不发键"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn another_connection_takes_over_only_after_the_old_round_is_closed() {
        let world = world();
        let (mut first, second) = (world.phone(1), world.phone(2));
        first.start().await;
        first.begin().await;
        first.frame(0, 1);
        settle().await;

        assert_eq!(second.start().await, Response::Done);

        assert_eq!(
            world.fake.keys(),
            [TALK, TALK],
            "替被接管的那一轮补发一次结束"
        );
        assert_eq!(
            first.event().await,
            Event::MicEnded {
                reason: MicEndReason::TakenOver
            }
        );
        assert_eq!(
            world.fake.open.load(Ordering::Relaxed),
            1,
            "旧的输出已经关闭"
        );
        // 旧连接上迟到的帧和请求都不影响新的持有者。
        first.frame(1, 7);
        assert_eq!(code(&first.begin().await), ErrorCode::MicNotHeld);
        assert_eq!(first.ask(MicRequest::Stop).await.unwrap(), Response::Done);
        assert_eq!(second.begin().await, Response::Done);
        second.frame(0, 2);
        assert_eq!(second.end().await, Response::Done);
        // 被接管的那一轮还没起播的帧随它一起作废；旧连接迟到的帧没有混进来。
        assert_eq!(world.fake.played(), [2]);
        assert_eq!(world.fake.keys(), [TALK, TALK, TALK, TALK]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_takeover_merges_the_end_that_was_waiting_for_the_tail() {
        let world = world();
        let (first, second) = (world.phone(1), world.phone(2));
        first.start().await;
        first.begin().await;
        world.fake.unread.store(48_000, Ordering::Relaxed);
        let ending = first.ask(MicRequest::Talk(TalkPhase::End));
        settle().await;

        second.start().await;

        assert_eq!(ending.await.unwrap(), Response::Done);
        assert_eq!(
            world.fake.keys(),
            [TALK, TALK],
            "等着的结束与接管时的收尾合并，只发一次"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_dropped_connection_closes_its_round_unless_keys_are_not_allowed() {
        // 正常断开：补发一次结束。
        let world = world();
        let phone = world.phone(1);
        phone.start().await;
        phone.begin().await;
        world.hub.gone(1, false);
        past_key_spacing().await;
        assert_eq!(world.fake.keys(), [TALK, TALK]);
        assert_eq!(*world.hub.holder().borrow(), None);
        assert_eq!(world.fake.open.load(Ordering::Relaxed), 0);

        // 配对被撤销：不补发。
        let world = self::world();
        let phone = world.phone(1);
        phone.start().await;
        phone.begin().await;
        world.hub.gone(1, true);
        past_key_spacing().await;
        assert_eq!(world.fake.keys(), [TALK]);

        // 断开时 Mac 已经关闭了手机输入：不补发，之后也不补。
        let world = self::world();
        let phone = world.phone(1);
        phone.start().await;
        phone.begin().await;
        world.input_allowed.send_replace(false);
        world.hub.gone(1, false);
        past_key_spacing().await;
        world.input_allowed.send_replace(true);
        past_key_spacing().await;
        assert_eq!(world.fake.keys(), [TALK]);

        // 不是持有者的连接断开：什么都不发生。
        let world = self::world();
        let phone = world.phone(1);
        phone.start().await;
        phone.begin().await;
        world.hub.gone(2, false);
        past_key_spacing().await;
        assert_eq!(world.fake.keys(), [TALK]);
        assert!(world.hub.holder().borrow().is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn a_round_that_goes_silent_for_two_seconds_is_closed_as_stalled() {
        let world = world();
        let mut phone = world.phone(1);
        phone.start().await;
        phone.begin().await;
        phone.frame(0, 1);
        settle().await;

        tokio::time::sleep(Duration::from_millis(1900)).await;
        assert_eq!(world.fake.keys(), [TALK], "还没到 2 秒");
        tokio::time::sleep(Duration::from_millis(200)).await;

        assert_eq!(world.fake.keys(), [TALK, TALK]);
        assert_eq!(
            phone.event().await,
            Event::MicEnded {
                reason: MicEndReason::Stalled
            }
        );
        assert_eq!(*world.hub.holder().borrow(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn holding_the_microphone_without_talking_never_stalls() {
        let world = world();
        let phone = world.phone(1);
        phone.start().await;

        tokio::time::sleep(Duration::from_secs(600)).await;

        assert!(world.hub.holder().borrow().is_some());
        assert_eq!(phone.begin().await, Response::Done);
    }

    #[tokio::test(start_paused = true)]
    async fn editing_keys_need_no_holder_but_obey_the_switch_and_the_lock() {
        let world = world();

        assert_eq!(
            world.hub.press(DeviceId::random(), MicKey::Return),
            Response::Done
        );
        assert_eq!(
            world.hub.press(DeviceId::random(), MicKey::ShiftReturn),
            Response::Done
        );
        assert_eq!(
            world.hub.press(DeviceId::random(), MicKey::Backspace),
            Response::Done
        );
        assert_eq!(
            world.fake.keys(),
            [HostKey::Return, HostKey::ShiftReturn, HostKey::Backspace]
        );

        world.input_allowed.send_replace(false);
        assert_eq!(
            code(&world.hub.press(DeviceId::random(), MicKey::Return)),
            ErrorCode::InputDisabled
        );
        world.input_allowed.send_replace(true);
        world.fake.refuse(Some(KeyRefusal::ScreenLocked));
        assert_eq!(
            code(&world.hub.press(DeviceId::random(), MicKey::Return)),
            ErrorCode::MacLocked
        );
        world.fake.refuse(Some(KeyRefusal::NeedsAccessibility));
        assert_eq!(
            code(&world.hub.press(DeviceId::random(), MicKey::Return)),
            ErrorCode::NeedsAccessibility
        );
        assert_eq!(world.fake.keys().len(), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn a_missing_driver_leaves_nobody_holding_even_after_a_takeover() {
        let world = world();
        let (mut first, second) = (world.phone(1), world.phone(2));
        first.start().await;
        world.fake.driver_missing.store(true, Ordering::Relaxed);

        let response = second.start().await;

        assert_eq!(code(&response), ErrorCode::MicUnavailable);
        assert_eq!(*world.hub.holder().borrow(), None);
        assert_eq!(
            first.event().await,
            Event::MicEnded {
                reason: MicEndReason::TakenOver
            }
        );
        assert_eq!(code(&second.begin().await), ErrorCode::MicNotHeld);
    }

    #[tokio::test(start_paused = true)]
    async fn starting_again_on_the_same_connection_keeps_the_output() {
        let world = world();
        let phone = world.phone(1);
        phone.start().await;
        phone.begin().await;

        assert_eq!(phone.start().await, Response::Done);

        assert_eq!(world.fake.open.load(Ordering::Relaxed), 1);
        assert_eq!(world.fake.keys(), [TALK], "重复申请不会结束开着的一轮");
    }

    #[tokio::test(start_paused = true)]
    async fn a_key_still_waiting_for_its_spacing_is_dropped_once_the_pairing_is_revoked() {
        let world = world();
        let phone = world.phone(1);
        phone.start().await;
        phone.begin().await;

        // 结束的按键紧跟在开始之后，要先隔开 30 毫秒；就在这段等待里配对被撤销。
        let ending = phone.ask(MicRequest::Talk(TalkPhase::End));
        settle().await;
        world.barred.lock().unwrap().push(phone.device);
        let reply = ending.await.unwrap();

        assert_eq!(code(&reply), ErrorCode::MicNotHeld);
        assert_eq!(world.fake.keys(), [TALK], "撤销之后不再发键");
        // 编辑键同样不发。
        assert_eq!(
            code(&world.hub.press(phone.device, MicKey::Return)),
            ErrorCode::MicNotHeld
        );
        // 连接随后结束，收尾也不补发。
        world.hub.gone(1, false);
        past_key_spacing().await;
        assert_eq!(world.fake.keys(), [TALK]);
    }

    // ---- 持续收音 ----

    /// 持有麦克风并进入持续收音的一台手机。
    async fn continuous(world: &World) -> Phone {
        let phone = world.phone(1);
        phone.start().await;
        assert_eq!(phone.mode(true).await, Response::Done);
        phone
    }

    /// 从 0 起连续发若干帧，第一个样本都是 `tag`。
    fn frames(phone: &Phone, count: u32, tag: i16) {
        for sequence in 0..count {
            phone.frame(sequence, tag);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn entering_continuous_mode_reports_the_state_and_starts_watching() {
        let world = world();
        assert_eq!(world.fake.watched(), None);

        let mut phone = continuous(&world).await;
        settle().await;

        assert_eq!(phone.states(), [(false, false)]);
        assert_eq!(
            world.fake.watched(),
            Some(Some(TalkShortcut::RIGHT_COMMAND))
        );
        // 按住说话时不监听键盘。
        phone.mode(false).await;
        assert_eq!(world.fake.watched(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn an_app_reading_the_device_asks_for_audio_without_any_key() {
        let world = world();
        let mut phone = continuous(&world).await;

        world.fake.set_input_in_use(true);
        settle().await;
        assert_eq!(phone.states(), [(false, false), (false, true)]);
        frames(&phone, 12, 5);
        settle().await;
        assert_eq!(
            world.fake.played().len(),
            12,
            "没有按过快捷键，声音也送进去"
        );
        world.fake.set_input_in_use(false);
        settle().await;

        assert_eq!(phone.states(), [(false, false)]);
        assert_eq!(world.fake.keys(), [TALK; 0], "按需采集不发任何按键");
    }

    #[tokio::test(start_paused = true)]
    async fn a_press_on_the_keyboard_starts_talking_without_posting_a_key() {
        let world = world();
        let mut phone = continuous(&world).await;

        // 没有声音在流动：按键原样交给焦点应用。
        assert!(!world.fake.press_shortcut());
        settle().await;

        assert_eq!(phone.states(), [(false, false), (true, false)]);
        assert_eq!(
            world.fake.keys(),
            [TALK; 0],
            "焦点应用已经收到了，不能再发一次"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_press_that_ends_talking_is_held_back_until_the_tail_has_played() {
        let world = world();
        let mut phone = continuous(&world).await;
        world.fake.press_shortcut();
        settle().await;
        frames(&phone, 12, 1);
        settle().await;
        world.fake.unread.store(4800, Ordering::Relaxed);
        phone.states();
        let pressed = Instant::now();

        assert!(world.fake.press_shortcut(), "声音还在流动，按键先拦下");
        tokio::time::sleep(Duration::from_millis(390)).await;
        assert_eq!(world.fake.keys(), [TALK; 0], "尾音没播完，按键还没交出去");
        assert_eq!(
            phone.states(),
            [(false, false); 0],
            "手机要继续采集，还不能告诉它结束了"
        );
        phone.frame(12, 2);
        tokio::time::sleep(Duration::from_millis(20)).await;

        assert_eq!(world.fake.keys(), [TALK]);
        assert_eq!(
            world.fake.key_times()[0].1 - pressed,
            Duration::from_millis(400)
        );
        assert_eq!(
            world.fake.played().last(),
            Some(&2),
            "等待期间到的尾音播出去了"
        );
        assert_eq!(phone.states(), [(false, false)]);
    }

    #[tokio::test(start_paused = true)]
    async fn the_users_own_press_is_given_back_even_when_phone_input_is_off() {
        let world = world();
        let phone = continuous(&world).await;
        world.fake.press_shortcut();
        settle().await;
        frames(&phone, 12, 1);
        settle().await;
        world.input_allowed.send_replace(false);

        assert!(world.fake.press_shortcut());
        tokio::time::sleep(Duration::from_secs(2)).await;

        assert_eq!(
            world.fake.keys(),
            [TALK],
            "这是用户自己按的，只是晚一点交出去"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn the_phone_button_and_the_keyboard_share_one_state() {
        let world = world();
        let mut phone = continuous(&world).await;

        // 键盘开始，手机结束：结束时由 Mac 发一次键。
        world.fake.press_shortcut();
        settle().await;
        assert_eq!(
            phone.begin().await,
            Response::Done,
            "已经在说话，手机再点开始不发键"
        );
        assert_eq!(world.fake.keys(), [TALK; 0]);
        assert_eq!(phone.end().await, Response::Done);
        assert_eq!(world.fake.keys(), [TALK]);

        // 手机开始，键盘结束(没有声音在流动，按键直接放行)：不再发键。
        assert_eq!(phone.begin().await, Response::Done);
        assert_eq!(world.fake.keys(), [TALK, TALK]);
        assert!(!world.fake.press_shortcut());
        settle().await;
        assert_eq!(world.fake.keys(), [TALK, TALK]);
        assert_eq!(
            phone.states(),
            [
                (false, false),
                (true, false),
                (false, false),
                (true, false),
                (false, false)
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn the_state_is_reported_before_the_answer() {
        let world = world();
        let phone = world.phone(1);
        phone.start().await;
        phone.mode(true).await;
        // 直接看同一条队里的先后。
        let (out, mut frames) = mpsc::unbounded_channel();
        let watcher = world.phone(1);
        watcher.hub.request(
            1,
            phone.device,
            MicRequest::Talk(TalkPhase::Begin),
            Reply { id: 9, out },
        );
        settle().await;

        // 状态事件走持有者的队，应答走请求的队；真实连接里两者是同一条。
        assert!(matches!(
            frames.recv().await,
            Some(ServerFrame::Response {
                id: 9,
                response: Response::Done
            })
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn pressing_again_right_after_the_end_starts_the_next_sentence_without_a_gap() {
        let world = world();
        let mut phone = continuous(&world).await;
        world.fake.press_shortcut();
        settle().await;
        frames(&phone, 12, 1);
        settle().await;
        phone.states();

        assert!(world.fake.press_shortcut());
        settle().await;
        assert!(
            world.fake.press_shortcut(),
            "上一次还在等尾音，这一次也要排在它后面"
        );
        tokio::time::sleep(Duration::from_secs(1)).await;

        let keys = world.fake.key_times();
        assert_eq!(keys.len(), 2, "两次按键都还给了焦点应用");
        assert_eq!(keys[1].1 - keys[0].1, KEY_SPACING);
        assert_eq!(
            phone.states(),
            [(false, false); 0],
            "中间没有报告“没在说话”，手机不用重启采集"
        );
        assert_eq!(phone.end().await, Response::Done);
    }

    #[tokio::test(start_paused = true)]
    async fn a_new_stretch_of_capture_starts_counting_from_zero() {
        let world = world();
        let phone = continuous(&world).await;
        world.fake.set_input_in_use(true);
        settle().await;
        frames(&phone, 20, 1);
        settle().await;

        // 手机停下又重新开始采集，序号从 0 重来。
        frames(&phone, 15, 2);
        settle().await;

        let played = world.fake.played();
        assert_eq!(played.iter().filter(|tag| **tag == 2).count(), 15);
    }

    #[tokio::test(start_paused = true)]
    async fn leaving_continuous_mode_closes_the_round_the_keyboard_opened() {
        let world = world();
        let phone = continuous(&world).await;
        world.fake.press_shortcut();
        settle().await;

        assert_eq!(phone.mode(false).await, Response::Done);

        assert_eq!(world.fake.keys(), [TALK]);
        phone.frame(0, 7);
        settle().await;
        assert_eq!(
            world.fake.played(),
            [0i16; 0],
            "回到按住说话，没开始之前的帧不播"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn changing_the_shortcut_while_continuous_watches_the_new_key() {
        let world = world();
        let _phone = continuous(&world).await;

        world
            .shortcut
            .send_replace(Some(TalkShortcut::RIGHT_CONTROL));
        settle().await;
        assert_eq!(
            world.fake.watched(),
            Some(Some(TalkShortcut::RIGHT_CONTROL))
        );
        world.shortcut.send_replace(None);
        settle().await;

        assert_eq!(
            world.fake.watched(),
            Some(None),
            "不发送快捷键时不监听键盘，但仍留意有没有应用在读取"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn talking_from_the_keyboard_waits_longer_for_the_phone_to_start_capturing() {
        let world = world();
        let mut phone = continuous(&world).await;
        world.fake.press_shortcut();
        settle().await;

        tokio::time::sleep(Duration::from_millis(4500)).await;
        assert!(
            world.hub.holder().borrow().is_some(),
            "手机可能还在启动采集"
        );
        tokio::time::sleep(Duration::from_secs(1)).await;

        assert_eq!(*world.hub.holder().borrow(), None);
        phone.states();
        assert_eq!(world.fake.watched(), None, "不再监听键盘");
    }

    #[tokio::test(start_paused = true)]
    async fn only_the_holder_can_switch_the_mode() {
        let world = world();
        let other = world.phone(2);

        assert_eq!(code(&other.mode(true).await), ErrorCode::MicNotHeld);
        assert_eq!(world.fake.watched(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn the_holder_says_which_mode_the_phone_is_in() {
        let world = world();
        let phone = world.phone(1);
        let holder = world.hub.holder();
        let mode = || (*holder.borrow()).map(|now| (now.device_id, now.continuous));

        phone.start().await;
        assert_eq!(mode(), Some((phone.device, false)));
        phone.mode(true).await;
        assert_eq!(mode(), Some((phone.device, true)));
        phone.mode(false).await;
        assert_eq!(mode(), Some((phone.device, false)));
        phone.ask(MicRequest::Stop).await.unwrap();
        assert_eq!(mode(), None);
    }

    const CONTROL: HostKey = HostKey::Talk(TalkShortcut::RIGHT_CONTROL);

    /// 键盘开始了一轮，而且声音正在流动：之后再按快捷键会被拦下。
    async fn talking_from_keyboard(world: &World) -> Phone {
        let mut phone = continuous(world).await;
        world.fake.press_shortcut();
        settle().await;
        frames(&phone, 12, 1);
        settle().await;
        phone.states();
        phone
    }

    #[tokio::test(start_paused = true)]
    async fn every_press_behind_a_waiting_end_is_given_back() {
        let world = world();
        let mut phone = talking_from_keyboard(&world).await;

        // 第一下结束这一轮，后两下都排在它后面：不能互相抵消，焦点应用要收到三次。
        for _ in 0..3 {
            assert!(world.fake.press_shortcut());
            settle().await;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;

        assert_eq!(world.fake.keys(), [TALK, TALK, TALK]);
        let times = world.fake.key_times();
        assert!(
            times
                .windows(2)
                .all(|pair| pair[1].1 - pair[0].1 >= KEY_SPACING)
        );
        assert_eq!(phone.states(), [(false, false)]);
    }

    #[tokio::test(start_paused = true)]
    async fn presses_still_waiting_are_given_back_when_the_phone_goes_away() {
        for revoked in [false, true] {
            let world = world();
            let phone = talking_from_keyboard(&world).await;
            assert!(world.fake.press_shortcut());
            settle().await;
            assert!(world.fake.press_shortcut());
            settle().await;
            assert_eq!(world.fake.keys(), [TALK; 0], "都还在等尾音");

            world.hub.gone(phone.conn, revoked);
            tokio::time::sleep(Duration::from_millis(100)).await;

            // 用户自己按的两次都要还，与配对无关。它们一关一开，手机却走了：
            // 配对还在的话再替这一轮收尾，不能留下一个收不到声音的听写。
            let expected = if revoked { 2 } else { 3 };
            assert_eq!(world.fake.keys(), vec![TALK; expected], "撤销={revoked}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_press_is_given_back_even_if_the_round_began_without_a_shortcut() {
        let world = world();
        world.shortcut.send_replace(None);
        let mut phone = continuous(&world).await;
        assert_eq!(phone.begin().await, Response::Done);
        // 说话途中在设置里选了快捷键，再用它结束。
        world
            .shortcut
            .send_replace(Some(TalkShortcut::RIGHT_CONTROL));
        settle().await;
        frames(&phone, 12, 1);
        settle().await;
        phone.states();

        assert!(world.fake.press_shortcut());
        tokio::time::sleep(Duration::from_secs(1)).await;

        assert_eq!(world.fake.keys(), [CONTROL]);
        assert_eq!(phone.states(), [(false, false)]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_key_held_down_while_the_shortcut_changes_comes_back_as_the_same_key() {
        let world = world();
        let mut phone = talking_from_keyboard(&world).await;

        assert!(world.fake.hold_shortcut());
        world
            .shortcut
            .send_replace(Some(TalkShortcut::RIGHT_CONTROL));
        tokio::time::sleep(Duration::from_secs(1)).await;

        assert_eq!(world.fake.keys(), [TALK], "按下的是右⌘，不能补成右⌃");
        assert_eq!(phone.states(), [(false, false)]);
        assert_eq!(
            world.fake.watched(),
            Some(Some(TalkShortcut::RIGHT_CONTROL))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_key_held_down_while_the_phone_leaves_comes_back() {
        let world = world();
        let phone = talking_from_keyboard(&world).await;
        assert!(world.fake.hold_shortcut());

        phone.ask(MicRequest::Stop).await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;

        assert_eq!(
            world.fake.keys(),
            [TALK],
            "用户按的这一次就是结束，再多按一次会把听写又打开"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn changing_the_shortcut_keeps_watching_whether_an_app_is_reading() {
        let world = world();
        let mut phone = continuous(&world).await;
        world.fake.set_input_in_use(true);
        settle().await;
        phone.states();

        // 换快捷键的时候驱动正好不可用：重新留意会失败。
        world.fake.input_unwatchable.store(true, Ordering::Relaxed);
        world
            .shortcut
            .send_replace(Some(TalkShortcut::RIGHT_CONTROL));
        settle().await;
        assert_eq!(phone.states(), [(false, false); 0], "还有应用在读取");
        world.fake.set_input_in_use(false);
        settle().await;

        assert_eq!(phone.states(), [(false, false)], "读取停了要让手机停止采集");
    }

    #[tokio::test(start_paused = true)]
    async fn a_new_stretch_is_recognised_even_when_its_first_frames_were_dropped() {
        let world = world();
        let phone = continuous(&world).await;
        world.fake.set_input_in_use(true);
        settle().await;
        for sequence in 0..200 {
            phone.frame(sequence, 1);
        }
        settle().await;

        // 手机重新开始采集，开头的几帧在发送队列里被挤掉了。
        for sequence in 5..20 {
            phone.frame(sequence, 2);
        }
        settle().await;

        let played = world.fake.played();
        assert_eq!(played.iter().filter(|tag| **tag == 2).count(), 15);
    }

    #[tokio::test(start_paused = true)]
    async fn the_phone_hears_the_new_state_before_the_answer_on_the_same_line() {
        let world = world();
        let device = DeviceId::random();
        let (out, mut line) = mpsc::unbounded_channel();
        let ask = |id, request| {
            world.hub.request(
                1,
                device,
                request,
                Reply {
                    id,
                    out: out.clone(),
                },
            );
        };
        ask(1, MicRequest::Start);
        ask(2, MicRequest::Mode(true));
        ask(3, MicRequest::Talk(TalkPhase::Begin));
        settle().await;
        for sequence in 0..12 {
            world.hub.frame(1, sequence, [1; ch_audio::FRAME_SAMPLES]);
        }
        settle().await;
        while line.try_recv().is_ok() {}

        // 手机点了停止，正在等尾音；这时用户自己按的快捷键已经放行，焦点应用收到了。
        ask(4, MicRequest::Talk(TalkPhase::End));
        settle().await;
        world.fake.press_passing();
        settle().await;

        assert!(
            matches!(
                line.try_recv(),
                Ok(ServerFrame::Event {
                    event: Event::MicState { talking: false, .. }
                })
            ),
            "先报告停了"
        );
        assert!(
            matches!(line.try_recv(), Ok(ServerFrame::Response { id: 4, .. })),
            "再应答"
        );
        assert_eq!(world.fake.keys(), [TALK], "用户自己按掉了，不再补发");
    }

    #[tokio::test(start_paused = true)]
    async fn a_press_let_through_does_not_cancel_the_one_held_back_before_it() {
        let world = world();
        let mut phone = talking_from_keyboard(&world).await;
        assert!(world.fake.press_shortcut());
        settle().await;

        // 拦截中途失效，第二下直接到了焦点应用；先前拦下的那一下仍然欠着。
        world.fake.press_passing();
        tokio::time::sleep(Duration::from_millis(100)).await;

        assert_eq!(world.fake.keys(), [TALK]);
        assert_eq!(phone.states(), [(false, false); 0], "停了又开始，仍在说话");
    }

    #[tokio::test(start_paused = true)]
    async fn a_press_reported_just_as_the_phone_leaves_is_the_one_that_ends_the_round() {
        let world = world();
        let phone = talking_from_keyboard(&world).await;

        // 手机断开已经排进队里、还没处理，用户这时按了结束。
        world.hub.gone(phone.conn, false);
        assert!(world.fake.press_shortcut());
        tokio::time::sleep(Duration::from_millis(100)).await;

        assert_eq!(world.fake.keys(), [TALK]);
    }

    #[tokio::test(start_paused = true)]
    async fn when_the_queued_start_fails_the_phone_hears_the_final_state_first() {
        let world = world();
        let device = DeviceId::random();
        let (out, mut line) = mpsc::unbounded_channel();
        let ask = |id, request| {
            world.hub.request(
                1,
                device,
                request,
                Reply {
                    id,
                    out: out.clone(),
                },
            );
        };
        ask(1, MicRequest::Start);
        ask(2, MicRequest::Mode(true));
        ask(3, MicRequest::Talk(TalkPhase::Begin));
        settle().await;
        for sequence in 0..12 {
            world.hub.frame(1, sequence, [1; ch_audio::FRAME_SAMPLES]);
        }
        settle().await;
        while line.try_recv().is_ok() {}

        // 手机点了停止，用户紧接着又按了开始；轮到它们发键时 Mac 已经锁屏。
        ask(4, MicRequest::Talk(TalkPhase::End));
        settle().await;
        assert!(world.fake.press_shortcut());
        world.fake.refuse(Some(KeyRefusal::ScreenLocked));
        tokio::time::sleep(Duration::from_secs(1)).await;

        assert!(
            matches!(
                line.try_recv(),
                Ok(ServerFrame::Event {
                    event: Event::MicState { talking: false, .. }
                })
            ),
            "先报告停了"
        );
        assert!(matches!(
            line.try_recv(),
            Ok(ServerFrame::Response { id: 4, .. })
        ));
    }
}
