//! 左边一栏：待确认的会话置顶，全部会话按工作区分组，最下面是连接状态。

use ch_client::Link;
use ch_proto::{Session, SessionState};
use nsh_base::{button, theme, title_bar};
use nsh_core::{
    element::{
        AdaptiveColor,
        desktop::{MenuItem, popup_menu},
    },
    prelude::*,
};

use crate::{
    Shell, manage, state,
    ui::{self, Icon},
};

/// 列表里的一块。内容变化时整块重建，所以块内除了选没选中都不需要绑定信号。
#[derive(Clone, PartialEq)]
enum Row {
    Section(String),
    Session {
        session: Session,
        /// 第二行开头写的工作区名。放在自己工作区下面的不用写。
        workspace: Option<String>,
        /// 是置顶的那一份。
        pinned: bool,
    },
}

impl Row {
    /// 键相同的行不会重画，所以行里显示的内容都要写进键。
    fn key(&self) -> String {
        match self {
            Self::Section(title) => format!("section:{title}"),
            Self::Session {
                session,
                workspace,
                pinned,
            } => format!(
                "session:{pinned}:{}:{}:{}:{}:{}",
                session.surface_id,
                session.title,
                workspace.as_deref().unwrap_or_default(),
                ui::kind_text(session),
                ui::state_text(session)
            ),
        }
    }
}

fn rows() -> Vec<Row> {
    let Some(snapshot) = state::snapshot() else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    let pinned: Vec<Row> = snapshot
        .waiting()
        .map(|(workspace, session)| Row::Session {
            workspace: ui::workspace_line(&workspace.title, &session.title).map(str::to_owned),
            session: session.clone(),
            pinned: true,
        })
        .collect();
    if !pinned.is_empty() {
        rows.push(Row::Section(format!("待你确认 {}", pinned.len())));
        rows.extend(pinned);
    }
    for workspace in &snapshot.workspaces {
        if workspace.sessions.is_empty() {
            continue;
        }
        rows.push(Row::Section(workspace.title.clone()));
        rows.extend(workspace.sessions.iter().map(|session| Row::Session {
            session: session.clone(),
            workspace: None,
            pinned: false,
        }));
    }
    rows
}

/// 列表是空的时候写的原因。
fn empty() -> Option<&'static str> {
    match state::snapshot() {
        None => Some("正在读取会话…"),
        Some(snapshot) if snapshot.cmux_refused => {
            Some("那台 Mac 上的 cmux 没有允许轻码连接，请在那边打开轻码处理")
        }
        Some(snapshot) if !snapshot.cmux_available => Some("那台 Mac 上的 cmux 没有运行"),
        Some(snapshot) => snapshot
            .workspaces
            .iter()
            .all(|workspace| workspace.sessions.is_empty())
            .then_some("还没有会话"),
    }
}

/// 列表里写的会话状态。普通终端和刚恢复、还没上报的 agent 没有状态可说。
fn status(session: &Session) -> Option<&'static str> {
    (session.state != SessionState::Unknown).then(|| ui::state_text(session))
}

/// 会话标题下面的一行：工作区、类型、状态。
fn detail(session: &Session, workspace: Option<&str>) -> String {
    [workspace, Some(ui::kind_text(session)), status(session)]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
}

fn session_row(
    shell: Shell,
    session: Session,
    workspace: Option<String>,
    pinned: bool,
) -> impl IntoElement {
    let selected = {
        let id = session.surface_id.clone();
        computed(move || state::is_selected(&id))
    };
    let waiting = session.state == SessionState::WaitingForUser;
    let surface = move || match (selected.get(), pinned) {
        (true, _) => ui::mint().opacity(0.14),
        (false, true) => ui::waiting_surface(),
        (false, false) => AdaptiveColor::TRANSPARENT,
    };
    let detail = detail(&session, workspace.as_deref());
    let prefix = if pinned { "pending" } else { "session" };
    let (target, pointed) = (session.clone(), session.clone());
    button()
        .test_id(&format!("{prefix}-{}", session.surface_id))
        .accessibility_label(format!("{}，{detail}", session.title))
        .selected(move || selected.get())
        .on_press(move || state::select((&target).into()))
        .on_context_menu(move |_: &ContextMenuEvent| manage::menu(shell, (&pointed).into()))
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .mx(px(8.0))
        .px(px(8.0))
        .py(px(6.0))
        .rounded(px(ui::RADIUS_ROW))
        .bg(surface)
        .hover(move |style| {
            style.bg(move || {
                if selected.get() || pinned {
                    surface()
                } else {
                    theme().secondary
                }
            })
        })
        .active(|style| style.opacity(0.7))
        .child(ui::kind_badge(
            &session,
            status(&session).is_some(),
            move || {
                if selected.get() || pinned {
                    surface()
                } else {
                    theme().muted
                }
            },
        ))
        .child(
            view()
                .flex_1()
                .child(
                    ui::body(session.title)
                        .number_of_lines(1)
                        .font_weight(FontWeight::MEDIUM),
                )
                .child(ui::hint(detail).number_of_lines(1).text_color(move || {
                    // 琥珀色在选中的底色上不够清楚，这时靠左边的圆点和“等待确认”几个字。
                    if waiting && !selected.get() {
                        ui::waiting()
                    } else {
                        theme().muted_foreground
                    }
                })),
        )
}

