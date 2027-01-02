//! 会话列表：连接状态、待确认的会话置顶、全部会话按工作区分组。

use std::time::Duration;

use ch_client::Link;
use ch_proto::{Session, SessionState};
use nsh_base::{nav_page, theme};
use nsh_core::{
    element::{AdaptiveColor, NavPage},
    prelude::*,
};

use crate::{
    nav, platform, state,
    ui::{self, Icon},
};

/// 下拉刷新最多转多久。没连上时这段时间用来重连，到点收起，顶部的连接状态会说明情况。
const REFRESH_LIMIT: Duration = Duration::from_secs(10);

/// 列表里的一块。内容变化时整块重建，所以块内不需要再绑定信号。
#[derive(Clone, PartialEq)]
enum Row {
    Section(String),
    Notice(&'static str),
    Pending {
        workspace: String,
        session: Session,
    },
    Workspace {
        title: String,
        sessions: Vec<Session>,
    },
}

/// 一个会话在列表里显示的全部内容。
fn shown(session: &Session) -> String {
    format!(
        "{}:{}:{}:{}",
        session.surface_id,
        session.title,
        ui::kind_text(session),
        ui::state_text(session)
    )
}

impl Row {
    /// 键相同的行不会重画，所以行里显示的内容都要写进键。
    fn key(&self) -> String {
        match self {
            Self::Section(title) => format!("section:{title}"),
            Self::Notice(message) => format!("notice:{message}"),
            Self::Pending { workspace, session } => {
                format!("pending:{workspace}:{}", shown(session))
            }
            Self::Workspace { title, sessions } => {
                let items = sessions.iter().map(shown).collect::<Vec<_>>().join("|");
                format!("workspace:{title}:{items}")
            }
        }
    }
}

fn rows() -> Vec<Row> {
    let Some(snapshot) = state::snapshot() else {
        return vec![Row::Notice("正在读取会话…")];
    };
    if snapshot.cmux_refused {
        return vec![Row::Notice(
            "cmux 没有允许轻码连接，请在 Mac 上打开轻码处理",
        )];
    }
    if !snapshot.cmux_available {
        return vec![Row::Notice("cmux 未运行")];
    }
    let mut rows = Vec::new();
    let pending = state::pending();
    if !pending.is_empty() {
        rows.push(Row::Section(format!("待你确认 {}", pending.len())));
        rows.extend(
            pending
                .into_iter()
                .map(|(workspace, session)| Row::Pending { workspace, session }),
        );
    }
    rows.push(Row::Section("全部会话".to_owned()));
    for workspace in &snapshot.workspaces {
        if workspace.sessions.is_empty() {
            continue;
        }
        rows.push(Row::Workspace {
            title: workspace.title.clone(),
            sessions: workspace.sessions.clone(),
        });
    }
    rows
}

/// 长按一个会话：给它改名或关闭它。
fn manage(session: &Session) {
    if state::can_manage() {
        nav::push(nav::Route::Manage {
            surface_id: session.surface_id.clone(),
        });
    }
}

fn open(session: &Session) {
    nav::push(nav::Route::Session {
        surface_id: session.surface_id.clone(),
        workspace_id: session.workspace_id.clone(),
        title: session.title.clone(),
    });
}

/// 待确认的会话单独一张卡片，上面写的名称：工作区名，会话标题和它不同时放在第二行。
fn pending_names(workspace: &str, session: &Session) -> (String, Option<String>) {
    match ui::workspace_line(workspace, &session.title) {
        Some(workspace) => (workspace.to_owned(), Some(session.title.clone())),
        None => (session.title.clone(), None),
    }
}

/// 列表里写的会话状态。普通终端和刚恢复、还没上报的 agent 没有状态可说。
fn status(session: &Session) -> Option<&'static str> {
    (session.state != SessionState::Unknown).then(|| ui::state_text(session))
}

/// 会话类型的图标带上状态圆点。
fn badge(session: &Session, surface: fn() -> AdaptiveColor) -> impl IntoElement {
    ui::kind_badge(session, status(session).is_some(), surface)
}

