//! 配对：扫 Mac 上的二维码，或粘贴配对文本。网页版在 iPhone 上先说明怎样添加到主屏幕。

use nsh_base::{input, nav_page, theme};
use nsh_core::{element::NavPage, prelude::*};

use super::guide::step;
use crate::{
    nav, platform,
    scan::{Scan, scan},
    state,
    ui::{self, Icon},
};

/// 还没有配对时的整页。
pub(crate) fn pairing() -> impl IntoElement {
    let install = signal(platform::install_first());
    view()
        .flex_1()
        .bg(move || theme().background)
        .p_safe_area()
        .pb_keyboard()
        .child(
            view().px(px(20.0)).pt(px(4.0)).min_h(px(ui::TOUCH)).justify_center().child(
                text("轻码")
                    .text_size(|| px(if ui::landscape() { 20.0 } else { 34.0 }))
                    .font_weight(FontWeight::BOLD)
                    .text_color(move || theme().foreground),
            ),
        )
        .child(
            when(move || install.get(), move || install_steps(install)).otherwise(|| {
                form(
                    "连接你的 Mac",
                    if platform::WEB {
                        "配对不会读取或保存任何会话内容。"
                    } else {
                        "手机和 Mac 要在同一个 Wi-Fi 下，或两边都连上了 Tailscale。配对不会读取或保存任何会话内容。"
                    },
                )
            }),
        )
        .child(when(
            || !platform::WEB,
            || {
                view().items_center().pb_2().child(
                    ui::text_button("查看使用说明", ui::mint, state::reopen_guide)
                        .test_id("open-guide"),
                )
            },
        ))
}

/// 在 iPhone 的浏览器里打开网页版时，先说明怎样添加到主屏幕。
fn install_steps(install: Signal<bool>) -> impl IntoElement {
    scroll().flex_1().child(
        view()
            .px(px(24.0))
            .pt(px(40.0))
            .pb(px(32.0))
            .gap_4()
            .child(
                text("先添加到主屏幕")
                    .text_size(px(28.0))
                    .font_weight(FontWeight::BOLD)
                    .text_center()
                    .text_color(move || theme().foreground),
            )
            .child(
                ui::card()
                    .child(step(
                        "1",
                        "点浏览器的“分享”",
                        "没有看到时，先点地址栏旁边的“…”。",
                    ))
                    .child(ui::divider())
                    .child(step(
                        "2",
                        "选“添加到主屏幕”",
                        "以后像应用一样打开，有会话等你确认时，图标上会显示数字。",
                    ))
                    .child(ui::divider())
                    .child(step(
                        "3",
                        "从主屏幕打开轻码",
                        "在那里扫码配对。在浏览器里配对的，主屏幕上用不了。",
                    )),
            )
            .child(
                view().items_center().child(
                    ui::text_button("先在浏览器里用", ui::mint, move || {
                        install.set(false)
                    })
                    .test_id("skip-install"),
                ),
            ),
    )
}

/// 从设置里换一台 Mac：原来的配对一直留着，新的配对成功才替换，返回就是取消。
pub(crate) fn change_mac() -> NavPage {
    nav_page()
        .title("更换 Mac")
        .header(ui::header("更换 Mac"))
        .header_style_with(ui::header_colors)
        .header_shadow_visible(false)
        .child(
            view()
                .flex_1()
                .bg(move || theme().background)
                .px_safe_area()
                .pb_keyboard()
                .child(form(
                    "连接另一台 Mac",
                    "配对成功后才会换成新的 Mac，中途返回不影响现在的配对。",
                )),
        )
}

