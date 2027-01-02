//! 会话页最下面的输入区：输入框、浮在框里的两个按钮、发送按钮，以及写长内容时的全屏编辑。

use ch_client::typing::{Edit, edit};
use ch_proto::Key;
use nsh_base::{button, dialog, input, theme};
use nsh_core::{
    SubmitBehavior,
    element::{Composition, Dialog, Input, LinkedSignal},
    prelude::*,
};

use crate::ui::{self, Icon};

/// 输入框里一行文字的高度。
const LINE: f32 = 22.0;
/// 输入框最多露出这么多行，再长就在框里滚动。
const LINES: f32 = 5.0;
/// 横屏时最多露出这么多行。
const LINES_IN_LANDSCAPE: f32 = 3.0;
/// 横屏又弹出键盘时只露这么多行：键盘上面一共只有一百多点高，还要看得到正在答复的内容。
const LINES_OVER_KEYBOARD: f32 = 2.0;
/// 输入框文字上下的留白：只有一行时，连同边框正好是一个按钮的高度。
const PADDING: f32 = (ui::TOUCH - LINE - 2.0) / 2.0;
/// 写到第三行才有“全屏编辑”：只有两行时，为了放下上下两个按钮要把框撑高一大截。
const TALL: f32 = LINE * 2.5;
/// 发送按钮看上去的大小，按得到的范围照样够大。
const SUBMIT: f32 = 36.0;
/// 发送按钮四周让出来的地方：只有一行时和输入框上下居中。
const SUBMIT_MARGIN: f32 = (ui::TOUCH - SUBMIT) / 2.0;
/// 全屏编辑里一行文字的高度，比输入框里松一些。
const FULL_LINE: f32 = 25.0;

/// 会话页的输入框：写着什么，光标在哪里。
#[derive(Clone, Copy)]
pub(super) struct Field {
    /// 还没发出去的文字，输入框和全屏编辑写的是同一份。
    pub(super) draft: Signal<String>,
    element: ElementRef,
    /// 光标或选中的一段，按 UTF-16 数；还没放过光标时为空。
    caret: Signal<Option<Selection>>,
    /// 光标正在输入框里。
    focused: Signal<bool>,
    /// 有拼音还没选定：这时快捷键不改文字，交给输入法处理。手机会把没选定的也报进 `draft`。
    composing: Signal<bool>,
}

impl Field {
    /// 写 `draft` 的输入框。
    pub(super) fn new(draft: Signal<String>) -> Self {
        Self {
            draft,
            element: element_ref(),
            caret: signal(None),
            focused: signal(false),
            composing: signal(false),
        }
    }

    /// 点了会话的画面：光标离开输入框，快捷键盘的按键又发给会话。
    pub(super) fn leave(self) {
        self.element.blur();
    }

    /// 光标在输入框里时，用快捷键盘的一个键改里面的文字。返回用上了没有，没用上的键应当发给会话。
    pub(super) fn press(self, key: Key) -> bool {
        if !self.focused.get_untracked() {
            return false;
        }
        let change = self.draft.with_untracked(|draft| {
            let end = draft.encode_utf16().count() as u32;
            let caret = self.caret.get_untracked();
            let at = caret.unwrap_or(Selection { start: end, end });
            edit(draft, at.start, at.end, key)
        });
        let Some(change) = change else { return false };
        // 拼音还没选定时，光标的位置对不上 `draft`：先让字落下来，这一下只写入，不删也不挪。
        let composing = self.composing.get_untracked();
        self.element.commit_composition();
        match change {
            Edit::Insert(text) => self.element.insert_text(text),
            Edit::Delete(start, end) if !composing && start != end => {
                self.element.set_selection(start, end);
                self.element.insert_text("");
            }
            Edit::Move(at) if !composing => self.element.set_selection(at, at),
            _ => {}
        }
        true
    }
}