/// 读屏念的一行：工作区名(和会话标题不同时)、会话标题、跑的是什么、状态。
fn spoken(workspace: Option<&str>, session: &Session) -> String {
    [
        workspace,
        Some(session.title.as_str()),
        Some(ui::kind_text(session)),
        status(session),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join("，")
}

/// 名称下面的一行：跑的是什么，后面是状态。
fn detail(session: &Session) -> impl IntoElement {
    let state = session.state;
    view()
        .flex_row()
        .gap(px(4.0))
        .child(
            text(ui::kind_text(session))
                .text_size(px(13.0))
                .text_color(move || theme().muted_foreground),
        )
        .child(status(session).map(|_| {
            text("·")
                .text_size(px(13.0))
                .text_color(move || theme().muted_foreground)
        }))
        .child(status(session).map(|status| {
            text(status).text_size(px(13.0)).text_color(move || {
                if state == SessionState::Idle {
                    theme().muted_foreground
                } else {
                    ui::state_color(state)
                }
            })
        }))
}

/// 工作区卡片里的一个会话：图标、标题，下面是类型和状态。
fn item(session: Session) -> impl IntoElement {
    let (target, held) = (session.clone(), session.clone());
    // 按钮控件不收长按，所以用视图加上按钮的角色。
    view()
        .role(AccessibilityRole::Button)
        .test_id(&format!("session-{}", session.surface_id))
        .label(spoken(None, &session))
        .on_press(move || open(&target))
        .on_long_press(move || manage(&held))
        .flex_row()
        .items_center()
        .gap(px(14.0))
        .px(px(14.0))
        .py(px(10.0))
        .active(|style| style.bg(move || theme().accent))
        .child(badge(&session, || theme().card))
        .child(
            view()
                .flex_1()
                .gap(px(2.0))
                .child(
                    text(session.title.clone())
                        .number_of_lines(1)
                        .text_size(px(16.0))
                        .line_height(px(21.0))
                        .text_color(move || theme().foreground),
                )
                .child(detail(&session)),
        )
        .child(ui::glyph(Icon::Right, 16.0, || {
            theme().muted_foreground.opacity(0.6)
        }))
}

/// 一个工作区的卡片：上面是工作区名和会话数，下面每个会话一行。只有一个会话时也这样写，免得分不清哪个是工作区。
fn workspace_card(name: String, sessions: Vec<Session>) -> impl IntoElement {
    let count = format!("{} 个会话", sessions.len());
    ui::card()
        .mt(px(12.0))
        .pb(px(4.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .px(px(14.0))
                .pt(px(14.0))
                .pb(px(4.0))
                .child(
                    text(name)
                        .flex_1()
                        .number_of_lines(2)
                        .text_size(px(17.0))
                        .line_height(px(23.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().foreground),
                )
                .child(
                    text(count)
                        .text_size(px(13.0))
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(sessions.into_iter().map(item).collect::<Vec<_>>())
}

fn row(row: Row) -> AnyElement {
    match row {
        Row::Section(title) => view()
            .px_1()
            .pt(px(20.0))
            .pb(px(2.0))
            .child(
                text(title)
                    .text_size(px(20.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(move || theme().foreground),
            )
            .into_element(),
        Row::Notice(message) => view()
            .py(px(32.0))
            .items_center()
            .child(ui::hint(message))
            .into_element(),
        Row::Workspace { title, sessions } => workspace_card(title, sessions).into_element(),
        Row::Pending { workspace, session } => {
            let (target, held) = (session.clone(), session.clone());
            let (name, title) = pending_names(&workspace, &session);
            view()
                .role(AccessibilityRole::Button)
                .test_id(&format!("pending-{}", session.surface_id))
                .label(spoken(
                    ui::workspace_line(&workspace, &session.title),
                    &session,
                ))
                .on_press(move || open(&target))
                .on_long_press(move || manage(&held))
                .flex_row()
                .items_center()
                .gap(px(14.0))
                .px(px(14.0))
                .py_3()
                .mt_2()
                .rounded(px(ui::RADIUS_LARGE))
                .bg(ui::waiting_surface)
                .border_1()
                .border_color(move || ui::waiting().opacity(0.35))
                .active(|style| style.opacity(0.6))
                .child(badge(&session, ui::waiting_surface))
                .child(
                    view()
                        .flex_1()
                        .gap(px(2.0))
                        .child(
                            text(name)
                                .number_of_lines(1)
                                .text_size(px(16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().foreground),
                        )
                        .child(title.map(|title| {
                            text(title)
                                .number_of_lines(1)
                                .text_size(px(15.0))
                                .text_color(move || theme().foreground)
                        }))
                        .child(detail(&session)),
                )
                .child(ui::glyph(Icon::Right, 16.0, ui::waiting))
                .into_element()
        }
    }
}

/// 页面顶部：应用名、两个入口、连接状态和模式切换。
fn top() -> impl IntoElement {
    view().child(when(ui::landscape, top_in_a_row).otherwise(top_stacked))
}

/// 连不上 Mac 时说明要检查什么。
fn offline_hint() -> impl IntoElement {
    when(
        || matches!(state::link(), Link::MacOffline | Link::RelayUnreachable),
        || {
            view().px(px(20.0)).pb_2().child(ui::hint(if platform::WEB {
                "请确认 Mac 开着、轻码里的网页版没有关掉，并且手机和 Mac 都连上了 Tailscale。"
            } else {
                "请确认 Mac 开着并运行轻码。不在同一个 Wi-Fi 时，手机和 Mac 都要连上 Tailscale。"
            }))
        },
    )
}

/// 竖屏的顶部，从上往下三行：应用名和入口、连接状态、模式切换。
fn top_stacked() -> impl IntoElement {
    view()
        .child(
            view()
                .flex_row()
                .items_center()
                .pl(px(20.0))
                .pr(px(10.0))
                .pt(px(4.0))
                .child(view().flex_1().child(app_name(34.0)))
                .child(entries()),
        )
        .child(link_status().px(px(20.0)))
        .child(offline_hint())
        // 网页版只有会话。
        .child(when(
            || !platform::WEB,
            || {
                view().px_4().pb_2().child(
                    ui::segments()
                        .child(ui::segment("麦克风", MODE_MIC, state::mic_mode, to_mic))
                        .child(ui::segment(
                            sessions_label,
                            MODE_SESSIONS,
                            in_sessions,
                            to_sessions,
                        )),
                )
            },
        ))
}

/// 横屏的顶部：同样的内容并成一行。
fn top_in_a_row() -> impl IntoElement {
    let row = view()
        .flex_row()
        .items_center()
        .gap_3()
        .pl(px(20.0))
        .pr(px(10.0))
        .pb_1()
        .child(app_name(20.0))
        .child(link_status().flex_1())
        .child(when(
            || !platform::WEB,
            || {
                ui::segments()
                    .child(ui::small_segment(
                        "麦克风",
                        MODE_MIC,
                        state::mic_mode,
                        to_mic,
                    ))
                    .child(ui::small_segment(
                        sessions_label,
                        MODE_SESSIONS,
                        in_sessions,
                        to_sessions,
                    ))
            },
        ))
        .child(entries());
    view().child(row).child(offline_hint())
}

fn app_name(size: f32) -> impl IntoElement {
    text("轻码")
        .text_size(px(size))
        .font_weight(FontWeight::BOLD)
        .text_color(move || theme().foreground)
}

/// 新建会话和设置的入口。
fn entries() -> impl IntoElement {
    view()
        .flex_row()
        // 新建会话只属于会话模式。
        .child(when(in_sessions, || {
            ui::icon_button(Icon::Plus, "新建会话", || nav::push(nav::Route::Create))
                .test_id("new-session")
        }))
        .child(
            ui::icon_button(Icon::Gear, "设置", || nav::push(nav::Route::Settings))
                .test_id("open-settings"),
        )
}

/// Mac 的名称和连接方式，连不上时有“重试”。一行放不下时截短名称，连接方式总是看得全。
fn link_status() -> View {
    view()
        .flex_row()
        .items_center()
        .gap_2()
        .min_h(px(ui::TOUCH))
        .child(ui::live_glyph(
            || ui::link_icon(state::link(), state::via()),
            20.0,
            || ui::link_color(state::link()),
        ))
        .child(when(
            || state::mac_name().is_some(),
            || {
                text(|| state::mac_name().unwrap_or_default())
                    .number_of_lines(1)
                    .flex_shrink_1()
                    .text_size(px(15.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(move || theme().foreground)
            },
        ))
        .child(
            text(|| ui::link_text(state::link(), state::via()))
                .number_of_lines(1)
                .flex_none()
                .text_size(px(15.0))
                .text_color(|| {
                    if state::link() == Link::Online {
                        theme().muted_foreground
                    } else {
                        ui::link_color(state::link())
                    }
                }),
        )
        .child(view().flex_1())
        .child(when(
            || matches!(state::link(), Link::MacOffline | Link::RelayUnreachable),
            || ui::text_button("重试", ui::mint, state::retry_now),
        ))
}

/// 模式切换的两段：手机在电脑旁用“麦克风”，不在旁边用“会话”。横竖屏的样子不同，名称和去处一样。
const MODE_MIC: &str = "mode-mic";
const MODE_SESSIONS: &str = "mode-sessions";

fn in_sessions() -> bool {
    !state::mic_mode()
}

fn to_mic() {
    state::set_mic_mode(true);
}

fn to_sessions() {
    state::set_mic_mode(false);
}

/// 有会话等待确认时，“会话”带上数量。
fn sessions_label() -> String {
    match state::waiting_count() {
        Some(count) if count > 0 => format!("会话 · {count}"),
        _ => "会话".to_owned(),
    }
}

/// 首页：顶部是应用名和连接状态，下面按所选的模式显示麦克风或会话列表。
pub(crate) fn sessions() -> NavPage {
    nav_page().title("轻码").header_visible(false).child(
        view()
            .flex_1()
            .bg(move || theme().background)
            .pt_safe_area()
            .px_safe_area()
            .child(top())
            .child(when(state::mic_mode, super::mic::content).otherwise(list)),
    )
}

/// 会话列表，下拉时让 Mac 重新读一遍 cmux。
fn list() -> impl IntoElement {
    let refreshing = signal(false);
    scroll()
        .flex_1()
        .refreshing(move || refreshing.get())
        .on_refresh(move || {
            refreshing.set(true);
            spawn(async move {
                // 新的清单由 Mac 推送过来，这里只等它读完。
                let _ = state::fetch_sessions(REFRESH_LIMIT).await;
                refreshing.set(false);
            });
        })
        .child(
            view()
                .px_4()
                .pb_safe_area_plus(px(16.0))
                .child(platform::home_notices())
                .child(each(rows, Row::key, |item, _| row(item.get_untracked()))),
        )
}

#[cfg(test)]
mod tests {
    use ch_proto::{AgentKind, SessionState};

    use super::*;

    fn codex() -> Session {
        Session {
            surface_id: "S1".to_owned(),
            workspace_id: "W1".to_owned(),
            title: "改导出接口".to_owned(),
            is_agent: true,
            agent: Some(AgentKind::Codex),
            state: SessionState::WaitingForUser,
            question: true,
        }
    }

    fn rows_of(session: Session) -> [Row; 2] {
        [
            Row::Pending {
                workspace: "导出".to_owned(),
                session: session.clone(),
            },
            Row::Workspace {
                title: "导出".to_owned(),
                sessions: vec![session],
            },
        ]
    }

    /// 键不变的行不会重画。“等你回答”和“等待确认”互换时状态都是在等用户，会话类型也可能晚一点才认出来。
    #[test]
    fn a_change_in_what_a_row_shows_redraws_it() {
        let confirmation = Session {
            question: false,
            ..codex()
        };
        let not_recognised_yet = Session {
            agent: None,
            ..codex()
        };

        for changed in [confirmation, not_recognised_yet] {
            for (before, after) in rows_of(codex()).iter().zip(rows_of(changed)) {
                assert_ne!(before.key(), after.key());
            }
        }
    }

    /// cmux 常用会话的标题给工作区命名，这时只写一遍。工作区另起了名字时，两个都要看得到。
    #[test]
    fn a_pending_session_keeps_both_names_when_they_differ() {
        assert_eq!(
            pending_names("改导出接口", &codex()),
            ("改导出接口".to_owned(), None)
        );
        assert_eq!(
            pending_names("导出", &codex()),
            ("导出".to_owned(), Some("改导出接口".to_owned()))
        );
        assert_eq!(pending_names("", &codex()), ("改导出接口".to_owned(), None));
    }

    /// 不知道状态时只写类型，不写“未知”。
    #[test]
    fn an_unknown_state_is_left_out() {
        let resumed = Session {
            state: SessionState::Unknown,
            question: false,
            ..codex()
        };

        assert_eq!(status(&resumed), None);
        assert_eq!(spoken(None, &resumed), "改导出接口，Codex");
        assert_eq!(
            spoken(Some("导出"), &codex()),
            "导出，改导出接口，Codex，等你回答"
        );
        assert_eq!(status(&codex()), Some("等你回答"));
    }
}
