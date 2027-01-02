//! 会话最下面的输入区：多行输入框，下面一排按键和发送按钮。

use ch_client::{
    typing::{Edit, edit},
    viewing::Waiting,
};
use ch_proto::Key;
use nsh_base::{ButtonElement, button, input, theme};
use nsh_core::{
    SubmitBehavior,
    element::{Composition, KeyOptions, linked_signal, on_key_with},
    keymap::When,
    prelude::*,
};

use crate::{
    state,
    ui::{self, Icon},
};

/// 输入框里一行文字的高度。
const LINE: f32 = 20.0;
/// 输入框最多露出这么多行，再长就在框里滚动。
const LINES: f32 = 10.0;
/// 输入框文字上下的留白加起来有多高。
const PADDING: f32 = 14.0;
/// 写到第三行才有“展开”，和手机端一样。
const TALL: f32 = LINE * 2.5;
/// 展开以后输入框占整个会话的多少。
const EXPANDED: f32 = 0.6;

/// 光标在哪里。点输入区的按钮时焦点会离开，所以记的是点之前最后在的地方。
#[derive(Clone, Copy)]
pub(super) struct Cursor {
    /// 输入框。
    pub(super) field: ElementRef,
    /// 终端画面。
    pub(super) pane: ElementRef,
    /// 在终端上，不在输入框里。
    pub(super) in_terminal: Signal<bool>,
    /// 输入框里的光标或选中的一段，按 UTF-16 数；还没放过光标时为空。
    caret: Signal<Option<Selection>>,
    /// 有拼音还没选定，那几个字母还不算输入框里的文字。
    composing: Signal<bool>,
}

impl Cursor {
    pub(super) fn new() -> Self {
        Self {
            field: element_ref(),
            pane: element_ref(),
            in_terminal: signal(false),
            caret: signal(None),
            composing: signal(false),
        }
    }

    /// 点完按钮，焦点回到原来的地方，接着用键盘就行。
    fn return_focus(self) {
        if self.in_terminal.get_untracked() {
            self.pane.focus();
        } else {
            self.field.focus();
        }
    }

    /// 光标在输入框里时，用一个键改里面的文字 `draft`。返回用上了没有，没用上的键应当发给会话。
    fn press(self, draft: &str, key: Key) -> bool {
        if self.in_terminal.get_untracked() {
            return false;
        }
        let end = draft.encode_utf16().count() as u32;
        let at = self.caret.get_untracked();
        let at = at.unwrap_or(Selection { start: end, end });
        let Some(change) = edit(draft, at.start, at.end, key) else {
            return false;
        };
        // 拼音还没选定时，光标的位置对不上 `draft`：先让字落下来，这一下只写入，不删也不挪。
        let composing = self.composing.get_untracked();
        self.field.commit_composition();
        match change {
            Edit::Insert(text) => self.field.insert_text(text),
            Edit::Delete(start, end) if !composing && start != end => {
                self.field.set_selection(start, end);
                self.field.insert_text("");
            }
            Edit::Move(at) if !composing => self.field.set_selection(at, at),
            _ => {}
        }
        true
    }
}

/// 输入区要用的状态和动作。
#[derive(Clone)]
pub(super) struct Composer {
    pub(super) cursor: Cursor,
    /// 整个会话有多高。
    pub(super) height: Signal<f32>,
    /// 还没发出去的文字。
    pub(super) draft: Memo<String>,
    /// 按下发送按钮(或回车键)时是不是发一次回车；不是就是发送文字。
    pub(super) enters: Memo<bool>,
    /// 有确认框、又没在打字：输入框里按的方向键和 Esc 也转给会话。
    pub(super) lends_keys: Memo<bool>,
    /// 现在不能发送。
    pub(super) blocked: Memo<bool>,
    /// 会话在等用户做什么。
    pub(super) waiting: Memo<Option<Waiting>>,
    /// 按键旁边的一句提示。
    pub(super) hint: Memo<Option<&'static str>>,
}

