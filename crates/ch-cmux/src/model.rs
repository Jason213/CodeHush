//! 从 cmux 读到的数据，已经转换成本项目自己的类型。

use std::collections::HashMap;
use std::path::PathBuf;

/// cmux 的一个工作区。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceInfo {
    /// 工作区标识(UUID 文本)。
    pub id: String,
    /// 显示标题。
    pub title: String,
    /// 跨窗口的显示顺序，从 0 开始。
    pub index: u32,
    /// 工作区所在的目录，cmux 没有给时为空。
    pub directory: String,
}

/// 新建出来的一个终端。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedTerminal {
    /// 所在的工作区。
    pub workspace_id: String,
    /// 终端的 surface 标识。
    pub surface_id: String,
}

/// 工作区里的一个面板内容，终端或其他类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceInfo {
    /// surface 标识(UUID 文本)。
    pub id: String,
    /// 所属工作区。
    pub workspace_id: String,
    /// 显示标题。
    pub title: String,
    /// 是否为终端。浏览器等其他类型为假。
    pub is_terminal: bool,
}

/// 终端里跑的是哪种 agent。同时登记了几种时，排在前面的优先。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AgentKind {
    /// Claude Code。
    ClaudeCode,
    /// Codex。
    Codex,
    /// 其他 agent。
    Other,
}

/// 正在运行的 agent。都按会话标识。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Agents {
    /// 各个会话里跑的是哪种。查不出来时为空，和查出来没有是两回事。
    pub kinds: Option<HashMap<String, AgentKind>>,
    /// 各个 Codex 会话在写哪个记录文件。
    pub rollouts: HashMap<String, PathBuf>,
}

/// agent 上报的生命周期。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lifecycle {
    /// 正在运行。
    Running,
    /// 空闲。
    Idle,
    /// 等待人输入或确认。
    NeedsInput,
    /// 没有 agent，或状态未知。
    Unknown,
}

/// agent 输入区当前的样子。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptState {
    /// 输入区为空。
    Empty,
    /// 输入区里有人正在写的草稿。
    Draft,
    /// 有提问或权限对话框打开。
    Dialog,
    /// 屏幕上没有 agent 的输入区。
    Unknown,
}

/// 一个终端的输入状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputState {
    /// 该终端是否有 agent 在上报状态。
    pub agent: bool,
    /// agent 的生命周期。
    pub lifecycle: Lifecycle,
    /// 输入区状态。
    pub prompt: PromptState,
    /// 此时输入文字是否会打扰正在操作的人(有草稿或对话框)。
    pub blocks_typing: bool,
}

/// 可以发给终端的按键。数字键作为文字发送，不在这里。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalKey {
    /// 回车。
    Enter,
    /// Shift+回车：在 agent 的输入区里另起一行，不提交。
    ShiftEnter,
    /// Esc。
    Escape,
    /// 方向键上。
    Up,
    /// 方向键下。
    Down,
    /// 方向键左。
    Left,
    /// 方向键右。
    Right,
    /// 往上翻页。
    PageUp,
    /// 往下翻页。
    PageDown,
    /// 退格。
    Backspace,
}

impl TerminalKey {
    /// cmux 接口里这个按键的名称。
    pub fn cmux_name(self) -> &'static str {
        match self {
            Self::Enter => "enter",
            Self::ShiftEnter => "shift+enter",
            Self::Escape => "escape",
            Self::Up => "up",
            Self::Down => "down",
            Self::Left => "left",
            Self::Right => "right",
            Self::PageUp => "pageup",
            Self::PageDown => "pagedown",
            Self::Backspace => "backspace",
        }
    }
}
