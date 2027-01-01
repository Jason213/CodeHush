//! “麦克风”这一页：驱动和权限好了没有、说话快捷键、谁在用。
//!
//! 手机在麦克风模式下把声音送到这台 Mac 的虚拟麦克风“轻码”，并在开始和结束说话时发出说话快捷键。

use std::time::Duration;

use ch_host::TalkShortcut;
use ch_macos::record::Step;
use ch_macos::shortcut::WatchError;
use nsh_base::{button, theme};
use nsh_core::{platform::Lifecycle, prelude::*};

use crate::{
    mic, shortcut, state,
    ui::{
        RADIUS_CONTROL, body, card, column, divider, failure_line, hint, label, mint,
        primary_button, quiet_button, row, status, todo,
    },
};

/// 麦克风要用到的两样东西好了没有。
#[derive(Clone, Copy)]
pub(crate) struct Readiness {
    /// 虚拟麦克风的驱动装好了。
    driver: Signal<bool>,
    /// 得到了辅助功能权限。
    trusted: Signal<bool>,
}

impl Readiness {
    /// 开始留意。驱动和权限都可能在窗口开着的时候变(装驱动、去系统设置里授权)，隔几秒看一次。
    pub(crate) fn watch() -> Self {
        let driver = signal(mic::driver_ready());
        let trusted = signal(mic::accessibility_ready());
        set_interval(Duration::from_secs(3), move || {
            let (now_driver, now_trusted) = (mic::driver_ready(), mic::accessibility_ready());
            if driver.get_untracked() != now_driver {
                driver.set(now_driver);
            }
            if trusted.get_untracked() != now_trusted {
                trusted.set(now_trusted);
            }
        });
        Self { driver, trusted }
    }

    /// 都好了，不用再做什么。
    pub(crate) fn complete(self) -> bool {
        self.driver.get() && self.trusted.get()
    }
}

/// 正在用麦克风的手机的名称。
fn holder() -> Option<String> {
    let host = state::host()?;
    let holder = host.mic_holder?.device_id;
    host.devices
        .into_iter()
        .find(|device| device.device_id == holder)
        .map(|device| device.name)
}

/// 说话快捷键：点按键框后按下要用的键就录好了，另外可以直接恢复右⌘或选“不发送”。
fn shortcut_row(failure: Signal<Option<String>>) -> impl IntoElement {
    let current = || state::host().and_then(|host| host.settings.talk_shortcut);
    let choose =
        move |shortcut: Option<TalkShortcut>| failure.set(state::set_talk_shortcut(shortcut).err());
    let recording = signal(false);
    // 录制中已经按下、还没全部松开的键。
    let pressed = signal(None::<TalkShortcut>);
    let listening = stored(None::<Box<dyn Send>>);
    let stop = move || {
        listening.replace(None);
        pressed.set(None);
        recording.set(false);
    };
    let start = move || {
        let (sender, mut steps) = tokio::sync::mpsc::unbounded_channel();
        let started = mic::record_shortcut(move |step| {
            let _ = sender.send(step);
        });
        match started {
            Ok(handle) => {
                listening.replace(Some(handle));
                recording.set(true);
                failure.set(None);
                spawn(async move {
                    while let Some(step) = steps.recv().await {
                        match step {
                            Step::Pressed(combo) => pressed.set(Some(shortcut::from_combo(combo))),
                            Step::Recorded(combo) => choose(Some(shortcut::from_combo(combo))),
                            Step::Cancelled => {}
                        }
                    }
                    // 录完、取消或被停下之后，监听线程不再持有发送端。
                    stop();
                });
            }
            Err(WatchError::NeedsAccessibility) => {
                mic::ask_for_accessibility();
                failure.set(Some("允许辅助功能权限后才能录制快捷键".to_owned()));
            }
            Err(WatchError::Failed) => failure.set(Some("无法开始录制，请重试".to_owned())),
        }
    };
    // 录制期间键盘都被拦着：切到别的应用就放弃录制，把键盘还给用户。界面由上面的任务恢复。
    effect(move || {
        if lifecycle() != Lifecycle::Active {
            listening.replace(None);
        }
    });
    let record = button()
        .test_id("shortcut-record")
        .selected(move || recording.get())
        .on_press(move || {
            if recording.get_untracked() {
                stop();
            } else {
                start();
            }
        })
        .px(px(12.0))
        .min_w(px(120.0))
        .min_h(px(32.0))
        .items_center()
        .justify_center()
        .rounded(px(RADIUS_CONTROL))
        .border_1()
        .border_color(move || {
            if recording.get() {
                mint()
            } else {
                theme().border
            }
        })
        .bg(move || theme().secondary)
        .hover(|style| style.bg(move || theme().accent))
        .active(|style| style.bg(move || theme().accent))
        .child(
            text(move || match (recording.get(), pressed.get()) {
                (false, _) => shortcut::name(current()),
                (true, None) => "按下快捷键…".to_owned(),
                (true, held) => shortcut::name(held),
            })
            .text_size(px(13.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(move || {
                if recording.get() {
                    mint()
                } else {
                    theme().foreground
                }
            }),
        );
    let changeable = move || !recording.get();
    row(
        label("说话快捷键").child(hint(move || {
            SharedString::from(if recording.get() {
                "按下要用的键，按 Esc 取消。"
            } else {
                "和听写软件里设成一样的。点右边再按键，就能换。"
            })
        })),
        view()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(when(
                move || changeable() && current() != Some(TalkShortcut::RIGHT_COMMAND),
                move || {
                    quiet_button(
                        "shortcut-default",
                        None,
                        || "恢复右⌘".to_owned(),
                        move || {
                            choose(Some(TalkShortcut::RIGHT_COMMAND));
                        },
                    )
                },
            ))
            .child(when(
                move || changeable() && current().is_some(),
                move || {
                    quiet_button(
                        "shortcut-none",
                        None,
                        || "不发送".to_owned(),
                        move || {
                            choose(None);
                        },
                    )
                },
            ))
            .child(record),
    )
}

/// 整页内容。
pub(crate) fn page(ready: Readiness) -> impl IntoElement {
    let failure = signal(None::<String>);
    column()
        .child(when(
            move || !ready.driver.get(),
            || {
                todo(
                    "driver-missing",
                    "没有找到虚拟麦克风的驱动",
                    "重新运行一次轻码的安装包，就会装上。",
                    None,
                )
            },
        ))
        .child(when(
            move || !ready.trusted.get(),
            || {
                todo(
                    "accessibility-missing",
                    "需要允许“辅助功能”",
                    "发出说话快捷键、回车和退格要用到。",
                    Some(primary_button(
                        "ask-accessibility",
                        None,
                        || "去系统设置允许".to_owned(),
                        mic::ask_for_accessibility,
                    )),
                )
            },
        ))
        .child(
            card()
                .child(shortcut_row(failure))
                .child(divider())
                .child(when(
                    move || ready.driver.get(),
                    || {
                        view()
                            .child(row(
                                view().flex_1().child(body("虚拟麦克风")),
                                status("mic-driver", || true, || "已就绪".to_owned()),
                            ))
                            .child(divider())
                    },
                ))
                .child(row(
                    view().flex_1().child(body("正在使用的手机")),
                    status(
                        "mic-holder",
                        || holder().is_some(),
                        || holder().unwrap_or_else(|| "没有".to_owned()),
                    ),
                )),
        )
        .child(failure_line(failure))
        .child(
            view()
                .px(px(4.0))
                .child(hint("在听写软件里把输入设备选为“轻码”。")),
        )
}
