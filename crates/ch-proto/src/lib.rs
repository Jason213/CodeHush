//! 手机与 Mac 之间在加密通道里传递的信息。
//!
//! 全部用 JSON 编码。新版本可以增加字段和枚举取值，旧版本必须能忽略它们，
//! 所以解码时不认识的字段一律忽略，不认识的状态落到 `Unknown`。

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// 协议版本。不兼容的改动才需要加一。
pub const PROTOCOL_VERSION: u16 = 1;

/// 编解码错误。
#[derive(Debug, thiserror::Error)]
#[error("信息格式不符：{0}")]
pub struct ProtoError(String);

/// 一次最多给多少行终端文字。
pub const MAX_TERMINAL_LINES: u32 = 2000;

/// 手机发给 Mac 的请求。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Request {
    /// 让 Mac 重新读一遍 cmux，返回最新的完整快照。
    GetSnapshot,
    /// 读取一个会话最近的终端文字。
    #[serde(rename_all = "camelCase")]
    ReadTerminal {
        /// 目标会话。
        surface_id: String,
        /// 最近多少行。
        lines: u32,
    },
    /// 向一个会话输入文字。
    #[serde(rename_all = "camelCase")]
    SendText {
        /// 目标会话。
        surface_id: String,
        /// 手机看到的该会话所属工作区，用来防止投错。
        workspace_id: String,
        /// 要输入的文字。
        text: String,
        /// 输入后是否提交。
        submit: bool,
    },
    /// 向一个会话发送按键。
    #[serde(rename_all = "camelCase")]
    SendKey {
        /// 目标会话。
        surface_id: String,
        /// 手机看到的该会话所属工作区。
        workspace_id: String,
        /// 按键。
        key: Key,
    },
    /// 读取一个会话的对话记录。
    #[serde(rename_all = "camelCase")]
    ReadConversation {
        /// 目标会话。
        surface_id: String,
        /// 上一页给出的位置，读取它之前的内容；不给时读取最新的一页。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<u64>,
    },
    /// 读取对话里的一张图片。
    #[serde(rename_all = "camelCase")]
    ReadImage {
        /// 目标会话。
        surface_id: String,
        /// 哪一张，来自 [`ConversationItem::images`]。
        image: String,
    },
    /// 新建一个终端会话：放进已有的工作区，或连同一个新的工作区。
    CreateSession {
        /// 新会话放在哪里。
        place: Place,
        /// 新终端里先启动什么。
        launch: Launch,
    },
    /// 列出 Mac 上一个文件夹里的文件夹，新建工作区时选目录用。只给名称，不给文件。
    ///
    /// 快照里 [`Snapshot::folders_supported`] 为假的 Mac 不认识它，不会应答。
    ListFolders {
        /// 绝对路径。不给时由 Mac 选一处开始：最近用过的目录多半在的地方。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    /// 关闭一个会话，里面正在运行的程序随之结束。工作区里只有它时，工作区一起关闭。
    ///
    /// 快照里 [`Snapshot::manage_supported`] 为假的 Mac 不认识它，不会应答，下面两个也一样。
    #[serde(rename_all = "camelCase")]
    CloseSession {
        /// 目标会话。
        surface_id: String,
        /// 会话所在的工作区。
        workspace_id: String,
    },
    /// 给会话改名。
    #[serde(rename_all = "camelCase")]
    RenameSession {
        /// 目标会话。
        surface_id: String,
        /// 会话所在的工作区。
        workspace_id: String,
        /// 新名称，空表示恢复成自动的标题。
        title: String,
    },
    /// 给工作区改名。
    #[serde(rename_all = "camelCase")]
    RenameWorkspace {
        /// 目标工作区。
        workspace_id: String,
        /// 新名称，空表示恢复成自动的标题。
        title: String,
    },
    /// 申请麦克风：Mac 打开并启动虚拟麦克风的输出，这条连接成为持有者。
    MicStart,
    /// 释放麦克风。
    MicStop,
    /// 一轮说话的边界。Mac 在这里发出(或按规则不必发)说话快捷键之后才应答。
    MicTalk {
        /// 开始还是结束。
        phase: TalkPhase,
    },
    /// 持续收音的开关。开着时 Mac 会用 `micState` 告诉手机什么时候该采集。要先持有麦克风。
    MicMode {
        /// 是否进入持续收音；否则是按住说话。
        continuous: bool,
    },
    /// 向 Mac 的焦点窗口发一个键。不要求持有麦克风。
    MicKey {
        /// 按键。
        key: MicKey,
    },
    /// 取网页版登记锁屏提醒要用的公钥。这台 Mac 没有带上网页版时返回错误。
    GetWebPushKey,
    /// 登记这个网页的推送地址，替换之前的。之后有会话等用户确认、网页又没有显示着时，Mac 会往这里推送。
    SetWebPush {
        /// 浏览器给的推送地址。
        target: WebPushTarget,
    },
    /// 网页此刻有没有显示在用户面前。显示着时 Mac 不推送。
    WebVisible {
        /// 是否显示着。
        visible: bool,
    },
    /// 探测连接是否仍然有效。
    Ping,
}