/// 配对的操作部分：扫码或粘贴。`note` 是最下面的一句说明。成功后回到首页。
fn form(title: &'static str, note: &'static str) -> impl IntoElement {
    let pairing_text = signal(String::new());
    let busy = signal(false);
    let failure = signal(None::<String>);
    // 平时扫码；扫不了时改成粘贴。
    let pasting = signal(false);
    // 按钮会随“改用扫码/改用粘贴”换掉，结果要由整页来等，不能随按钮一起取消。
    let page = Owner::current();
    let pair = move |text: String| {
        busy.set(true);
        failure.set(None);
        page.run(|| {
            state::pair(text, move |result| {
                busy.set(false);
                match result {
                    // 之前打开的页面属于原来那台 Mac，都关掉。
                    Ok(()) => nav::reset(),
                    Err(reason) => failure.set(Some(reason)),
                }
            });
        });
    };
    let scan_code = move || {
        busy.set(true);
        failure.set(None);
        page.run(|| {
            scan(move |result| {
                busy.set(false);
                let reason = match result {
                    Scan::Text(text) => return pair(text),
                    Scan::Cancelled => return,
                    Scan::Denied => "没有相机权限，请在系统设置中允许访问，或粘贴配对文本。",
                    Scan::NoCamera => "打不开相机，请粘贴配对文本。",
                };
                failure.set(Some(reason.to_owned()));
                pasting.set(true);
            });
        });
    };
    let field = |value: Signal<String>, placeholder: &'static str, test_id: &'static str| {
        input()
            .test_id(test_id)
            .value(move || value.get())
            .on_change(move |text: &str| value.set(text.to_owned()))
            .placeholder(placeholder)
            .placeholder_color(ui::placeholder)
            .px_4()
            .min_h(px(52.0))
            .rounded(px(ui::RADIUS_CARD))
            .bg(move || theme().card)
            .border_1()
            .border_color(move || theme().border)
            .text_size(px(16.0))
            .text_color(move || theme().foreground)
    };
    scroll()
        .flex_1()
        .keyboard_taps(KeyboardTaps::Handled)
        .child(
            view()
                .px(px(24.0))
                .pt(px(56.0))
                .pb(px(32.0))
                .gap_4()
                // 横屏时去掉图标和上下的空白，按钮不用滑动就看得到。
                .style_when(ui::landscape, |style| style.pt(px(4.0)).pb_2())
                .child(
                    view()
                        .items_center()
                        .gap_3()
                        .pb_2()
                        .child(when(
                            || !ui::landscape(),
                            || ui::glyph(Icon::Devices, 48.0, ui::mint),
                        ))
                        .child(
                            text(title)
                                .text_size(px(28.0))
                                .font_weight(FontWeight::BOLD)
                                .text_center()
                                .text_color(move || theme().foreground),
                        )
                        .child(
                            text("在 Mac 上打开轻码，选择“配对手机”，然后扫描显示的二维码。")
                                .text_size(px(16.0))
                                .line_height(px(23.0))
                                .text_center()
                                .text_color(move || theme().muted_foreground),
                        ),
                )
                .child(
                    when(
                        move || pasting.get(),
                        move || {
                            view()
                                .gap_4()
                                .child(field(pairing_text, "粘贴配对文本", "pairing-text"))
                                .child(ui::primary_button(
                                    Icon::Link,
                                    "配对",
                                    move || {
                                        busy.get()
                                            || pairing_text.with(|text| text.trim().is_empty())
                                    },
                                    move || pair(pairing_text.get_untracked()),
                                ))
                        },
                    )
                    .otherwise(move || {
                        ui::primary_button(Icon::Scan, "扫码配对", move || busy.get(), scan_code)
                    }),
                )
                .child(when(
                    move || failure.with(Option::is_some),
                    move || {
                        text(move || failure.get().unwrap_or_default())
                            .text_size(px(14.0))
                            .text_center()
                            .text_color(move || theme().destructive)
                    },
                ))
                .child(
                    view().items_center().child(
                        ui::text_button(
                            move || {
                                if pasting.get() {
                                    "改用扫码"
                                } else {
                                    "改用粘贴"
                                }
                                .to_owned()
                            },
                            ui::mint,
                            move || {
                                failure.set(None);
                                pasting.update(|pasting| *pasting = !*pasting);
                            },
                        )
                        .test_id("pairing-paste"),
                    ),
                )
                .child(ui::hint(note).text_center()),
        )
}
