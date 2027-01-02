//! 麦克风模式：手机在电脑旁时当 Mac 的麦克风。按住说话，声音送到 Mac 的虚拟麦克风“轻码”，
//! 开始和结束时由 Mac 发出说话快捷键。时序在 `ch-client` 的状态机里，这里只显示状态、转交手势。

use ch_client::{Link, MicPhase, Preset};
use ch_proto::MicKey;
use nsh_base::{button, theme};
use nsh_core::prelude::*;
use nsh_core::{AccessibilityActionDef, TouchEvent, TouchPhase};

use crate::{
    capture, state,
    ui::{self, Icon},
};

/// 横屏时左右两栏各让出这么宽，左边的滚动条不贴着右边的按钮。
const GUTTER: f32 = 8.0;

/// 电平表的格数。
const METER_SEGMENTS: usize = 16;

fn phase() -> MicPhase {
    state::mic().phase
}

/// 状态行的文案。
fn status_text() -> &'static str {
    match phase() {
        MicPhase::Standby if state::link() != Link::Online => "等待 Mac 上线",
        MicPhase::Standby if state::mic_supported() == Some(false) => {
            "Mac 端版本过旧，请先更新 Mac 上的轻码"
        }
        MicPhase::Standby if state::mic().demand => "正在收音",
        MicPhase::Standby => "麦克风待命",
        MicPhase::Starting => "正在通知 Mac…",
        MicPhase::Talking => "正在收音",
        MicPhase::Ending => "正在结束收音…",
    }
}

/// 是不是正在采集声音。等 Mac 应答时开头已经在采，松开以后尾音还在传，都算；
/// 待命时要看持续收音里 Mac 上有没有应用在读取。
fn captures(phase: MicPhase, demand: bool) -> bool {
    match phase {
        MicPhase::Starting | MicPhase::Talking | MicPhase::Ending => true,
        MicPhase::Standby => demand,
    }
}

fn capturing() -> bool {
    let demand = state::link() == Link::Online && state::mic().demand;
    captures(phase(), demand)
}

/// 状态下面的说明：现在有没有收音、为什么，以及怎样开始或停止。
fn explain(phase: MicPhase, continuous: bool, demand: bool) -> &'static str {
    match phase {
        MicPhase::Standby if demand => {
            "Mac 上有应用正在读取“轻码”，所以一直在收音。切到“按住说话”就会停止。"
        }
        MicPhase::Standby if continuous => {
            "现在没有收音。点说话按钮，或在 Mac 上按说话快捷键开始。"
        }
        MicPhase::Standby => "按住说话按钮，松手结束。",
        MicPhase::Starting => "已经在收音，等 Mac 准备好就一起传过去。",
        MicPhase::Talking if continuous => {
            "声音正在传到 Mac。停止说话后，如果还有应用在读取“轻码”，会继续收音。"
        }
        MicPhase::Talking => "声音正在传到 Mac，松手结束。",
        MicPhase::Ending => "最后一段声音还在传到 Mac，播完就结束。",
    }
}

fn detail_text() -> &'static str {
    if phase() == MicPhase::Standby && !reachable() {
        return "现在没有收音。";
    }
    let mic = state::mic();
    explain(mic.phase, mic.continuous, mic.demand)
}

/// 输入电平：一排小格，亮起的格数随电平变。
fn meter() -> impl IntoElement {
    let mut row = view().flex_row().gap(px(3.0));
    for index in 0..METER_SEGMENTS {
        row = row.child(view().flex_1().h(px(10.0)).rounded(px(3.0)).bg(move || {
            let lit = (state::mic().level * METER_SEGMENTS as f32).round() as usize;
            if index < lit {
                ui::mint()
            } else {
                theme().secondary
            }
        }));
    }
    row
}

fn preset(label: &'static str, test_id: &'static str, value: Preset) -> impl IntoElement {
    ui::segment(
        label,
        test_id,
        move || state::mic().preset == value,
        move || state::mic_set_preset(value),
    )
}

