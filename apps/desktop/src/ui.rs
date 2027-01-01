//! 各处共用的小部件和文案。配色与手机端一致，尺寸按桌面习惯收小，鼠标移上去有反应。

use ch_client::{Link, Via};
use ch_proto::{AgentKind, Session, SessionState};
use nsh_base::{ButtonElement, Input, button, input, theme, tooltip};
use nsh_core::{
    element::{AdaptiveColor, ImageAsset, ImageSrc, IntoTooltip},
    prelude::*,
};

/// 卡片和输入框的圆角。
pub(crate) const RADIUS_CARD: f32 = 12.0;
/// 列表里的一行、按钮的圆角。
pub(crate) const RADIUS_ROW: f32 = 8.0;
/// 窗口顶部一条的高度，左边和右边相同。窗口按钮在它的左上角。
pub(crate) const HEADER: f32 = 52.0;

/// 随应用打包的线条图标，与手机端是同一套。
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Icon {
    Agent,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    Check,
    Cloud,
    Expand,
    Folder,
    Laptop,
    More,
    Plus,
    Return,
    Right,
    Send,
    Terminal,
    Up,
    Wifi,
    WifiOff,
}

impl Icon {
    fn asset(self) -> ImageAsset {
        match self {
            Self::Agent => asset!("agent.svg"),
            Self::ArrowDown => asset!("arrow-down.svg"),
            Self::ArrowLeft => asset!("arrow-left.svg"),
            Self::ArrowRight => asset!("arrow-right.svg"),
            Self::ArrowUp => asset!("arrow-up.svg"),
            Self::Check => asset!("check.svg"),
            Self::Cloud => asset!("cloud.svg"),
            Self::Expand => asset!("expand.svg"),
            Self::Folder => asset!("folder.svg"),
            Self::Laptop => asset!("laptop.svg"),
            Self::More => asset!("more.svg"),
            Self::Plus => asset!("plus.svg"),
            Self::Return => asset!("return.svg"),
            Self::Right => asset!("right.svg"),
            Self::Send => asset!("send.svg"),
            Self::Terminal => asset!("terminal.svg"),
            Self::Up => asset!("up.svg"),
            Self::Wifi => asset!("wifi.svg"),
            Self::WifiOff => asset!("wifi-off.svg"),
        }
    }
}

/// 主题里应用自己加的颜色；主题文件缺这一项时退回正文色，不至于看不见。
fn token(name: &str) -> AdaptiveColor {
    let theme = theme();
    theme.color(name).unwrap_or(theme.foreground)
}

/// 输入框占位文字的颜色。这个属性只收当前外观下的颜色，所以按外观取一次。
pub(crate) fn placeholder() -> Hsla {
    color(theme().muted_foreground)
}

/// 强调色：选中、在线状态。主按钮的底色用 `theme().primary`，两者在深色下不同。
pub(crate) fn mint() -> AdaptiveColor {
    token("mint")
}

/// 主按钮按下时的底色。
pub(crate) fn pressed() -> AdaptiveColor {
    token("pressed")
}

/// “等待确认”的颜色。
pub(crate) fn waiting() -> AdaptiveColor {
    token("waiting")
}

/// “等待确认”那一行的底色。
pub(crate) fn waiting_surface() -> AdaptiveColor {
    token("waiting-surface")
}

/// 终端画面的底色。
pub(crate) fn terminal() -> AdaptiveColor {
    token("terminal")
}

/// 终端画面里能单独左右滚动的那一块的底色。
pub(crate) fn terminal_raised() -> AdaptiveColor {
    token("terminal-raised")
}

/// 终端画面的文字颜色。
pub(crate) fn terminal_foreground() -> AdaptiveColor {
    token("terminal-foreground")
}

/// 选中文字的底色，用在页面、卡片和输入框上。
pub(crate) fn selection() -> Hsla {
    color(token("selection"))
}

/// 深色底上的选中底色：上面那种在绿色气泡和终端画面上看不出来。
pub(crate) fn selection_on_dark() -> Hsla {
    white().opacity(0.35)
}

/// 一个图标：按 `size` 的高度显示，宽度按原图比例，颜色由 `tint` 决定。
pub(crate) fn glyph(
    icon: Icon,
    size: f32,
    tint: impl Fn() -> AdaptiveColor + 'static,
) -> impl IntoElement {
    let asset = icon.asset();
    let width = size * asset.size.width.0 / asset.size.height.0;
    image(asset).w(px(width)).h(px(size)).tint_color(tint)
}

/// 随状态换的图标，只用于方形的图标。
pub(crate) fn live_glyph(
    icon: impl Fn() -> Icon + 'static,
    size: f32,
    tint: impl Fn() -> AdaptiveColor + 'static,
) -> impl IntoElement {
    image(move || ImageSrc::from(icon().asset()))
        .w(px(size))
        .h(px(size))
        .tint_color(tint)
}