/// 浏览器给网页分配的推送地址(Web Push 的一份订阅)。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebPushTarget {
    /// 推送服务的网址。
    pub endpoint: String,
    /// 浏览器的公钥，推送的内容用它加密。base64url，不带填充。
    pub p256dh: String,
    /// 浏览器给的认证密钥。base64url，不带填充。
    pub auth: String,
}

/// 一轮说话的边界。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TalkPhase {
    /// 开始说话。
    Begin,
    /// 结束说话。
    End,
}

/// 麦克风模式下可以发给 Mac 焦点窗口的键。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MicKey {
    /// 回车。
    Return,
    /// Shift+回车。
    ShiftReturn,
    /// 退格。
    Backspace,
    /// 数字 1，用来选焦点窗口里的选项，下同。
    Digit1,
    /// 数字 2。
    Digit2,
    /// 数字 3。
    Digit3,
    /// 数字 4。
    Digit4,
    /// 数字 5。
    Digit5,
}

/// 新会话放在哪里。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Place {
    /// 已有的一个工作区，目录沿用它的。
    #[serde(rename_all = "camelCase")]
    Workspace {
        /// 目标工作区。
        workspace_id: String,
    },
    /// 新建一个工作区。
    NewWorkspace {
        /// 工作区所在的目录：Mac 上的绝对路径，或以 `~` 开头表示主目录下。
        directory: String,
        /// 工作区的名称，空表示不起名。
        title: String,
    },
}

/// 新终端里先启动什么。具体的命令由 Mac 端决定，手机不能指定。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Launch {
    /// 只开终端。
    Terminal,
    /// Claude Code。
    ClaudeCode,
    /// Codex。
    Codex,
}

/// 可以发送的按键。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Key {
    /// 回车。
    Enter,
    /// 换行(Shift+回车)：在输入区里另起一行，不提交。
    ShiftEnter,
    /// Esc。
    Escape,
    /// 数字键 1。终端里的提问和权限对话框用数字选择选项。
    Digit1,
    /// 数字键 2。
    Digit2,
    /// 数字键 3。
    Digit3,
    /// 方向键上。终端里的对话框用上下键移动选项。
    Up,
    /// 方向键下。
    Down,
    /// 方向键左。
    Left,
    /// 方向键右。
    Right,
    /// 往上翻页。Claude Code、Codex 这类占满整屏的界面自己保管历史，只能请它们翻给我们看。
    PageUp,
    /// 往下翻页。
    PageDown,
    /// 退格。旧版的 Mac 端不认识，会当作没收到，请求等到超时。
    Backspace,
}

/// Mac 对请求的应答。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Response {
    /// 完整快照。
    Snapshot(Snapshot),
    /// 终端文字。
    #[serde(rename_all = "camelCase")]
    Terminal {
        /// 会话。
        surface_id: String,
        /// 屏幕文字。
        text: String,
        /// 上面可能还有更早的行：这只是最近的一段，会随新的输出往下挪。
        /// 要的行数还没到 [`MAX_TERMINAL_LINES`] 时，多要一些就能读到。
        #[serde(default)]
        more: bool,
    },
    /// 对话记录的一页。
    #[serde(rename_all = "camelCase")]
    Conversation {
        /// 会话。
        surface_id: String,
        /// 这个会话有没有可以显示的对话记录。没有时其余内容为空。
        available: bool,
        /// 这一页的内容，按时间先后。
        items: Vec<ConversationItem>,
        /// 再往前读时传回的位置；没有更早的内容时为空。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next_before: Option<u64>,
    },
    /// 一张图片。
    Image {
        /// 图片的类型，如 `image/png`。
        mime: String,
        /// Base64 编码的内容。
        data: String,
    },
    /// 新建好的会话。
    #[serde(rename_all = "camelCase")]
    Created {
        /// 会话所在的工作区。
        workspace_id: String,
        /// 新会话。
        surface_id: String,
    },
    /// 一个文件夹里的文件夹。
    Folders {
        /// 列的是哪一个，绝对路径。
        path: String,
        /// 里面的文件夹的名称，按名称排序。隐藏的不在内。
        names: Vec<String>,
        /// 太多了，没有列全。
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        more: bool,
        /// 主目录，显示时缩写成 `~`。
        home: String,
        /// 之前新建工作区时用过的目录，最近的在前。请求里没有给路径时才有。
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        recent: Vec<String>,
    },
    /// 网页版登记锁屏提醒要用的公钥。
    WebPushKey {
        /// 未压缩的 P-256 公钥，base64url，不带填充。
        key: String,
    },
    /// 操作已完成，没有其他内容。
    Done,
    /// 文字已经输入到会话里，但没能替用户提交。不能重发，否则会输入两遍。
    Typed,
    /// 对 `Ping` 的应答。
    Pong,
    /// 请求失败。
    Error {
        /// 失败原因的分类。
        code: ErrorCode,
        /// 给人看的说明。
        message: String,
    },
    /// 本版本不认识的应答类型。
    #[serde(other)]
    Unknown,
}