/// 快捷操作里的一个键：发到 Mac 的焦点窗口。等 Mac 应答时停用，免得尾音还没播完就把回车发出去。
fn quick_key(
    label: &'static str,
    test_id: &'static str,
    key: MicKey,
    busy: Signal<bool>,
    failure: Signal<Option<String>>,
) -> impl IntoElement {
    let ready = move || {
        !busy.get()
            && state::link() == Link::Online
            && state::mic_supported() == Some(true)
            && state::input_allowed()
            && matches!(phase(), MicPhase::Standby | MicPhase::Talking)
    };
    button()
        .test_id(test_id)
        .disabled(move || !ready())
        .on_press(move || {
            busy.set(true);
            state::mic_key(key, move |result| {
                busy.set(false);
                failure.set(result.err());
            });
        })
        .flex_1()
        .items_center()
        .justify_center()
        .min_h(px(ui::TOUCH))
        .rounded(px(ui::RADIUS_KEY))
        .bg(move || theme().card)
        .border_1()
        .border_color(move || theme().border)
        .active(|style| style.bg(move || theme().accent))
        .disabled_style(|style| style.opacity(0.4))
        .child(
            text(label)
                .text_size(px(16.0))
                .font_weight(FontWeight::BOLD)
                .text_color(move || theme().foreground),
        )
}

/// 需要麦克风的操作：还没问过权限时先让系统去问，用户答复之后要重新操作一次。
fn with_permission(action: impl Fn()) {
    if capture::permission_undecided() {
        capture::request_permission();
    } else {
        action();
    }
}

/// 说话按钮此刻能不能用。
fn reachable() -> bool {
    state::link() == Link::Online && state::mic_supported() == Some(true)
}