/// 会话的输入区。`write` 改写 `draft`，`press` 向会话发一个键，`submit` 发送 `draft` 或一次回车。
pub(super) fn composer(
    composer: Composer,
    write: impl Fn(&str) + 'static,
    press: impl Fn(Key) + Clone + 'static,
    submit: impl Fn() + Clone + 'static,
) -> impl IntoElement {
    let Composer {
        cursor,
        height,
        draft,
        enters,
        lends_keys,
        blocked,
        waiting,
        hint,
    } = composer;
    let focused = signal(false);
    let written = signal(px(0.0));
    let tall = computed(move || draft.with(|draft| !draft.is_empty()) && written.get() > px(TALL));
    // 发出去、文字变短以后自己收起来。
    let expanded = linked_signal(move || {
        tall.get();
        false
    });
    let borrowed = press.clone();
    // 按键跟着光标走。有确认框、又没在打字时，方向键仍然用来选选项。
    let press = move |key: Key| {
        let arrow = matches!(key, Key::Up | Key::Down | Key::Left | Key::Right);
        let choosing = arrow && lends_keys.get_untracked();
        if choosing || !cursor.press(&draft.get_untracked(), key) {
            press(key);
        }
        cursor.return_focus();
    };
    let on_return = submit.clone();
    let full = move || px(height.get() * EXPANDED);
    let key = move |key: Key, name: &'static str, id: &'static str, face: AnyElement| {
        let press = press.clone();
        key_cap(name, id, move || press(key))
            .disabled(|| !state::input_allowed())
            .child(face)
    };
    let arrow = |icon: Icon| ui::glyph(icon, 14.0, || theme().foreground).into_element();
    let word = |word: &'static str| {
        text(word)
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(move || theme().foreground)
            .into_element()
    };

    view()
        .px(px(16.0))
        .pt(px(8.0))
        .pb(px(14.0))
        .items_center()
        .child(when(
            move || focused.get() && lends_keys.get() && !blocked.get(),
            move || {
                let options = KeyOptions {
                    when: When::Always,
                    repeat: true,
                    ..KeyOptions::default()
                };
                for (name, key) in ARROWS_AND_ESCAPE {
                    let press = borrowed.clone();
                    on_key_with(name, options, move |_: &str| press(key));
                }
                view()
            },
        ))
        .child(
            view()
                .test_id("composer")
                .w_full()
                .max_w(px(super::MEASURE))
                .rounded(px(ui::RADIUS_CARD))
                .bg(move || theme().card)
                .border_1()
                .border_color(move || {
                    if focused.get() {
                        theme().ring
                    } else {
                        theme().border
                    }
                })
                .child(
                    input()
                        .element_ref(&cursor.field)
                        .test_id("draft")
                        .value(move || draft.get())
                        .on_change(move |text: &str| write(text))
                        .on_focus(move || {
                            focused.set(true);
                            cursor.in_terminal.set(false);
                        })
                        .on_blur(move || focused.set(false))
                        .on_selection_change(move |at: &Selection| cursor.caret.set(Some(*at)))
                        .on_composition_change(move |now: &Composition| {
                            cursor.composing.set(now.composing)
                        })
                        .on_content_size_change(move |size: &Size<Points>| written.set(size.height))
                        .auto_focus(true)
                        .multiline(true)
                        // 回车发送，焦点留在输入框里接着写；Shift+回车换行。
                        .submit_behavior(SubmitBehavior::Submit)
                        .on_submit(move |_: &str| on_return())
                        .placeholder("输入后按回车发送，Shift+回车换行")
                        .placeholder_color(ui::placeholder)
                        .text_size(px(14.0))
                        .line_height(px(LINE))
                        .text_color(move || theme().foreground)
                        .pl(px(12.0))
                        // 右边留给“展开”，文字不伸到它下面。
                        .pr(px(36.0))
                        .pt(px(10.0))
                        .pb(px(4.0))
                        .min_h(move || {
                            if expanded.get() {
                                full()
                            } else {
                                px(LINE * 2.0 + PADDING)
                            }
                        })
                        .max_h(move || {
                            if expanded.get() {
                                full()
                            } else {
                                px(LINE * LINES + PADDING)
                            }
                        }),
                )
                .child(when(
                    move || tall.get(),
                    move || {
                        ui::icon_button(Icon::Expand, 14.0, "展开或收起输入框", move || {
                            expanded.update(|expanded| *expanded = !*expanded);
                            cursor.field.focus();
                        })
                        .test_id("expand-draft")
                        .absolute()
                        .top(px(4.0))
                        .right(px(4.0))
                    },
                ))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .px(px(8.0))
                        .pb(px(8.0))
                        // 顺序和手机端的快捷键一样。
                        .child(key(Key::Escape, "Esc", "key-escape", word("Esc")))
                        .child(key(Key::ShiftEnter, "换行", "key-newline", word("换行")))
                        .child(key(Key::Backspace, "退格", "key-backspace", word("退格")))
                        .child(key(Key::Left, "向左", "key-left", arrow(Icon::ArrowLeft)))
                        .child(key(Key::Up, "向上", "key-up", arrow(Icon::ArrowUp)))
                        .child(key(Key::Down, "向下", "key-down", arrow(Icon::ArrowDown)))
                        .child(key(
                            Key::Right,
                            "向右",
                            "key-right",
                            arrow(Icon::ArrowRight),
                        ))
                        .child(
                            view().flex_1().px(px(6.0)).child(
                                ui::hint(move || hint.get().unwrap_or_default().to_owned())
                                    .test_id("waiting-hint")
                                    .number_of_lines(1)
                                    .text_color(move || {
                                        if waiting.with(Option::is_some) {
                                            ui::waiting()
                                        } else {
                                            theme().muted_foreground
                                        }
                                    }),
                            ),
                        )
                        .child(submit_button(enters, blocked, submit)),
                ),
        )
}

