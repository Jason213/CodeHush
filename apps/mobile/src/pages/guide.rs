//! 首次打开的引导：先选现在的情况(手机在不在电脑旁)，再看这种用法要准备什么。
//! 设置里可以随时再看一遍。

use nsh_base::{button, nav_page, theme};
use nsh_core::{element::NavPage, prelude::*};

use crate::{
    nav, state,
    ui::{self, Icon},
};

/// Tailscale 各平台的下载页。
const TAILSCALE: &str = "https://tailscale.com/download";

/// 横屏时最下面那个按钮的宽度，左边留给说明。
const BUTTON_IN_LANDSCAPE: f32 = 248.0;

/// 一种用法的卡片，点选其中一张。
fn choice_card(
    icon: Icon,
    title: &'static str,
    detail: &'static str,
    test_id: &'static str,
    selected: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .test_id(test_id)
        .selected(selected)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .gap(px(14.0))
        .p_4()
        .rounded(px(ui::RADIUS_LARGE))
        .bg(move || theme().card)
        .border_2()
        .border_color(move || if selected() { ui::mint() } else { theme().card })
        .active(|style| style.opacity(0.7))
        .style_when(ui::landscape, |style| style.flex_1())
        .child(ui::glyph(icon, 28.0, ui::mint))
        .child(
            view()
                .flex_1()
                .gap_1()
                .child(
                    text(title)
                        .text_size(px(18.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(move || theme().foreground),
                )
                .child(
                    text(detail)
                        .text_size(px(15.0))
                        .line_height(px(21.0))
                        .text_color(move || theme().muted_foreground),
                ),
        )
        // 没选中时也占着位置，选中与否文字不会重新排。
        .child(
            view()
                .w(px(20.0))
                .child(when(selected, || ui::glyph(Icon::Check, 20.0, ui::mint))),
        )
}

/// 要做的一件事：序号、标题和说明。
pub(super) fn step(
    number: &'static str,
    title: &'static str,
    detail: &'static str,
) -> impl IntoElement {
    view()
        .flex_row()
        .gap(px(12.0))
        .px_4()
        .py_3()
        .child(
            view()
                .w(px(26.0))
                .h(px(26.0))
                .rounded(px(13.0))
                .items_center()
                .justify_center()
                .bg(move || theme().accent)
                .child(
                    text(number)
                        .text_size(px(14.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(ui::mint),
                ),
        )
        .child(
            view()
                .flex_1()
                .gap(px(3.0))
                .child(
                    text(title)
                        .text_size(px(16.0))
                        .line_height(px(24.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().foreground),
                )
                .child(ui::hint(detail)),
        )
}

/// 手机当麦克风要准备什么。
fn beside_steps() -> impl IntoElement {
    ui::card()
        .child(step(
            "1",
            "在 Mac 上打开轻码",
            "允许它使用“辅助功能”，才能替你按听写快捷键。",
        ))
        .child(ui::divider())
        .child(step(
            "2",
            "把输入设备选为“轻码”",
            "在你用的语音输入法或听写软件里选，并把它的说话快捷键设成和轻码里一样。",
        ))
        .child(ui::divider())
        .child(step(
            "3",
            "手机和 Mac 连同一个 Wi-Fi",
            "配对后按住说话，轻声就行，文字会打进 Mac 当前的窗口。",
        ))
}

/// 远程控制会话要准备什么。
fn away_steps() -> impl IntoElement {
    view()
        .gap_3()
        .child(
            ui::card()
                .child(step(
                    "1",
                    "手机和 Mac 都装上 Tailscale",
                    "登录同一个账号并保持连接。它让两台设备像在同一个局域网里，不在一个 Wi-Fi 也能连上。",
                ))
                .child(ui::divider())
                .child(step(
                    "2",
                    "让 Mac 保持开机",
                    "可以锁屏，不能睡眠。cmux 和轻码都要开着。",
                ))
                .child(ui::divider())
                .child(step(
                    "3",
                    "配对后就能看到会话",
                    "查看进度、发送指令、答复待确认的提问，也能新建会话。",
                )),
        )
        .child(
            button()
                .test_id("get-tailscale")
                .on_press(|| drop(open_url(TAILSCALE)))
                .min_h(px(48.0))
                .items_center()
                .justify_center()
                .rounded(px(ui::RADIUS_LARGE))
                .border_1()
                .border_color(ui::mint)
                .active(|style| style.opacity(0.6))
                .child(
                    text("获取 Tailscale")
                        .text_size(px(16.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(ui::mint),
                ),
        )
}

/// 引导的内容。`chosen` 是一开始选中的用法(真是当麦克风)，`done` 是最后一步按钮的图标和文案，看完后把选的用法交给 `finish`。
fn guide(
    chosen: Option<bool>,
    done: (Icon, &'static str),
    finish: impl Fn(bool) + Clone + 'static,
) -> impl IntoElement {
    let choice = signal(chosen);
    let preparing = signal(false);
    let beside = move || choice.get() == Some(true);
    let title = move || match (preparing.get(), beside()) {
        (false, _) => "你现在怎么用？",
        (true, true) => "把手机当麦克风",
        (true, false) => "远程控制会话",
    };
    let lead = move || {
        if preparing.get() {
            "用之前准备好这几件事。"
        } else {
            "轻码让手机和 Mac 配合使用，先选你现在的情况。"
        }
    };
    view()
        .flex_1()
        .child(
            scroll().flex_1().child(
                view()
                    .px_4()
                    .pt_3()
                    .pb_4()
                    .gap_4()
                    .child(
                        view()
                            .px_1()
                            .gap_2()
                            .child(
                                text(title)
                                    .test_id("guide-title")
                                    .text_size(px(28.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(move || theme().foreground),
                            )
                            .child(
                                text(lead)
                                    .text_size(px(16.0))
                                    .line_height(px(23.0))
                                    .text_color(move || theme().muted_foreground),
                            ),
                    )
                    .child(
                        when(
                            move || preparing.get(),
                            move || view().child(when(beside, beside_steps).otherwise(away_steps)),
                        )
                        .otherwise(move || {
                            view()
                                .gap_3()
                                .style_when(ui::landscape, |style| style.flex_row())
                                .child(choice_card(
                                    Icon::Mic,
                                    "手机在电脑旁边",
                                    "把手机当麦克风，轻声说话，文字打进 Mac 当前的窗口。",
                                    "guide-beside",
                                    move || choice.get() == Some(true),
                                    move || choice.set(Some(true)),
                                ))
                                .child(choice_card(
                                    Icon::Laptop,
                                    "手机不在电脑旁边",
                                    "远程查看和控制 cmux 会话。",
                                    "guide-away",
                                    move || choice.get() == Some(false),
                                    move || choice.set(Some(false)),
                                ))
                        }),
                    ),
            ),
        )
        .child(
            view()
                .px_4()
                .pt_2()
                .pb_safe_area_plus(px(12.0))
                .gap_2()
                // 横屏时说明和按钮并成一行。
                .style_when(ui::landscape, |style| style.flex_row().items_center())
                .child(
                    view()
                        .items_center()
                        .style_when(ui::landscape, |style| style.flex_1().items_start())
                        .child(
                            ui::hint("进入以后，在首页顶部可以随时切换两种用法。").text_center(),
                        ),
                )
                .child(when(
                    move || !preparing.get(),
                    move || {
                        view()
                            .style_when(ui::landscape, |style| style.w(px(BUTTON_IN_LANDSCAPE)))
                            .child(ui::primary_button(
                                None,
                                "下一步",
                                move || choice.get().is_none(),
                                move || preparing.set(true),
                            ))
                    },
                ))
                .child(when(
                    move || preparing.get(),
                    move || {
                        let finish = finish.clone();
                        view()
                            .gap_1()
                            .style_when(ui::landscape, |style| {
                                style.flex_row_reverse().items_center().gap_4()
                            })
                            .child(
                                view()
                                    .style_when(ui::landscape, |style| {
                                        style.w(px(BUTTON_IN_LANDSCAPE))
                                    })
                                    .child(ui::primary_button(
                                        done.0,
                                        done.1,
                                        || false,
                                        move || finish(choice.get_untracked() == Some(true)),
                                    )),
                            )
                            .child(
                                view().items_center().child(
                                    ui::text_button("上一步", ui::mint, move || {
                                        preparing.set(false)
                                    })
                                    .test_id("guide-back"),
                                ),
                            )
                    },
                )),
        )
}

/// 没看过时一打开就显示的引导。没配对的看完去配对，已经配对的直接开始用。
pub(crate) fn first_guide() -> impl IntoElement {
    let done = if state::unpaired() {
        (Icon::Link, "去配对")
    } else {
        (Icon::Check, "开始使用")
    };
    view()
        .flex_1()
        .bg(move || theme().background)
        .pt_safe_area()
        .px_safe_area()
        .child(
            view()
                .px(px(20.0))
                .pt(px(4.0))
                .min_h(px(ui::TOUCH))
                .justify_center()
                .child(
                    text("轻码")
                        .text_size(px(20.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(ui::mint),
                ),
        )
        .child(guide(None, done, state::finish_guide))
}

/// 从设置里再看一遍。换了用法，首页也跟着切过去。
pub(crate) fn guide_page() -> NavPage {
    nav_page()
        .title("使用说明")
        .header(ui::header("使用说明"))
        .header_style_with(ui::header_colors)
        .header_shadow_visible(false)
        .child(
            view()
                .flex_1()
                .bg(move || theme().background)
                .px_safe_area()
                .child(guide(
                    Some(state::mic_mode()),
                    (Icon::Check, "完成"),
                    |mic_mode| {
                        state::finish_guide(mic_mode);
                        nav::reset();
                    },
                )),
        )
}