/// 会话状态的文案。
pub(crate) fn state_text(session: &Session) -> &'static str {
    match session.state {
        SessionState::Running => "运行中",
        SessionState::Idle => "空闲",
        SessionState::WaitingForUser if session.question => "等你回答",
        SessionState::WaitingForUser => "等待确认",
        SessionState::Unknown => "未知",
    }
}

/// 会话里跑的是什么。认不出是哪种 agent，或对方是旧版时，只说是 agent。
pub(crate) fn kind_text(session: &Session) -> &'static str {
    match session.agent {
        _ if !session.is_agent => "终端",
        Some(AgentKind::ClaudeCode) => "Claude Code",
        Some(AgentKind::Codex) => "Codex",
        Some(AgentKind::Other) | None => "Agent",
    }
}

/// 会话的图标，只分 agent 和普通终端，是哪种 agent 由旁边的文字说明。`dot` 为真时在右下角加一个状态圆点。`surface` 是图标所在那一行的底色，用来把圆点和图标隔开。
pub(crate) fn kind_badge(
    session: &Session,
    dot: bool,
    surface: impl Fn() -> AdaptiveColor + 'static,
) -> impl IntoElement {
    let (icon, tint): (_, fn() -> AdaptiveColor) = if session.is_agent {
        (Icon::Agent, || theme().foreground)
    } else {
        (Icon::Terminal, || theme().muted_foreground)
    };
    let state = session.state;
    view()
        .w(px(28.0))
        .h(px(28.0))
        .items_center()
        .justify_center()
        .rounded(px(RADIUS_ROW))
        .bg(move || theme().secondary)
        .child(glyph(icon, 16.0, tint))
        .child(dot.then(|| {
            view()
                .absolute()
                .right(px(-3.0))
                .bottom(px(-3.0))
                .p(px(2.0))
                .rounded(px(6.0))
                .bg(surface)
                .child(
                    view()
                        .w(px(8.0))
                        .h(px(8.0))
                        .rounded(px(4.0))
                        .bg(move || state_color(state)),
                )
        }))
}

/// 会话状态的颜色。
pub(crate) fn state_color(state: SessionState) -> AdaptiveColor {
    match state {
        SessionState::Running => mint(),
        SessionState::WaitingForUser => waiting(),
        SessionState::Idle | SessionState::Unknown => theme().muted_foreground.opacity(0.45),
    }
}

/// 标题旁边要显示的工作区名。没有名称，或与会话同名(cmux 常用会话的标题命名工作区)时不重复。
pub(crate) fn workspace_line<'a>(workspace: &'a str, session: &str) -> Option<&'a str> {
    let workspace = workspace.trim();
    (!workspace.is_empty() && workspace != session.trim()).then_some(workspace)
}

/// 连接状态的文案。
pub(crate) fn link_text(link: Link, via: Option<Via>) -> &'static str {
    match link {
        Link::Online if via == Some(Via::Lan) => "已直连",
        Link::Online => "已远程连接",
        Link::Connecting => "正在连接…",
        Link::MacOffline => "不在线",
        Link::RelayUnreachable => "无法连接",
        Link::Unpaired => "未配对",
    }
}

/// 连接状态的图标。
pub(crate) fn link_icon(link: Link, via: Option<Via>) -> Icon {
    match link {
        Link::Online if via == Some(Via::Lan) => Icon::Wifi,
        Link::Online | Link::Connecting => Icon::Cloud,
        Link::MacOffline | Link::RelayUnreachable | Link::Unpaired => Icon::WifiOff,
    }
}

/// 连接状态的颜色。
pub(crate) fn link_color(link: Link) -> AdaptiveColor {
    match link {
        Link::Online => mint(),
        Link::Connecting => theme().muted_foreground,
        Link::MacOffline | Link::RelayUnreachable | Link::Unpaired => theme().destructive,
    }
}

/// 正文。
pub(crate) fn body(content: impl IntoReactive<SharedString>) -> Text {
    text(content)
        .text_size(px(13.0))
        .line_height(px(18.0))
        .text_color(move || theme().foreground)
}

/// 次要说明文字。
pub(crate) fn hint(content: impl IntoReactive<SharedString>) -> Text {
    text(content)
        .text_size(px(12.0))
        .line_height(px(17.0))
        .text_color(move || theme().muted_foreground)
}

/// 出错的说明。
pub(crate) fn problem(content: impl IntoReactive<SharedString>) -> Text {
    text(content)
        .text_size(px(12.0))
        .line_height(px(17.0))
        .text_color(move || theme().destructive)
}