/// 会话页的输入区。
///
/// - `field`：输入框。
/// - `keys_shown`：上面那排快捷键是不是展开着。
/// - `enters`：发送按钮这时是不是“回车”。
/// - `closed`：会话已经关闭。全屏编辑这时收起，露出会话页上的说明。
/// - `blocked`：现在不能发送。
/// - `enter`：按钮是“回车”时点它做什么。
/// - `submit`：发送 `draft`。
pub(super) fn composer(
    field: Field,
    keys_shown: LinkedSignal<bool>,
    enters: Memo<bool>,
    closed: Signal<bool>,
    blocked: impl Fn() -> bool + Copy + 'static,
    enter: impl Fn() + 'static,
    submit: impl Fn() + Clone + 'static,
) -> impl IntoElement {
    let Field {
        draft,
        element,
        caret,
        focused,
        composing,
    } = field;
    let written = signal(px(0.0));
    let tall = computed(move || {
        draft.with(|draft| !draft.is_empty()) && written.get() > px(TALL * font_scale())
    });
    let full = signal(false);
    let (on_return, from_full) = (submit.clone(), submit.clone());

    view()
        .flex_row()
        .items_end()
        .gap_1()
        .pl_4()
        .pr(px(12.0))
        .pt_2()
        .pb(move || px(8.0) + below())
        .child(
            view()
                .test_id("composer")
                .flex_1()
                .child(
                    text_box(draft)
                        .test_id("draft")
                        .element_ref(&element)
                        .on_selection_change(move |at: &Selection| caret.set(Some(*at)))
                        .on_focus(move || focused.set(true))
                        .on_blur(move || focused.set(false))
                        .on_composition_change(move |now: &Composition| {
                            composing.set(now.composing)
                        })
                        .on_content_size_change(move |size: &Size<Points>| written.set(size.height))
                        // 键盘上的回车键仍然是发送；粘贴或语音输入带来的换行留在文字里。
                        .submit_behavior(SubmitBehavior::BlurAndSubmit)
                        .return_key_type(ReturnKeyType::Send)
                        .on_submit(move |_: &str| on_return())
                        .pl(px(14.0))
                        // 右边留给浮着的按钮，文字不伸到它们下面。横屏时两个按钮并排，不把框撑高。
                        .pr(move || {
                            let side_by_side = tall.get() && ui::landscape();
                            px(ui::TOUCH * if side_by_side { 2.0 } else { 1.0 })
                        })
                        .py(px(PADDING))
                        .line_height(px(LINE))
                        // 有上下两个按钮时至少放得下它们，不叠在一起。
                        .min_h(move || {
                            let stacked = tall.get() && !ui::landscape();
                            px(ui::TOUCH * if stacked { 2.0 } else { 1.0 })
                        })
                        .max_h(move || {
                            let lines = match ui::landscape() {
                                false => LINES,
                                true if keyboard_height() > px(0.0) => LINES_OVER_KEYBOARD,
                                true => LINES_IN_LANDSCAPE,
                            };
                            px(LINE * lines + PADDING * 2.0 + 2.0)
                        })
                        .bg(move || theme().card)
                        .border_1()
                        // 光标在里面时描一圈，快捷键改的就是这里的文字。
                        .border_color(move || {
                            if focused.get() {
                                theme().ring
                            } else {
                                theme().border
                            }
                        })
                        .rounded(px(ui::RADIUS_CARD)),
                )
                .child(when(
                    move || tall.get(),
                    move || {
                        floating(
                            Icon::Expand,
                            18.0,
                            || false,
                            move || {
                                // 拼音还没选定的字先落下来，不然带不过去。
                                element.commit_composition();
                                full.set(true);
                            },
                        )
                        .test_id("expand-draft")
                        .accessibility_label("全屏编辑")
                        .style_with(|style| {
                            if ui::landscape() {
                                style.bottom_0().right(px(ui::TOUCH))
                            } else {
                                style.top_0()
                            }
                        })
                    },
                ))
                .child(
                    floating(
                        Icon::Keyboard,
                        22.0,
                        move || keys_shown.get(),
                        move || keys_shown.update(|shown| *shown = !*shown),
                    )
                    .test_id("toggle-keys")
                    .accessibility_label(move || {
                        Some(SharedString::from(if keys_shown.get() {
                            "收起快捷键"
                        } else {
                            "展开快捷键"
                        }))
                    })
                    .bottom_0(),
                ),
        )
        .child(
            button()
                .test_id("submit")
                .accessibility_label(move || {
                    Some(SharedString::from(if enters.get() {
                        "回车"
                    } else {
                        "发送"
                    }))
                })
                .disabled(blocked)
                .on_press(move || {
                    if enters.get_untracked() {
                        enter();
                    } else {
                        submit();
                    }
                })
                .w(px(SUBMIT))
                .h(px(SUBMIT))
                .m(px(SUBMIT_MARGIN))
                .hit_slop(EdgeInsets::all(px(SUBMIT_MARGIN)))
                .items_center()
                .justify_center()
                .rounded(px(SUBMIT / 2.0))
                .bg(move || theme().primary)
                .active(|style| style.bg(ui::pressed))
                .disabled_style(|style| style.opacity(0.4))
                .child(ui::live_glyph(
                    move || {
                        if enters.get() {
                            Icon::Return
                        } else {
                            Icon::Send
                        }
                    },
                    18.0,
                    || theme().primary_foreground,
                )),
        )
        .child(when(
            move || full.get() && !closed.get(),
            move || {
                let close = move |at: Option<u32>| {
                    full.set(false);
                    if let Some(at) = at {
                        element.set_selection(at, at);
                    }
                };
                full_editor(
                    draft,
                    // 展开时把光标带过去，收起时带回来。
                    caret.get_untracked().map(|at| at.end),
                    enters,
                    blocked,
                    close,
                    from_full.clone(),
                )
            },
        ))
}

