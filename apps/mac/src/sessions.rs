//! “会话”这一页：cmux 连上没有，以及新建会话时运行什么命令。

use ch_cmux::CmuxLink;
use ch_host::LaunchCommands;
use nsh_base::theme;
use nsh_core::{element::ClipboardWrite, prelude::*};

use crate::{
    state,
    ui::{
        Icon, body, card, column, divider, failure_line, hint, quiet_button, row, section, setting,
        status, todo,
    },
};

/// 让 cmux 接受别的应用连接的命令，改完马上生效。
const ALLOW_COMMAND: &str = "cmux config set automation.socketControlMode automation";

/// cmux 连上了没有。没连上时手机看不到会话。
pub(crate) fn cmux_ready() -> bool {
    state::host().is_some_and(|host| host.cmux == CmuxLink::Connected)
}

/// cmux 开着，但没有允许轻码连接。
fn cmux_refused() -> bool {
    state::host().is_some_and(|host| host.cmux == CmuxLink::Refused)
}

/// cmux 没有允许轻码连接：说明怎么放开、放开意味着什么，命令可以直接复制。
fn refused() -> impl IntoElement {
    let copied = signal(false);
    let copy = move || {
        spawn(async move {
            if set_clipboard_text(ALLOW_COMMAND.to_owned()).await != ClipboardWrite::Failed {
                copied.set(true);
            }
        });
    };
    view()
        .gap(px(8.0))
        .child(todo(
            "cmux-refused",
            "cmux 没有允许轻码连接",
            "在 cmux 的终端里运行下面这条命令，不用重启 cmux。",
            Some(quiet_button(
                "copy-command",
                Some(Icon::Copy),
                move || {
                    if copied.get() {
                        "已复制"
                    } else {
                        "复制命令"
                    }
                    .to_owned()
                },
                copy,
            )),
        ))
        .child(
            card().child(
                text(ALLOW_COMMAND)
                    .test_id("cmux-command")
                    .selectable(true)
                    .px(px(14.0))
                    .py(px(12.0))
                    .text_size(px(12.0))
                    .line_height(px(17.0))
                    .font_family("monospace")
                    .text_color(move || theme().foreground),
            ),
        )
        .child(view().px(px(4.0)).child(hint(
            "放开以后，这台 Mac 上用你的账号运行的其他程序也能控制 cmux。",
        )))
}

/// 整页内容。
pub(crate) fn page() -> impl IntoElement {
    let failure = signal(None::<String>);
    let commands = state::host_untracked()
        .map(|host| host.settings.commands)
        .unwrap_or_default();
    column()
        .child(
            when(cmux_ready, || {
                card().child(row(
                    view().flex_1().child(body("cmux")),
                    status("cmux-state", || true, || "已连接".to_owned()),
                ))
            })
            .otherwise(|| {
                when(cmux_refused, refused).otherwise(|| {
                    todo(
                        "cmux-missing",
                        "cmux 没有运行",
                        "打开 cmux 后会自动连上，手机才看得到会话。",
                        None,
                    )
                })
            }),
        )
        .child(section("新建会话时运行的命令"))
        .child(
            card()
                .child(setting(
                    "Claude Code",
                    LaunchCommands::CLAUDE_CODE,
                    "command-claude",
                    commands.claude_code,
                    failure,
                    |typed| state::save_launch_command(typed, |commands| &mut commands.claude_code),
                ))
                .child(divider())
                .child(setting(
                    "Codex",
                    LaunchCommands::CODEX,
                    "command-codex",
                    commands.codex,
                    failure,
                    |typed| state::save_launch_command(typed, |commands| &mut commands.codex),
                )),
        )
        .child(failure_line(failure))
        .child(view().px(px(4.0)).child(hint(
            "写法和在终端里一样，可以写完整路径、带参数；不填就用默认的。",
        )))
}