/// 对话里的一条内容。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationItem {
    /// 在这份对话记录里不变的标识，界面靠它避免重复。
    pub id: String,
    /// 谁说的。
    pub speaker: Speaker,
    /// 文字。agent 的回复是 Markdown，工具调用是一行摘要。
    pub text: String,
    /// 随这一条显示的图片，用 [`Request::ReadImage`] 读取内容。旧版的 Mac 端不给。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<String>,
}

/// 一条对话内容是谁说的。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Speaker {
    /// 用户。
    User,
    /// agent 的回复。
    Assistant,
    /// 一次工具调用的摘要。
    Tool,
    /// 本版本不认识的来源。
    #[serde(other)]
    Unknown,
}

/// 请求失败的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ErrorCode {
    /// cmux 没有运行或接口不可用。
    CmuxUnavailable,
    /// 会话不存在，或不属于手机看到的那个工作区。
    SessionNotFound,
    /// Mac 关闭了“允许手机输入和答复”。
    InputDisabled,
    /// 目标会话有草稿或对话框，输入文字会打扰正在操作的人。
    BlockedByDialog,
    /// 内容超过上限。
    TooLarge,
    /// 请求不合约定。
    BadRequest,
    /// Mac 上没有虚拟麦克风驱动，或输出打不开。
    MicUnavailable,
    /// 这条连接不持有麦克风。
    MicNotHeld,
    /// Mac 端没有辅助功能权限，发不了按键。
    NeedsAccessibility,
    /// Mac 锁着屏，不接受来自手机的按键。
    MacLocked,
    /// Mac 端内部错误。
    Internal,
    /// 本版本不认识的原因。
    #[serde(other)]
    Unknown,
}

/// Mac 主动推送的事件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Event {
    /// 快照有变化。
    Snapshot(Snapshot),
    /// Mac 主动结束这条连接(例如配对被撤销)。手机应立即当作已断开，不必等探测超时。
    Closing,
    /// Mac 此刻在局域网里的地址，形如 `192.168.1.20:51234`。手机记下来，下次先试这里。
    Endpoints {
        /// 可以直连的地址，没有时为空。
        lan: Vec<String>,
    },
    /// 持续收音时 Mac 一侧的情况，进入时发一次，之后有变化就发。
    ///
    /// 发的是状态而不是“刚按了一次键”：是否在说话只由 Mac 端判断，手机照着显示和采集，两边不会对不上。
    MicState {
        /// 是否正在说话：手机上点了开始，或在 Mac 键盘上按了说话快捷键。
        talking: bool,
        /// Mac 上是否有应用正在读取“轻码”。
        demand: bool,
    },
    /// 这条连接失去了麦克风。
    MicEnded {
        /// 原因。
        reason: MicEndReason,
    },
    /// 本版本不认识的事件类型，直接忽略。
    #[serde(other)]
    Unknown,
}

/// 一条连接失去麦克风的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MicEndReason {
    /// 被另一条连接接管。
    TakenOver,
    /// 输出设备出错。
    OutputFailed,
    /// 一轮说话开着，却收不到音频帧。
    Stalled,
    /// 本版本不认识的原因。
    #[serde(other)]
    Unknown,
}

/// 某一时刻的全部会话。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    /// 内容每变化一次加一。
    pub revision: u64,
    /// cmux 是否可用。
    pub cmux_available: bool,
    /// cmux 不可用是因为它没有允许轻码连接，不是没有运行。旧版本的 Mac 端不带这个字段。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cmux_refused: bool,
    /// Mac 是否允许手机输入和答复。
    pub input_allowed: bool,
    /// Mac 端是否有麦克风功能。旧版本的 Mac 端不带这个字段，按没有处理。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mic_supported: bool,
    /// Mac 端能不能列出文件夹([`Request::ListFolders`])。旧版本的 Mac 端不带这个字段，按不能处理。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub folders_supported: bool,
    /// Mac 端能不能关闭会话和改名([`Request::CloseSession`] 等)。旧版本的 Mac 端不带这个字段，按不能处理。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub manage_supported: bool,
    /// 全部工作区，按显示顺序。
    pub workspaces: Vec<Workspace>,
}

