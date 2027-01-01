//! 手机新建会话时，在新终端里输入哪条命令。

use ch_proto::Launch;
use serde::{Deserialize, Serialize};

/// 各种 agent 用什么命令启动，由这台 Mac 的用户设置。手机只能选启动哪一种，不能指定命令。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LaunchCommands {
    /// Claude Code 的命令，空表示用 [`Self::CLAUDE_CODE`]。
    pub claude_code: String,
    /// Codex 的命令，空表示用 [`Self::CODEX`]。
    pub codex: String,
}

impl LaunchCommands {
    /// 没有设置时，启动 Claude Code 的命令。
    pub const CLAUDE_CODE: &str = "claude";
    /// 没有设置时，启动 Codex 的命令。
    pub const CODEX: &str = "codex";

    /// 用用户填写的文字创建，写法和在终端里输入时一样，可以带参数。
    ///
    /// 命令只有一行：换行在终端里等于回车，后半句会被当成另一条命令执行，所以换成空格。
    pub fn new(claude_code: &str, codex: &str) -> Self {
        let one_line = |text: &str| {
            text.split(char::is_control)
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        };
        Self {
            claude_code: one_line(claude_code),
            codex: one_line(codex),
        }
    }

    /// 新终端打开后替用户输入什么，末尾带回车。只开终端时为空。
    pub(crate) fn input(&self, launch: Launch) -> String {
        let (set, usual) = match launch {
            Launch::Terminal => return String::new(),
            Launch::ClaudeCode => (&self.claude_code, Self::CLAUDE_CODE),
            Launch::Codex => (&self.codex, Self::CODEX),
        };
        format!("{}\r", if set.is_empty() { usual } else { set })
    }
}
