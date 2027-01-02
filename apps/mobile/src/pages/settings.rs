//! 设置：已配对的 Mac，以及更换 Mac。

use nsh_base::{button, nav_page, theme};
use nsh_core::{element::NavPage, prelude::*};

use crate::{
    nav::{self, Route},
    platform, state,
    ui::{self, Icon},
};

/// 分组卡片上面的标题。
fn group_title(title: &'static str) -> impl IntoElement {
    view().px_1().pt(px(20.0)).pb_2().child(ui::section(title))
}

/// 卡片里的一行入口：文字，右边一个箭头。
fn entry(
    label: &'static str,
    test_id: &'static str,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .test_id(test_id)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .gap_3()
        .px_4()
        .min_h(px(52.0))
        .active(|style| style.bg(move || theme().accent))
        .child(
            view().flex_1().child(
                text(label)
                    .text_size(px(16.0))
                    .text_color(move || theme().foreground),
            ),
        )
        .child(ui::glyph(Icon::Right, 16.0, || {
            theme().muted_foreground.opacity(0.6)
        }))
}

/// Android 上的“后台接收”：开关，加两个系统设置页的入口。
#[cfg(target_os = "android")]
fn background_section() -> impl IntoElement {
    use crate::android::{SystemPage, open_system_page};

    view()
        .child(group_title("后台接收"))
        .child(
            ui::card()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap_3()
                        .px_4()
                        .py_3()
                        .child(
                            view()
                                .flex_1()
                                .gap_1()
                                .child(
                                    text(move || {
                                        if state::receive_in_background() {
                                            "已开启后台接收"
                                        } else {
                                            "未开启后台接收"
                                        }
                                        .to_owned()
                                    })
                                    .test_id("receive-state")
                                    .text_size(px(16.0))
                                    .text_color(move || theme().foreground),
                                )
                                .child(ui::hint(
                                    "开启后，应用退到后台也能收到待确认提醒。通知栏会一直显示一条通知，也会更耗电。",
                                )),
                        )
                        .child(
                            button()
                                .test_id("toggle-receive")
                                .on_press(|| {
                                    state::toggle_receive_in_background();
                                    // 后台接收靠通知带出角标；之前没授权的话趁现在在前台再问一次。
                                    spawn(crate::badge::ask_permission());
                                })
                                .px_4()
                                .min_h(px(ui::TOUCH))
                                .justify_center()
                                .rounded(px(ui::RADIUS_KEY))
                                .border_1()
                                .border_color(ui::mint)
                                .bg(move || {
                                    if state::receive_in_background() {
                                        theme().card
                                    } else {
                                        theme().primary
                                    }
                                })
                                .active(|style| style.opacity(0.6))
                                .child(
                                    text(move || {
                                        if state::receive_in_background() {
                                            "关闭"
                                        } else {
                                            "开启"
                                        }
                                        .to_owned()
                                    })
                                    .text_size(px(15.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(move || {
                                        if state::receive_in_background() {
                                            ui::mint()
                                        } else {
                                            theme().primary_foreground
                                        }
                                    }),
                                ),
                        ),
                )
                .child(ui::divider())
                .child(entry("允许后台运行", "open-battery", || {
                    open_system_page(SystemPage::Battery);
                }))
                .child(ui::divider())
                .child(entry("图标角标设置", "open-notifications", || {
                    open_system_page(SystemPage::Notifications);
                })),
        )
        .child(
            view()
                .px_1()
                .pt_2()
                .child(ui::hint("图标上没有数字时，请在系统页面里打开“桌面角标”。")),
        )
}

pub(crate) fn settings() -> NavPage {
    let content = view()
        .px_4()
        .pb_safe_area_plus(px(16.0))
        .child(group_title("Mac 连接"))
        .child(
            ui::card()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap_3()
                        .px_4()
                        .py_3()
                        .child(ui::glyph(Icon::Laptop, 24.0, ui::mint))
                        .child(
                            view()
                                .flex_1()
                                .gap(px(2.0))
                                .child(
                                    text(move || {
                                        state::mac_name().unwrap_or_else(|| "尚未配对".to_owned())
                                    })
                                    .number_of_lines(1)
                                    .text_size(px(16.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(move || theme().foreground),
                                )
                                .child(
                                    text(move || ui::link_text(state::link(), state::via()))
                                        .text_size(px(13.0))
                                        .text_color(|| ui::link_color(state::link())),
                                ),
                        ),
                )
                // 网页版只能连提供网页的这台 Mac。
                .child(when(
                    || !platform::WEB,
                    || {
                        view()
                            .child(ui::divider())
                            .child(entry("更换 Mac", "change-mac", || {
                                nav::push(Route::ChangeMac)
                            }))
                    },
                )),
        );
    let content = content.child(platform::alert_settings());
    // 使用说明讲的是手机应用的两种用法，网页版没有麦克风。
    let content = content.child(when(
        || !platform::WEB,
        || {
            view()
                .child(group_title("帮助"))
                .child(ui::card().child(entry("使用说明", "open-guide", || {
                    nav::push(Route::Guide)
                })))
        },
    ));
    #[cfg(target_os = "android")]
    let content = content.child(background_section());
    nav_page()
        .title("设置")
        .header(ui::header("设置"))
        .header_style_with(ui::header_colors)
        .header_shadow_visible(false)
        .child(
            view()
                .flex_1()
                .bg(move || theme().background)
                .px_safe_area()
                .child(scroll().flex_1().child(content)),
        )
}