impl Snapshot {
    /// 正在等用户输入或确认的会话，带它所在的工作区，按显示顺序。
    pub fn waiting(&self) -> impl Iterator<Item = (&Workspace, &Session)> {
        self.workspaces.iter().flat_map(|workspace| {
            workspace
                .sessions
                .iter()
                .filter(|session| session.state == SessionState::WaitingForUser)
                .map(move |session| (workspace, session))
        })
    }
}

/// 一个工作区。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    /// 工作区标识。
    pub id: String,
    /// 显示标题。
    pub title: String,
    /// 工作区所在的目录。旧版本的 Mac 不带这一项。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub directory: String,
    /// 工作区里的终端会话。
    pub sessions: Vec<Session>,
}

/// 一个终端会话。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    /// surface 标识。
    pub surface_id: String,
    /// 所属工作区。
    pub workspace_id: String,
    /// 显示标题。
    pub title: String,
    /// 是否为 agent 会话。
    pub is_agent: bool,
    /// 跑的是哪种 agent。普通终端没有；还没认出来，或 Mac 端是旧版时也没有。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentKind>,
    /// 会话状态。
    pub state: SessionState,
    /// 等的是 agent 的提问：直接发一句话就是回答。为假而又在等用户时，要用按键答复屏幕上的确认框。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub question: bool,
}

/// 会话里跑的是哪种 agent。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentKind {
    /// Claude Code。
    ClaudeCode,
    /// Codex。
    Codex,
    /// 其他 agent，或本版本不认识的。
    #[serde(other)]
    Other,
}

/// 会话状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionState {
    /// 运行中。
    Running,
    /// 空闲。
    Idle,
    /// 等待用户输入或确认。
    WaitingForUser,
    /// 普通终端、状态未知，或本版本不认识的状态。
    #[serde(other)]
    Unknown,
}

/// 手机发出的一帧。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ClientFrame {
    /// 一次请求。`id` 由手机分配，应答里原样带回。
    Request {
        /// 请求编号。
        id: u64,
        /// 请求内容。
        request: Request,
    },
}

/// Mac 发出的一帧。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ServerFrame {
    /// 对某次请求的应答。
    Response {
        /// 对应请求的编号。
        id: u64,
        /// 应答内容。
        response: Response,
    },
    /// 主动推送的事件。
    Event {
        /// 事件内容。
        event: Event,
    },
}

/// 音频帧的首字节。JSON 信息以花括号开头，两者不会混。
const AUDIO_FRAME_TAG: u8 = 0x01;
/// 一帧音频的样本数：48 kHz 单声道的 10 毫秒。
pub const AUDIO_FRAME_SAMPLES: usize = 480;
/// 一帧音频编码后的字节数：类型 1 字节、序号 4 字节、样本 960 字节。
pub const AUDIO_FRAME_BYTES: usize = 5 + AUDIO_FRAME_SAMPLES * 2;

/// 把一帧音频编码成二进制信息：类型 `0x01`、大端的序号、小端的 16 位样本。
///
/// 序号在每一轮说话开始时从 0 计数；同一轮里采集是连续的，帧的采集时刻就是序号乘 10 毫秒。
pub fn encode_audio(sequence: u32, samples: &[i16; AUDIO_FRAME_SAMPLES]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(AUDIO_FRAME_BYTES);
    bytes.push(AUDIO_FRAME_TAG);
    bytes.extend_from_slice(&sequence.to_be_bytes());
    for sample in samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    bytes
}

/// 把二进制信息解成一帧音频：序号和样本。长度或类型不符时返回空，调用方再按 JSON 信息去解。
pub fn decode_audio(bytes: &[u8]) -> Option<(u32, [i16; AUDIO_FRAME_SAMPLES])> {
    if bytes.len() != AUDIO_FRAME_BYTES || bytes[0] != AUDIO_FRAME_TAG {
        return None;
    }
    let sequence = u32::from_be_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
    let mut samples = [0i16; AUDIO_FRAME_SAMPLES];
    for (sample, pair) in samples.iter_mut().zip(bytes[5..].as_chunks::<2>().0) {
        *sample = i16::from_le_bytes(*pair);
    }
    Some((sequence, samples))
}

/// 把一帧编码成字节。
pub fn encode<T: Serialize>(value: &T) -> Vec<u8> {
    // 这些类型的序列化不会失败：没有非字符串键的映射，也没有自定义的序列化实现。
    serde_json::to_vec(value).unwrap_or_default()
}

/// 把字节解码成一帧。
///
/// # 错误
/// 不是合法的 JSON，或缺少必需字段、类型不认识时返回 [`ProtoError`]。
pub fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, ProtoError> {
    serde_json::from_slice(bytes).map_err(|error| ProtoError(error.to_string()))
}