/// 屏幕最下面要让出来的高度。键盘弹出时它已经盖住那里，不再多留。
pub(super) fn below() -> Points {
    if keyboard_height() > px(0.0) {
        px(0.0)
    } else {
        safe_area().bottom
    }
}

/// 写 `draft` 的多行输入框，大小和边框由调用方决定。
fn text_box(draft: Signal<String>) -> Input {
    input()
        .value(move || draft.get())
        .on_change(move |text: &str| draft.set(text.to_owned()))
        .multiline(true)
        .placeholder("输入或用语音输入法")
        .placeholder_color(ui::placeholder)
        .text_size(px(16.0))
        .text_color(move || theme().foreground)
}

/// 浮在输入框右边的按钮，没有自己的底色。`on` 为真时图标用强调色。
fn floating(
    icon: Icon,
    size: f32,
    on: impl Fn() -> bool + 'static,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    button()
        .on_press(on_press)
        .absolute()
        .right_0()
        .w(px(ui::TOUCH))
        .h(px(ui::TOUCH))
        .items_center()
        .justify_center()
        .active(|style| style.opacity(0.5))
        .child(ui::glyph(icon, size, move || {
            if on() {
                ui::mint()
            } else {
                theme().muted_foreground
            }
        }))
}

/// 全屏编辑：整个屏幕都是输入框，上面一行是“收起”和“发送”。这里的回车键是换行。
///
/// - `caret`：打开时光标放在第几个字(UTF-16)，为空时放在最后。
/// - `enters`：会话页上的按钮这时是“回车”，发的不是这里写的内容，所以不能发送，先收起。
/// - `close`：收起，系统的返回键也是它。参数是这时光标在第几个字。
/// - `submit`：发送 `draft`。发送前先收起，结果和失败的原因都在会话页上看。
fn full_editor(
    draft: Signal<String>,
    caret: Option<u32>,
    enters: Memo<bool>,
    blocked: impl Fn() -> bool + Copy + 'static,
    close: impl Fn(Option<u32>) + Copy + 'static,
    submit: impl Fn() + 'static,
) -> Dialog {
    let field = element_ref();
    let caret = signal(caret);
    let collapse = move || {
        field.commit_composition();
        close(caret.get_untracked());
    };
    dialog()
        .label("全屏编辑")
        .on_cancel(collapse)
        .on_open(move || {
            field.focus();
            let end = draft.with_untracked(|draft| draft.encode_utf16().count() as u32);
            let at = caret.get_untracked().map_or(end, |at| at.min(end));
            field.set_selection(at, at);
        })
        .flex_1()
        .bg(move || theme().background)
        .child(
            view()
                .flex_1()
                .px_safe_area()
                .pt_safe_area()
                .pb_keyboard()
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .h(px(52.0))
                        .pl_1()
                        .pr_4()
                        .child(
                            button()
                                .test_id("full-collapse")
                                .on_press(collapse)
                                .px_3()
                                .min_h(px(ui::TOUCH))
                                .justify_center()
                                .active(|style| style.opacity(0.5))
                                .child(
                                    text("收起")
                                        .text_size(px(16.0))
                                        .text_color(move || theme().foreground),
                                ),
                        )
                        .child(
                            button()
                                .test_id("full-submit")
                                .disabled(move || {
                                    blocked()
                                        || enters.get()
                                        || draft.with(|draft| draft.trim().is_empty())
                                })
                                .on_press(move || {
                                    collapse();
                                    submit();
                                })
                                .px_4()
                                .min_h(px(SUBMIT))
                                .hit_slop(EdgeInsets::all(px(SUBMIT_MARGIN)))
                                .justify_center()
                                .rounded(px(SUBMIT / 2.0))
                                .bg(move || theme().primary)
                                .active(|style| style.bg(ui::pressed))
                                .disabled_style(|style| style.opacity(0.4))
                                .child(
                                    text("发送")
                                        .text_size(px(16.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(move || theme().primary_foreground),
                                ),
                        ),
                )
                .child(
                    text_box(draft)
                        .test_id("full-draft")
                        .submit_behavior(SubmitBehavior::Newline)
                        .element_ref(&field)
                        .on_selection_change(move |at: &Selection| caret.set(Some(at.end)))
                        .line_height(px(FULL_LINE))
                        .flex_1()
                        .px_4()
                        .pt_2()
                        .pb(move || px(12.0) + below()),
                ),
        )
}