/// 有确认框时，输入框里也转给会话的键。回车由输入框自己提交，空着时就是一次回车。
const ARROWS_AND_ESCAPE: [(&str, Key); 5] = [
    ("up", Key::Up),
    ("down", Key::Down),
    ("left", Key::Left),
    ("right", Key::Right),
    ("escape", Key::Escape),
];

/// 一个按键的小按钮。
fn key_cap(
    label: &'static str,
    test_id: &'static str,
    on_press: impl Fn() + 'static,
) -> ButtonElement {
    button()
        .test_id(test_id)
        .accessibility_label(label)
        .tooltip(ui::tip(label))
        .on_press(on_press)
        .min_w(px(30.0))
        .h(px(28.0))
        .px(px(6.0))
        .items_center()
        .justify_center()
        .rounded(px(7.0))
        .bg(move || theme().secondary)
        .hover(|style| style.bg(move || theme().accent))
        .active(|style| style.opacity(0.6))
        .disabled_style(|style| style.opacity(0.4))
}

fn submit_button(
    enters: Memo<bool>,
    blocked: Memo<bool>,
    submit: impl Fn() + 'static,
) -> ButtonElement {
    button()
        .test_id("submit")
        .accessibility_label(move || {
            Some(SharedString::from(if enters.get() {
                "回车"
            } else {
                "发送"
            }))
        })
        .tooltip(ui::tip("发送；输入框空着或上一段还没提交时，发一次回车"))
        .disabled(move || blocked.get())
        .on_press(submit)
        .w(px(30.0))
        .h(px(30.0))
        .items_center()
        .justify_center()
        .rounded(px(15.0))
        .bg(move || theme().primary)
        .hover(|style| style.bg(ui::pressed))
        .active(|style| style.opacity(0.8))
        .disabled_style(|style| style.opacity(0.4))
        .child(ui::live_glyph(
            move || {
                if enters.get() {
                    Icon::Return
                } else {
                    Icon::Send
                }
            },
            16.0,
            || theme().primary_foreground,
        ))
}
