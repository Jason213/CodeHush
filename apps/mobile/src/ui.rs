//! 页面共用的小部件和文案。

use ch_client::{Link, Via};
use ch_proto::{AgentKind, Session, SessionState};
use nsh_base::{ButtonElement, button, theme};
use nsh_core::{
    element::{AdaptiveColor, ImageAsset, ImageSrc, StyleRefinement},
    prelude::*,
};

use crate::{nav, platform};

/// 主按钮和大卡片的圆角。
pub(crate) const RADIUS_LARGE: f32 = 16.0;
/// 列表卡片和输入框的圆角。
pub(crate) const RADIUS_CARD: f32 = 14.0;
/// 快捷按键的圆角。
pub(crate) const RADIUS_KEY: f32 = 12.0;
/// 可点按控件的最小高度，按两个系统各自的规范。
pub(crate) const TOUCH: f32 = if cfg!(target_os = "android") {
    48.0
} else {
    44.0
};

/// 高度不到这么多，竖屏那样一层层往下排就没有地方留给内容了。手机横过来都在这以下，平板和电脑上的窗口都够高。
const SHORT: f32 = 500.0;

/// 随应用打包的线条图标。
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Icon {
    Agent,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    Back,
    Bell,
    Check,
    Cloud,
    Devices,
    Expand,
    Folder,
    Gear,
    Keyboard,
    Laptop,
    Link,
    Listening,
    Mic,
    More,
    Plus,
    Return,
    Right,
    Scan,
    Search,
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
            Self::Back => asset!("back.svg"),
            Self::Bell => asset!("bell.svg"),
            Self::Check => asset!("check.svg"),
            Self::Cloud => asset!("cloud.svg"),
            Self::Devices => asset!("devices.svg"),
            Self::Expand => asset!("expand.svg"),
            Self::Folder => asset!("folder.svg"),
            Self::Gear => asset!("gear.svg"),
            Self::Keyboard => asset!("keyboard.svg"),
            Self::Laptop => asset!("laptop.svg"),
            Self::Link => asset!("link.svg"),
            Self::Listening => asset!("listening.svg"),
            Self::Mic => asset!("mic.svg"),
            Self::More => asset!("more.svg"),
            Self::Plus => asset!("plus.svg"),
            Self::Return => asset!("return.svg"),
            Self::Right => asset!("right.svg"),
            Self::Scan => asset!("scan.svg"),
            Self::Search => asset!("search.svg"),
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

/// 强调色：链接、选中状态、在线状态。主按钮的底色用 `theme().primary`，两者在深色下不同。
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

/// “等待确认”卡片的底色。
pub(crate) fn waiting_surface() -> AdaptiveColor {
    token("waiting-surface")
}

/// 终端画面的底色。
pub(crate) fn terminal() -> AdaptiveColor {
    token("terminal")
}

/// 终端画面里能左右滑的那一块的底色，看得出它和前后的文字不是一起滑的。
pub(crate) fn terminal_raised() -> AdaptiveColor {
    token("terminal-raised")
}

/// 终端画面的文字颜色。
pub(crate) fn terminal_foreground() -> AdaptiveColor {
    token("terminal-foreground")
}

/// 手机横过来拿着：宽，但是很矮。这时能并排的都并排，把高度留给内容。
pub(crate) fn landscape() -> bool {
    let window = window();
    lies_flat(window.width, window.height)
}

fn lies_flat(width: Points, height: Points) -> bool {
    width > height && height < px(SHORT)
}

/// 选中文字的底色，用在页面、卡片和输入框上。Android 默认的是半透明白色，叠在浅色页面上看不出选了哪里。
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

/// 会话里跑的是什么。认不出是哪种 agent，或 Mac 端是旧版时，只说是 agent。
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
    surface: fn() -> AdaptiveColor,
) -> impl IntoElement {
    let (icon, tint): (_, fn() -> AdaptiveColor) = if session.is_agent {
        (Icon::Agent, || theme().foreground)
    } else {
        (Icon::Terminal, || theme().muted_foreground)
    };
    let state = session.state;
    view()
        .w(px(34.0))
        .h(px(34.0))
        .items_center()
        .justify_center()
        .rounded(px(10.0))
        .bg(move || theme().secondary)
        .child(glyph(icon, 20.0, tint))
        .child(dot.then(|| {
            view()
                .absolute()
                .right(px(-4.0))
                .bottom(px(-4.0))
                .p(px(2.0))
                .rounded(px(7.0))
                .bg(surface)
                .child(
                    view()
                        .w(px(10.0))
                        .h(px(10.0))
                        .rounded(px(5.0))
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

/// 连接状态的文案。已连接时说明走的是哪一种连接。
pub(crate) fn link_text(link: Link, via: Option<Via>) -> &'static str {
    match link {
        // 网页版经 Tailscale 连回打开它的地址，说不准是不是局域网。
        Link::Online if platform::WEB => "已连接",
        Link::Online if via == Some(Via::Lan) => "局域网直连",
        Link::Online => "远程连接",
        Link::Connecting => "正在连接…",
        Link::MacOffline => "Mac 不在线",
        Link::RelayUnreachable => "无法连接",
        Link::Unpaired => "未连接",
    }
}

/// 网页版放在页面最下面的一截空白：键盘打开时，把内容顶到键盘上方浮着的工具栏上面。
pub(crate) fn above_keyboard() -> impl IntoElement {
    let bar = platform::above_keyboard();
    view().h(move || {
        px(if keyboard_height() > px(0.0) {
            bar
        } else {
            0.0
        })
    })
}

/// 连接状态的图标：局域网、远程、连不上各一个。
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

/// 次要说明文字。
pub(crate) fn hint(content: impl IntoReactive<SharedString>) -> Text {
    text(content)
        .text_size(px(13.0))
        .line_height(px(18.0))
        .text_color(move || theme().muted_foreground)
}

/// 分组标题。
pub(crate) fn section(title: impl IntoReactive<SharedString>) -> impl IntoElement {
    text(title)
        .text_size(px(15.0))
        .font_weight(FontWeight::BOLD)
        .text_color(move || theme().foreground)
}

/// 一块卡片：列表分组、设置分组用。
pub(crate) fn card() -> View {
    view()
        .rounded(px(RADIUS_LARGE))
        .bg(move || theme().card)
        .overflow_hidden()
}

/// 卡片里两行之间的分隔线，左边与文字对齐。
pub(crate) fn divider() -> impl IntoElement {
    view().h(px(1.0)).ml(px(16.0)).bg(move || theme().border)
}

/// 主要按钮：图标加文字，底色是主按钮色，按下变深。
pub(crate) fn primary_button(
    icon: impl Into<Option<Icon>>,
    label: impl IntoReactive<SharedString>,
    disabled: impl Fn() -> bool + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .disabled(disabled)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap_2()
        .px_4()
        .min_h(px(52.0))
        .rounded(px(RADIUS_LARGE))
        .bg(move || theme().primary)
        .active(|style| style.bg(pressed))
        .disabled_style(|style| style.opacity(0.4))
        .child(
            icon.into()
                .map(|icon| glyph(icon, 20.0, || theme().primary_foreground)),
        )
        .child(
            text(label)
                .text_size(px(17.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().primary_foreground),
        )
}

/// 分段控件里的一段：选中的那一段是卡片色并带对勾。放在浅灰底的一行里使用，几段平分宽度。
pub(crate) fn segment(
    label: impl IntoReactive<SharedString>,
    test_id: &'static str,
    selected: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    segment_base(true, label, test_id, selected, on_press)
        .flex_1()
        .min_h(px(TOUCH))
}

/// 不带对勾的一段，选中的靠强调色区分。三段并排时用它，窄屏上也放得下。
pub(crate) fn plain_segment(
    label: impl IntoReactive<SharedString>,
    test_id: &'static str,
    selected: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    segment_base(false, label, test_id, selected, on_press)
        .flex_1()
        .min_h(px(TOUCH))
}

/// 放在标题旁边的一段：只占文字那么宽，不带对勾，选中的靠强调色区分；看着矮一些，能点的范围照旧。
pub(crate) fn small_segment(
    label: impl IntoReactive<SharedString>,
    test_id: &'static str,
    selected: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    const HEIGHT: f32 = 34.0;
    let beyond = px((TOUCH - HEIGHT) / 2.0);
    segment_base(false, label, test_id, selected, on_press)
        .px(px(13.0))
        .min_h(px(HEIGHT))
        .hit_slop(EdgeInsets {
            top: beyond,
            bottom: beyond,
            ..EdgeInsets::zero()
        })
}

fn segment_base(
    check: bool,
    label: impl IntoReactive<SharedString>,
    test_id: &'static str,
    selected: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> ButtonElement {
    button()
        .test_id(test_id)
        .selected(selected)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(4.0))
        .rounded(px(10.0))
        .bg(move || {
            if selected() {
                theme().card
            } else {
                AdaptiveColor::TRANSPARENT
            }
        })
        .active(|style| style.opacity(0.6))
        .child(check.then(|| when(selected, || glyph(Icon::Check, 14.0, || theme().foreground))))
        .child(
            text(label)
                .text_size(px(15.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || {
                    // 深色下选中那段的底色和旁边差别很小，没有对勾时要靠文字颜色分清。
                    if check {
                        theme().foreground
                    } else if selected() {
                        mint()
                    } else {
                        theme().muted_foreground
                    }
                }),
        )
}

/// 分段控件的底：浅灰的圆角条，里面放几段 [`segment`]。
pub(crate) fn segments() -> View {
    view()
        .flex_row()
        .gap(px(4.0))
        .p(px(3.0))
        .rounded(px(13.0))
        .bg(move || theme().secondary)
}

/// 文字按钮：强调色的文字，点按区域够大。
pub(crate) fn text_button(
    label: impl IntoReactive<SharedString>,
    color: impl Fn() -> AdaptiveColor + 'static,
    on_press: impl Fn() + 'static,
) -> ButtonElement {
    button()
        .on_press(on_press)
        .min_h(px(TOUCH))
        .justify_center()
        .active(|style| style.opacity(0.5))
        .child(
            text(label)
                .text_size(px(15.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color),
        )
}

/// 只有图标的按钮；`label` 是读屏时念的名字。
pub(crate) fn icon_button(
    icon: Icon,
    label: &'static str,
    on_press: impl Fn() + 'static,
) -> ButtonElement {
    button()
        .accessibility_label(label)
        .on_press(on_press)
        .w(px(TOUCH))
        .h(px(TOUCH))
        .items_center()
        .justify_center()
        .active(|style| style.opacity(0.5))
        .child(glyph(icon, 24.0, || theme().foreground))
}

/// 系统页头的配色：底色与页面一致，按钮用强调色。
pub(crate) fn header_colors(style: StyleRefinement) -> StyleRefinement {
    style
        .bg(move || theme().background)
        .text_color(move || theme().foreground)
        .tint_color(mint)
}

/// 电脑上和网页上的页头；iOS 和 Android 用系统的页头，由页面的标题提供。
pub(crate) fn header(title: impl IntoReactive<SharedString>) -> impl IntoElement {
    header_with(
        text(title)
            .number_of_lines(1)
            .text_size(px(17.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(move || theme().foreground),
    )
}

/// 会话页的标题，下面一行小字是所在的工作区。两行都只占一行，超出的部分截断。
pub(crate) fn session_title(
    title: impl Fn() -> String + 'static,
    workspace: impl Fn() -> Option<String> + Clone + 'static,
) -> View {
    let shown = workspace.clone();
    view()
        .child(
            text(title)
                .number_of_lines(1)
                .text_size(px(17.0))
                .line_height(px(22.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().foreground),
        )
        .child(when(
            move || shown().is_some(),
            move || {
                let workspace = workspace.clone();
                text(move || workspace().unwrap_or_default())
                    .test_id("session-workspace")
                    .number_of_lines(1)
                    .text_size(px(13.0))
                    .line_height(px(16.0))
                    .text_color(move || theme().muted_foreground)
            },
        ))
}

/// 标题旁边要显示的工作区名。没有名称，或与会话同名(cmux 常用会话的标题命名工作区)时不重复。
pub(crate) fn workspace_line<'a>(workspace: &'a str, session: &str) -> Option<&'a str> {
    let workspace = workspace.trim();
    (!workspace.is_empty() && workspace != session.trim()).then_some(workspace)
}

/// 自己画的页头：返回按钮和标题 `title`。
pub(crate) fn header_with(title: impl IntoElement) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .gap_1()
        .px_2()
        .min_h(px(52.0))
        .bg(move || theme().background)
        .child(when(nav::can_go_back, || {
            icon_button(Icon::Back, "返回", nav::pop)
        }))
        .child(view().flex_1().px_2().child(title))
}

/// 固定在页面最下面的一条：几行说明 `notes`，下面是主按钮。横屏时说明在左边，按钮在右边，少占一行。
pub(crate) fn footer(notes: View, button: impl IntoElement) -> impl IntoElement {
    view()
        .pb_safe_area_plus(px(8.0))
        .style_when(landscape, |style| style.flex_row().items_center())
        .child(notes.style_when(landscape, |style| style.flex_1()))
        .child(
            view()
                .px_4()
                .pt_3()
                .style_when(landscape, |style| style.w(px(280.0)))
                .child(button),
        )
}

/// 只显示一句说明的整页，用于无法启动的情况。
pub(crate) fn notice_page(message: String) -> impl IntoElement {
    view()
        .flex_1()
        .p_safe_area()
        .items_center()
        .justify_center()
        .child(hint(message))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_phone_on_its_side_is_landscape() {
        let flat = |width: f32, height: f32| lies_flat(px(width), px(height));
        // 小屏和大屏的手机横过来。
        assert!(flat(667.0, 375.0));
        assert!(flat(956.0, 440.0));
        // 竖着拿、平板横着放、电脑浏览器里的宽窗口。
        assert!(!flat(390.0, 844.0));
        assert!(!flat(1180.0, 820.0));
        assert!(!flat(1440.0, 900.0));
    }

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