/// 主要按钮。
pub(crate) fn primary_button(
    label: impl IntoReactive<SharedString>,
    disabled: impl Fn() -> bool + 'static,
    on_press: impl Fn() + 'static,
) -> ButtonElement {
    push_button(label, || theme().primary_foreground, on_press)
        .disabled(disabled)
        .bg(move || theme().primary)
        .hover(|style| style.bg(pressed))
        .active(|style| style.opacity(0.8))
        .disabled_style(|style| style.opacity(0.4))
}

/// 次要按钮。
pub(crate) fn secondary_button(
    label: &'static str,
    on_press: impl Fn() + 'static,
) -> ButtonElement {
    push_button(label, || theme().foreground, on_press)
        .bg(move || theme().secondary)
        .hover(|style| style.bg(move || theme().accent))
        .active(|style| style.opacity(0.6))
}

fn push_button(
    label: impl IntoReactive<SharedString>,
    tint: fn() -> AdaptiveColor,
    on_press: impl Fn() + 'static,
) -> ButtonElement {
    button()
        .on_press(on_press)
        .items_center()
        .justify_center()
        .px(px(16.0))
        .h(px(32.0))
        .rounded(px(RADIUS_ROW))
        .child(
            text(label)
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(tint),
        )
}

/// 鼠标停留时显示的说明。
pub(crate) fn tip(label: &'static str) -> impl IntoTooltip {
    tooltip().child(
        view()
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(6.0))
            .bg(move || theme().foreground)
            .child(
                text(label)
                    .text_size(px(12.0))
                    .text_color(move || theme().background),
            ),
    )
}

/// 只有图标的按钮；`label` 是读屏时念的名字，鼠标停留时也显示它。
pub(crate) fn icon_button(
    icon: Icon,
    size: f32,
    label: &'static str,
    on_press: impl Fn() + 'static,
) -> ButtonElement {
    button()
        .accessibility_label(label)
        .tooltip(tip(label))
        .on_press(on_press)
        .w(px(28.0))
        .h(px(28.0))
        .items_center()
        .justify_center()
        .rounded(px(RADIUS_ROW))
        .hover(|style| style.bg(move || theme().secondary))
        .active(|style| style.opacity(0.5))
        .child(glyph(icon, size, || theme().muted_foreground))
}

/// 没有底色的文字按钮。
pub(crate) fn text_button(
    label: impl Fn() -> String + 'static,
    tint: fn() -> AdaptiveColor,
    on_press: impl Fn() + 'static,
) -> ButtonElement {
    button()
        .on_press(on_press)
        .px(px(8.0))
        .h(px(28.0))
        .justify_center()
        .rounded(px(RADIUS_ROW))
        .hover(move |style| style.bg(move || tint().opacity(0.12)))
        .active(|style| style.opacity(0.6))
        .child(
            text(label)
                .text_size(px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(tint),
        )
}

/// 分段控件的底，里面放几段 [`segment`]。
pub(crate) fn segments() -> View {
    view()
        .flex_row()
        .gap(px(2.0))
        .p(px(2.0))
        .rounded(px(9.0))
        .bg(move || theme().secondary)
}

/// 分段控件里的一段，选中的那一段是卡片色。
pub(crate) fn segment(
    label: &'static str,
    test_id: &'static str,
    selected: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> ButtonElement {
    button()
        .test_id(test_id)
        .selected(selected)
        .on_press(on_press)
        .items_center()
        .justify_center()
        .px(px(12.0))
        .h(px(24.0))
        .rounded(px(7.0))
        .bg(move || {
            if selected() {
                theme().card
            } else {
                AdaptiveColor::TRANSPARENT
            }
        })
        .active(|style| style.opacity(0.6))
        .child(
            text(label)
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || {
                    if selected() {
                        mint()
                    } else {
                        theme().muted_foreground
                    }
                }),
        )
}

/// 单行输入框的外观。
pub(crate) fn field(
    test_id: &'static str,
    placeholder_text: &'static str,
    value: Signal<String>,
) -> Input {
    input()
        .test_id(test_id)
        .value(move || value.get())
        .on_change(move |text: &str| value.set(text.to_owned()))
        .placeholder(placeholder_text)
        .placeholder_color(placeholder)
        .px(px(10.0))
        .h(px(32.0))
        .bg(move || theme().card)
        .border_1()
        .border_color(move || theme().border)
        .rounded(px(RADIUS_ROW))
        .text_size(px(13.0))
        .text_color(move || theme().foreground)
}

/// 占满一块、居中的一句说明。
pub(crate) fn notice(message: impl IntoReactive<SharedString>) -> View {
    view()
        .flex_1()
        .items_center()
        .justify_center()
        .p(px(24.0))
        .child(hint(message).text_center())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_workspace_named_after_its_session_is_not_repeated() {
        assert_eq!(
            workspace_line("接口限流改造", "Claude Code"),
            Some("接口限流改造")
        );
        assert_eq!(workspace_line("日志排查 ", "日志排查"), None);
        assert_eq!(workspace_line("", "终端"), None);
    }
}