/// 持续收音的大按钮：点一次开始，再点一次停止。在 Mac 键盘上按说话快捷键也会让它变。
fn toggle_button() -> impl IntoElement {
    let label = || match phase() {
        MicPhase::Standby => "点击开始说话",
        MicPhase::Starting => "正在通知 Mac…",
        MicPhase::Talking => "点击停止说话",
        MicPhase::Ending => "正在结束收音…",
    };
    button()
        .test_id("talk-toggle")
        .disabled(|| !reachable() || !state::mic().ready)
        .on_press(state::mic_toggle)
        .flex_row()
        .items_center()
        .justify_center()
        .gap_2()
        .min_h(px(72.0))
        .style_when(ui::landscape, |style| style.flex_1())
        .rounded(px(ui::RADIUS_LARGE))
        .bg(move || {
            if phase() == MicPhase::Talking {
                ui::pressed()
            } else {
                theme().primary
            }
        })
        .active(|style| style.bg(ui::pressed))
        .disabled_style(|style| style.opacity(0.4))
        .child(ui::glyph(Icon::Mic, 24.0, || theme().primary_foreground))
        .child(
            text(label)
                .text_size(px(19.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().primary_foreground),
        )
}

/// 按住说话的大按钮：手指落下开始，抬起或被系统打断时结束。
fn talk_button() -> impl IntoElement {
    let label = || match phase() {
        MicPhase::Standby => "按住说话",
        MicPhase::Starting => "正在通知 Mac…",
        MicPhase::Talking => "松开结束",
        MicPhase::Ending => "正在结束收音…",
    };
    let held = || matches!(phase(), MicPhase::Starting | MicPhase::Talking);
    view()
        .test_id("talk")
        // 读屏打开时手势归系统，按不住：改成激活一次开始，再激活一次结束。
        .accessible(true)
        .role(AccessibilityRole::Button)
        .label(move || {
            if held() {
                "结束说话"
            } else {
                "开始说话"
            }
            .to_owned()
        })
        .accessibility_actions(vec![AccessibilityActionDef {
            name: "activate".into(),
            label: None,
        }])
        .on_accessibility_action(move |action: &str| {
            if action != "activate" {
                return;
            }
            if held() {
                state::mic_release();
            } else {
                with_permission(state::mic_press);
            }
        })
        .on_touch(|event: &TouchEvent| match event.phase {
            TouchPhase::Start => with_permission(state::mic_press),
            TouchPhase::End | TouchPhase::Cancel => state::mic_release(),
            TouchPhase::Move => {}
        })
        .flex_row()
        .items_center()
        .justify_center()
        .gap_2()
        .min_h(px(72.0))
        .style_when(ui::landscape, |style| style.flex_1())
        .rounded(px(ui::RADIUS_LARGE))
        .bg(move || {
            if held() {
                ui::pressed()
            } else {
                theme().primary
            }
        })
        .opacity(move || if reachable() { 1.0_f32 } else { 0.4 })
        .child(ui::glyph(Icon::Mic, 24.0, || theme().primary_foreground))
        .child(
            text(label)
                .text_size(px(19.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().primary_foreground),
        )
}

/// 麦克风模式的内容，放在首页的模式切换下面。
pub(crate) fn content() -> impl IntoElement {
    let busy = signal(false);
    let failure = signal(None::<String>);
    let notice = move || state::mic().notice.or_else(|| failure.get());
    view()
        .flex_1()
        // 横屏时上下两部分改成左右并排：左边看状态、改设置，右边按键和说话。
        .style_when(ui::landscape, |style| style.flex_row())
        .child(
            scroll().flex_1().child(
                view()
                    .px_4()
                    .pt_2()
                    .pb_4()
                    .style_when(ui::landscape, |style| {
                        style.pb_safe_area_plus(px(16.0)).pr(px(GUTTER))
                    })
                    .gap_3()
                    .child(
                        ui::card().child(
                            view()
                                .p_4()
                                .gap_3()
                                .child(
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap_2()
                                        .child(ui::live_glyph(
                                            || {
                                                if capturing() {
                                                    Icon::Listening
                                                } else {
                                                    Icon::Mic
                                                }
                                            },
                                            22.0,
                                            || {
                                                if capturing() {
                                                    ui::mint()
                                                } else {
                                                    theme().muted_foreground
                                                }
                                            },
                                        ))
                                        .child(
                                            view().flex_1().child(
                                                text(status_text)
                                                    .test_id("mic-status")
                                                    .text_size(px(17.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(move || theme().foreground),
                                            ),
                                        ),
                                )
                                .child(ui::hint(detail_text).test_id("mic-detail"))
                                .child(
                                    view()
                                        .gap_2()
                                        .child(ui::hint("输入电平"))
                                        .child(meter()),
                                )
                                .child(when(
                                    move || notice().is_some(),
                                    move || {
                                        text(move || notice().unwrap_or_default())
                                            .test_id("mic-notice")
                                            .text_size(px(14.0))
                                            .line_height(px(20.0))
                                            .text_color(move || theme().destructive)
                                    },
                                )),
                        ),
                    )
                    .child(view().pt_1().child(ui::section("收音模式")))
                    .child(
                        ui::segments()
                            .child(ui::segment(
                                "按住说话",
                                "mic-hold",
                                || !state::mic().continuous,
                                || state::mic_set_continuous(false),
                            ))
                            .child(ui::segment(
                                "持续收音",
                                "mic-continuous",
                                || state::mic().continuous,
                                move || {
                                    with_permission(|| {
                                        // 没有权限就不进去：Mac 键盘上一按快捷键，会白白开关一次听写。
                                        let denied = capture::permission_denied();
                                        failure.set(denied.then(|| {
                                            "没有麦克风权限，请在系统设置中允许访问。".to_owned()
                                        }));
                                        if !denied {
                                            state::mic_set_continuous(true);
                                        }
                                    });
                                },
                            )),
                    )
                    .child(when(
                        || state::mic().continuous,
                        || {
                            ui::hint(
                                "持续收音仅在 App 前台运行，会保持屏幕常亮，并增加耗电量。",
                            )
                        },
                    ))
                    .child(view().pt_1().child(ui::section("声音处理")))
                    .child(
                        ui::segments()
                            .child(preset("原声", "preset-raw", Preset::Raw))
                            .child(preset("轻柔", "preset-gentle", Preset::Gentle))
                            .child(preset("标准", "preset-standard", Preset::Standard))
                            .child(preset("强力", "preset-strong", Preset::Strong))
                            .child(preset("自动", "preset-automatic", Preset::Automatic)),
                    )
                    .child(ui::hint(
                        "在 Mac 要使用的应用中，将输入设备选为“轻码”。说话快捷键在 Mac 上的轻码里设置。",
                    )),
            ),
        )
        // 说话按钮固定在底部，始终可见；快捷操作在它上面。
        .child(
            view()
                .px_4()
                .pt_2()
                .pb_safe_area_plus(px(12.0))
                .gap_3()
                .style_when(ui::landscape, |style| style.flex_1().pl(px(GUTTER)))
                .child(
                    view()
                        .gap_2()
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .child(view().flex_1().child(ui::hint("快捷操作")))
                                .child(ui::glyph(Icon::Laptop, 16.0, || theme().muted_foreground))
                                .child(ui::hint("发往 Mac 当前窗口")),
                        )
                        .child(
                            view()
                                .flex_row()
                                .gap(px(6.0))
                                .child(quick_key("回车", "mic-key-return", MicKey::Return, busy, failure))
                                .child(quick_key(
                                    "换行",
                                    "mic-key-newline",
                                    MicKey::ShiftReturn,
                                    busy,
                                    failure,
                                ))
                                .child(quick_key(
                                    "退格",
                                    "mic-key-backspace",
                                    MicKey::Backspace,
                                    busy,
                                    failure,
                                )),
                        )
                        .child(
                            view()
                                .flex_row()
                                .gap(px(6.0))
                                .child(quick_key("1", "mic-key-1", MicKey::Digit1, busy, failure))
                                .child(quick_key("2", "mic-key-2", MicKey::Digit2, busy, failure))
                                .child(quick_key("3", "mic-key-3", MicKey::Digit3, busy, failure))
                                .child(quick_key("4", "mic-key-4", MicKey::Digit4, busy, failure))
                                .child(quick_key("5", "mic-key-5", MicKey::Digit5, busy, failure)),
                        ),
                )
                .child(when(|| state::mic().continuous, toggle_button).otherwise(talk_button)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capturing_for_a_mac_app_says_why_and_how_to_stop() {
        let text = explain(MicPhase::Standby, true, true);
        assert!(text.contains("Mac 上有应用正在读取“轻码”"));
        assert!(text.contains("切到“按住说话”就会停止"));
    }

    /// 等 Mac 应答时开头已经在采，松开以后尾音还在传：这两段都要显示成正在收音。
    #[test]
    fn the_start_and_the_tail_count_as_capturing() {
        for phase in [MicPhase::Starting, MicPhase::Talking, MicPhase::Ending] {
            assert!(captures(phase, false));
        }
        assert!(captures(MicPhase::Standby, true));
        assert!(!captures(MicPhase::Standby, false));

        assert!(explain(MicPhase::Starting, false, false).starts_with("已经在收音"));
        assert!(explain(MicPhase::Ending, false, false).contains("还在传"));
    }

    #[test]
    fn waiting_in_continuous_mode_says_nothing_is_captured() {
        assert!(explain(MicPhase::Standby, true, false).starts_with("现在没有收音。"));
    }

    #[test]
    fn talking_says_how_to_end_in_each_mode() {
        assert!(explain(MicPhase::Talking, false, false).contains("松手结束"));
        // 持续收音里停止说话不等于停止收音。
        assert!(explain(MicPhase::Talking, true, true).contains("会继续收音"));
    }
}