fn row(shell: Shell, row: Row) -> AnyElement {
    match row {
        Row::Section(title) => view()
            .px(px(16.0))
            .pt(px(14.0))
            .pb(px(4.0))
            .child(
                ui::hint(title)
                    .number_of_lines(1)
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .into_element(),
        Row::Session {
            session,
            workspace,
            pinned,
        } => session_row(shell, session, workspace, pinned).into_element(),
    }
}

/// 最下面的连接状态，点了可以重连或更换 Mac。
fn connection(shell: Shell) -> impl IntoElement {
    let menu = move || {
        let items = vec![
            MenuItem::new("立即重新连接").on_select(state::refresh),
            MenuItem::separator(),
            MenuItem::new("更换 Mac…").on_select(move || shell.changing_mac.set(true)),
        ];
        drop(popup_menu(items));
    };
    let offline = || matches!(state::link(), Link::MacOffline | Link::RelayUnreachable);
    view()
        .border_t_1()
        .border_color(move || theme().border)
        .p(px(8.0))
        .child(when(offline, || {
            view()
                .test_id("offline")
                .px(px(8.0))
                .pt(px(4.0))
                .gap(px(4.0))
                .child(ui::hint(
                    "请确认那台 Mac 开着并运行轻码。不在同一个 Wi-Fi 时，两台 Mac 都要连上 Tailscale。",
                ))
                .child(
                    ui::text_button(|| "重试".to_owned(), ui::mint, state::refresh)
                        .test_id("retry")
                        .self_start()
                        .ml(px(-8.0)),
                )
        }))
        .child(
            button()
                .test_id("connection")
                .on_press(menu)
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .px(px(8.0))
                .h(px(32.0))
                .rounded(px(ui::RADIUS_ROW))
                .hover(|style| style.bg(move || theme().secondary))
                .active(|style| style.opacity(0.7))
                .child(ui::live_glyph(
                    || ui::link_icon(state::link(), state::via()),
                    15.0,
                    || ui::link_color(state::link()),
                ))
                .child(
                    view().flex_1().child(
                        ui::hint(|| {
                            format!(
                                "{} · {}",
                                state::mac_name(),
                                ui::link_text(state::link(), state::via())
                            )
                        })
                        .number_of_lines(1),
                    ),
                ),
        )
}

/// 整个侧栏。
pub(crate) fn sidebar(shell: Shell) -> impl IntoElement {
    view()
        .test_id("sidebar")
        .flex_1()
        .bg(move || theme().muted)
        .child(
            // 左上角是系统的窗口按钮，按住这一条可以拖动窗口。
            title_bar()
                .h(px(ui::HEADER))
                .flex_row()
                .items_center()
                .justify_end()
                .pr(px(10.0))
                .child(
                    ui::icon_button(Icon::Plus, 16.0, "新建会话", move || {
                        shell.creating.set(true);
                    })
                    .disabled(|| !state::input_allowed())
                    .disabled_style(|style| style.opacity(0.4))
                    .test_id("new-session"),
                ),
        )
        .child(
            when(
                || empty().is_some(),
                || ui::notice(|| empty().unwrap_or_default().to_owned()),
            )
            .otherwise(move || {
                scroll()
                    .test_id("sessions")
                    .flex_1()
                    .child(
                        view()
                            .pb(px(8.0))
                            .child(each(rows, Row::key, move |item, _| {
                                row(shell, item.get_untracked())
                            })),
                    )
            }),
        )
        .child(connection(shell))
}
