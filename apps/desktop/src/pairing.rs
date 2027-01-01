//! 配对：粘贴对方“轻码”给出的配对文本。

use nsh_base::{dialog, theme, title_bar};
use nsh_core::{element::Dialog, prelude::*};

use crate::{
    state,
    ui::{self, Icon},
};

/// 还没有配对时的整个窗口。
pub(crate) fn first_pairing() -> impl IntoElement {
    view().flex_1().child(title_bar().h(px(ui::HEADER))).child(
        view()
            .flex_1()
            .items_center()
            .justify_center()
            .px(px(24.0))
            .pb(px(ui::HEADER))
            .child(form("连接运行 cmux 的 Mac", None::<fn()>, || {})),
    )
}

/// 换一台 Mac：原来的配对一直留着，新的配对成功才替换。
pub(crate) fn change_mac(open: Signal<bool>) -> Dialog {
    let close = move || open.set(false);
    dialog()
        .label("更换 Mac")
        .on_cancel(close)
        .flex_1()
        .items_center()
        .justify_center()
        .bg(black().opacity(0.35))
        .child(
            view()
                .p(px(28.0))
                .rounded(px(ui::RADIUS_CARD))
                .bg(move || theme().background)
                .child(form("更换 Mac", Some(close), close)),
        )
}

/// 配对的操作部分。`cancel` 是“取消”按钮的动作，没有时不显示它；配对成功后执行 `done`。
fn form<C: Fn() + 'static>(
    title: &'static str,
    cancel: Option<C>,
    done: impl Fn() + Copy + 'static,
) -> impl IntoElement {
    let pairing_text = signal(String::new());
    let busy = signal(false);
    let failure = signal(None::<String>);
    let blocked = move || busy.get() || pairing_text.with(|text| text.trim().is_empty());
    let submit = move || {
        if untracked(blocked) {
            return;
        }
        busy.set(true);
        failure.set(None);
        state::pair(
            pairing_text.get_untracked().trim().to_owned(),
            move |result| {
                busy.set(false);
                match result {
                    Ok(()) => done(),
                    Err(reason) => failure.set(Some(reason)),
                }
            },
        );
    };
    let label = move || {
        SharedString::from(if busy.get() {
            "正在配对…"
        } else {
            "配对"
        })
    };
    let note = if cancel.is_some() {
        "配对成功后才会换成新的 Mac，现在取消不影响原来的配对。"
    } else {
        "两台 Mac 要在同一个 Wi-Fi 下，或都连上了 Tailscale。"
    };
    view()
        .w(px(420.0))
        .gap(px(14.0))
        .child(
            view()
                .items_center()
                .gap(px(10.0))
                .pb(px(4.0))
                .child(ui::glyph(Icon::Laptop, 40.0, ui::mint))
                .child(
                    text(title)
                        .text_size(px(20.0))
                        .line_height(px(27.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(move || theme().foreground),
                )
                .child(
                    ui::body("在那台 Mac 的轻码里点“配对手机”，\n再点“复制配对文本”，粘贴到这里。")
                        .text_center()
                        .text_color(move || theme().muted_foreground),
                ),
        )
        .child(
            ui::field("pairing-text", "粘贴配对文本", pairing_text)
                .auto_focus(true)
                .on_submit(move |_: &str| submit()),
        )
        .child(when(
            move || failure.with(Option::is_some),
            move || {
                ui::problem(move || failure.get().unwrap_or_default())
                    .test_id("pairing-failure")
                    .text_center()
            },
        ))
        .child(
            view()
                .flex_row()
                .justify_center()
                .gap(px(8.0))
                .children(cancel.map(|cancel| ui::secondary_button("取消", cancel)))
                .child(ui::primary_button(label, blocked, submit).test_id("pair")),
        )
        .child(ui::hint(note).text_center())
}
