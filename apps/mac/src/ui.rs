//! 主窗口的公共控件：颜色、图标、文字、卡片、按钮和设置项的行。外观与手机端一致。

use std::{cell::RefCell, rc::Rc};

use nsh_base::{ButtonElement, button, input, theme};
use nsh_core::{
    element::{AdaptiveColor, ImageAsset},
    prelude::*,
};

/// 卡片的圆角。
const RADIUS_CARD: f32 = 14.0;
/// 按钮和输入框的圆角。
pub(crate) const RADIUS_CONTROL: f32 = 10.0;

/// 随应用打包的线条图标，与手机端是同一套。
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Icon {
    Copy,
    Devices,
    Gear,
    Globe,
    Laptop,
    Link,
    Mic,
    Phone,
    Refresh,
    Terminal,
}

impl Icon {
    fn asset(self) -> ImageAsset {
        match self {
            Self::Copy => asset!("copy.svg"),
            Self::Devices => asset!("devices.svg"),
            Self::Gear => asset!("gear.svg"),
            Self::Globe => asset!("globe.svg"),
            Self::Laptop => asset!("laptop.svg"),
            Self::Link => asset!("link.svg"),
            Self::Mic => asset!("mic.svg"),
            Self::Phone => asset!("phone.svg"),
            Self::Refresh => asset!("refresh.svg"),
            Self::Terminal => asset!("terminal.svg"),
        }
    }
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

/// 主题里应用自己加的颜色；主题文件缺这一项时退回正文色，不至于看不见。
fn token(name: &str) -> AdaptiveColor {
    let theme = theme();
    theme.color(name).unwrap_or(theme.foreground)
}

/// 强调色：链接、在线状态。主按钮的底色用 `theme().primary`，两者在深色下不同。
pub(crate) fn mint() -> AdaptiveColor {
    token("mint")
}

/// 需要用户处理的事：橙色的圆点。
pub(crate) fn attention() -> AdaptiveColor {
    token("waiting")
}

/// 一个状态圆点。
pub(crate) fn dot(color: impl Fn() -> AdaptiveColor + 'static) -> View {
    view()
        .w(px(8.0))
        .h(px(8.0))
        .rounded(px(4.0))
        .flex_shrink_0()
        .bg(color)
}

/// 正文大小的文字。
pub(crate) fn body(content: impl IntoReactive<SharedString>) -> Text {
    text(content)
        .text_size(px(14.0))
        .text_color(move || theme().foreground)
}

/// 次要说明文字。
pub(crate) fn hint(content: impl IntoReactive<SharedString>) -> Text {
    text(content)
        .text_size(px(12.0))
        .line_height(px(17.0))
        .text_color(move || theme().muted_foreground)
}

/// 一页里的小标题。
pub(crate) fn section(title: &'static str) -> impl IntoElement {
    view().px(px(4.0)).pt(px(6.0)).child(
        text(title)
            .text_size(px(14.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(move || theme().foreground),
    )
}

/// 一页的内容，从上往下排。
pub(crate) fn column() -> View {
    view().gap(px(12.0)).px(px(20.0)).pb(px(20.0))
}

/// 一块卡片。
pub(crate) fn card() -> View {
    view()
        .rounded(px(RADIUS_CARD))
        .bg(move || theme().card)
        .overflow_hidden()
}

/// 卡片里两行之间的分隔线，左边与文字对齐。
pub(crate) fn divider() -> impl IntoElement {
    view().h(px(1.0)).ml(px(14.0)).bg(move || theme().border)
}

/// 给手机扫的二维码。始终是白底黑码，深色外观下也一样，手机才扫得出来。
pub(crate) fn code(
    picture: impl Fn() -> String + 'static,
    test_id: &str,
    side: f32,
) -> impl IntoElement {
    view()
        .p(px(6.0))
        .rounded(px(12.0))
        .bg(rgb(0xffffff))
        .self_start()
        .child(image(picture).test_id(test_id).w(px(side)).h(px(side)))
}

/// 设置项的名称，下面可以带一句说明。
pub(crate) fn label(title: &'static str) -> View {
    view().flex_1().gap(px(2.0)).child(body(title))
}

/// 卡片里的一行：左边是名称，右边是状态或控件。
pub(crate) fn row(label: impl IntoElement, value: impl IntoElement) -> View {
    view()
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .px(px(14.0))
        .py(px(8.0))
        .min_h(px(46.0))
        .child(label)
        .child(value)
}

/// 右边的状态：圆点加文字。`ok` 为真是正常，否则是没有启用。
pub(crate) fn status(
    test_id: &str,
    ok: impl Fn() -> bool + 'static,
    value: impl Fn() -> String + 'static,
) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .gap(px(7.0))
        .child(dot(move || {
            if ok() {
                mint()
            } else {
                theme().muted_foreground
            }
        }))
        .child(
            text(value)
                .test_id(test_id)
                .text_size(px(13.0))
                .text_color(move || theme().muted_foreground),
        )
}

/// 要用户处理的一件事，排在一页的最前面：橙点、说明，有办法处理时右边是按钮。
pub(crate) fn todo(
    test_id: &str,
    title: &'static str,
    detail: &'static str,
    action: Option<ButtonElement>,
) -> impl IntoElement {
    card().test_id(test_id).child(row(
        view()
            .flex_1()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .child(dot(attention))
            .child(label(title).child(hint(detail))),
        view().child(action),
    ))
}

/// 出错时显示的一行说明，没有错误时不占位置。
pub(crate) fn failure_line(failure: Signal<Option<String>>) -> impl IntoElement {
    when(
        move || failure.with(Option::is_some),
        move || {
            view().px(px(4.0)).child(
                text(move || failure.get().unwrap_or_default())
                    .text_size(px(12.0))
                    .text_color(move || theme().destructive),
            )
        },
    )
}

/// 主要按钮：底色是主按钮色，悬停和按下变深。
pub(crate) fn primary_button(
    test_id: &str,
    icon: Option<Icon>,
    label: impl Fn() -> String + 'static,
    on_press: impl Fn() + 'static,
) -> ButtonElement {
    button()
        .test_id(test_id)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .px(px(14.0))
        .min_h(px(32.0))
        .rounded(px(RADIUS_CONTROL))
        .bg(move || theme().primary)
        .hover(|style| style.bg(|| token("pressed")))
        .active(|style| style.bg(|| token("pressed")))
        .child(icon.map(|icon| glyph(icon, 15.0, || theme().primary_foreground)))
        .child(
            text(label)
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().primary_foreground),
        )
}

/// 次要按钮：浅色底。
pub(crate) fn quiet_button(
    test_id: &str,
    icon: Option<Icon>,
    label: impl Fn() -> String + 'static,
    on_press: impl Fn() + 'static,
) -> ButtonElement {
    button()
        .test_id(test_id)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .px(px(12.0))
        .min_h(px(32.0))
        .rounded(px(RADIUS_CONTROL))
        .bg(move || theme().secondary)
        .hover(|style| style.bg(move || theme().accent))
        .active(|style| style.bg(move || theme().accent))
        .child(icon.map(|icon| glyph(icon, 15.0, || theme().foreground)))
        .child(
            text(label)
                .text_size(px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().foreground),
        )
}

/// 开关：轨道加滑块，开着时是主按钮色。
pub(crate) fn toggle(
    test_id: &str,
    label: &'static str,
    on: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .test_id(test_id)
        .accessibility_label(label)
        .selected(on)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .w(px(44.0))
        .h(px(26.0))
        .p(px(2.0))
        .rounded(px(13.0))
        .bg(move || {
            if on() {
                theme().primary
            } else {
                theme().muted_foreground.opacity(0.35)
            }
        })
        .active(|style| style.opacity(0.7))
        // 开着时滑块靠右：前面垫一段撑开。
        .child(when(on, || view().flex_1()))
        .child(
            view()
                .w(px(22.0))
                .h(px(22.0))
                .rounded(px(11.0))
                // 滑块在浅色和深色下都是白的。
                .bg(rgb(0xffffff)),
        )
}

/// 卡片里填写一项设置的一行。按回车、点别处、换到别的分类或关掉窗口时保存，没有改过就不动。
///
/// `save` 返回实际保存的内容，框里换成它；失败时返回可以直接显示的原因。
pub(crate) fn setting(
    title: &'static str,
    placeholder: &'static str,
    test_id: &'static str,
    current: String,
    failure: Signal<Option<String>>,
    save: impl Fn(&str) -> Result<String, String> + Copy + 'static,
) -> impl IntoElement {
    // 换页或关窗口时，信号先随页面销毁，所以要保存的内容和上次保存的内容另外留一份。
    let kept = Rc::new(RefCell::new(current.clone()));
    let latest = Rc::new(RefCell::new(current.clone()));
    let typed = signal(current);
    let saved = signal(false);
    // 正在输入时换页或关窗口，输入框直接消失，不一定会报告失去焦点。
    cleanup({
        let (kept, latest) = (kept.clone(), latest.clone());
        move || {
            if *latest.borrow() != *kept.borrow() {
                let _ = save(&latest.borrow());
            }
        }
    });
    let commit = Rc::new({
        let latest = latest.clone();
        move || {
            let text = latest.borrow().clone();
            if text == *kept.borrow() {
                return;
            }
            let result = save(&text);
            saved.set(result.is_ok());
            match result {
                Ok(now) => {
                    kept.replace(now.clone());
                    latest.replace(now.clone());
                    typed.set(now);
                    failure.set(None);
                }
                Err(reason) => failure.set(Some(reason)),
            }
        }
    });
    let on_return = commit.clone();
    row(
        body(title),
        view()
            .flex_1()
            .flex_row()
            .items_center()
            .justify_end()
            .gap(px(10.0))
            .child(when(move || saved.get(), || hint("已保存")))
            .child(
                input()
                    .test_id(test_id)
                    .value(move || typed.get())
                    .on_change(move |text: &str| {
                        saved.set(false);
                        latest.replace(text.to_owned());
                        typed.set(text.to_owned());
                    })
                    .on_submit(move |_: &str| on_return())
                    .on_blur(move || commit())
                    .placeholder(placeholder)
                    .placeholder_color(|| color(theme().muted_foreground))
                    .w(px(280.0))
                    .px(px(10.0))
                    .min_h(px(30.0))
                    .bg(move || theme().background)
                    .border_1()
                    .border_color(move || theme().border)
                    .rounded(px(8.0))
                    .text_size(px(13.0))
                    .text_color(move || theme().foreground),
            ),
    )
}
