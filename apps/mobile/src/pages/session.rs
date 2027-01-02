//! 会话内容：对话或终端画面，下面是快捷按键和输入框。

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use ch_client::{
    Conversation, ConversationRow, outgoing_text,
    paging::{LINES, Paging, Turn, more_lines, returns_to_latest},
    screen::{Passage, joined, passages, with_earlier, without_pinned},
    viewing::{
        CHOICES_SETTLE, Tab, Waiting, failure, holds_still, keeps_reading, opening_tab,
        presses_enter, session_gone, still_at_end,
    },
};
use ch_proto::{Key, MAX_TERMINAL_LINES, Request, Response, Speaker};
use nsh_base::{button, nav_page, text_view, theme};
use nsh_core::{
    TouchEvent,
    element::{ImageSrc, NavPage, linked_signal},
    prelude::*,
};

use super::composer::{Field, below, composer};
use super::picture::{Enlarged, picture_viewer};
use super::terminal;
use crate::{
    nav, state,
    ui::{self, Icon},
};

/// 离最下面这么近就算停在最下面：约三行，滑到底的途中又多出一两行时也算到了。
const END_SLACK: f32 = 48.0;
/// 页面打开期间的刷新间隔。
const REFRESH: Duration = Duration::from_secs(2);
/// 会话没有对话记录时，隔多少次刷新再问一次(之后可能启动了 agent)。
const ASK_AGAIN_EVERY: u32 = 15;
/// 请 agent 翻页后隔这么久再读画面：按键送到时它还没有重画完。
const REPAINT: Duration = Duration::from_millis(300);
/// 排版后隔这么久再看满不满一屏：刚换上来的内容分几次排完，第一次只有开头一点。
const SETTLE: Duration = Duration::from_millis(200);
/// 顶部那一条(返回、标题、“对话 | 终端”)的高度。
const BAR: f32 = 52.0;
/// 顶部那一条收起、出来的动画，毫秒。
const BAR_SLIDE: f32 = 180.0;
/// 手指带着内容走出多远，顶部栏才收起或出来。太小的话，手指停着时的抖动也会让它来回跳。
const BAR_TRAVEL: f32 = 16.0;

/// 换排版的按钮有多高，小一点少挡内容，按得到的范围照样够大。
const LAYOUT_BUTTON: f32 = 32.0;
/// 终端内容下面留的空白：滑到最下面时，右下角的按钮不挡住最后几行。
const UNDER_BUTTONS: f32 = 52.0;

/// 快捷按键之间的间距。
const KEY_GAP: f32 = 6.0;

/// 快捷按键的键面：文字，或图标加读屏时念的名称。
enum KeyFace {
    Label(&'static str),
    Glyph(Icon, &'static str),
}

/// 对话里点开过的一张图片。
#[derive(Clone, PartialEq)]
enum Picture {
    /// 正在向 Mac 要。
    Loading,
    /// 没要到，附原因。
    Failed(String),
    /// 要到了：可以直接显示的 `data:` 地址。
    Ready(SharedString),
}

/// 点开过的图片，按标识。
type Pictures = Signal<BTreeMap<String, Picture>>;

/// 各会话翻上去了几页，按会话标识。离开会话再回来时接着算：Mac 上的画面还停在那里。
static PAGES_UP: Mutex<BTreeMap<String, u32>> = Mutex::new(BTreeMap::new());

/// 只在界面线程上用，不会等。
fn pages_up() -> MutexGuard<'static, BTreeMap<String, u32>> {
    PAGES_UP.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 画面跟不跟着新内容走：停在最下面时跟着，往上翻着看的时候不动，上面多出内容时也停在原处。
#[derive(Clone, Copy)]
struct Follow {
    /// 用户停在最下面。
    at_end: Signal<bool>,
    /// 画面上沿离内容顶部多远。
    offset: Signal<Points>,
    /// 内容上次排版的高度。
    height: Signal<Points>,
    /// 画面的高度。
    viewport: Signal<Points>,
    /// 画面的宽度。
    width: Signal<Points>,
    /// 下一次高度变化是因为上面多了内容。
    grew: Signal<bool>,
    /// 顶部栏露没露着。
    bar: Signal<Bar>,
    /// 用户正选着一段文字。
    selecting: Signal<bool>,
    /// 内容排好以后，画面中间要对着全部内容的几分之几。用户自己滑动以后就不算了。
    place: Signal<Option<f32>>,
}

impl Follow {
    fn new() -> Self {
        Self {
            at_end: signal(true),
            offset: signal(px(0.0)),
            height: signal(px(0.0)),
            viewport: signal(px(0.0)),
            width: signal(px(0.0)),
            grew: signal(false),
            bar: signal(Bar {
                shown: true,
                turn: px(0.0),
            }),
            selecting: signal(false),
            place: signal(None),
        }
    }

    /// 点了一下内容：让顶部栏出来。
    fn show_bar(self) {
        self.bar.update(|bar| bar.shown = true);
    }

    /// 换了一种内容来看，从最新的看起。
    fn restart(self) {
        self.at_end.set(true);
        self.offset.set(px(0.0));
        self.height.set(px(0.0));
        self.grew.set(false);
        self.selecting.set(false);
        self.place.set(None);
    }

    /// 要换一种排版了，内容会变高或变矮：排好以后仍然停在眼前这几行。
    ///
    /// `moved` 由画面中间现在的位置和画面的宽度，算出同一行换了排版以后的位置，都是全部内容的几分之几。
    fn reflow(self, moved: impl FnOnce(f32, f32) -> f32) {
        let height = self.height.get_untracked();
        let middle = self.offset.get_untracked() + self.viewport.get_untracked() / 2.0;
        let seen = height > px(0.0) && !self.at_end.get_untracked();
        self.place
            .set(seen.then(|| moved(middle / height, self.width.get_untracked().0)));
    }

    /// 用户自己滑动了，不用再回到换排版之前看的地方。两种排版一样高时不会重新排，记着的位置还在。
    fn dragged(self) {
        self.place.set(None);
    }

    /// 选区变了，没有选中的文字时是取消了选择。
    fn selected(self, event: &TextSelectionEvent) {
        self.selecting.set(!event.text.is_empty());
    }

    /// 放掉选区，画面接着更新。
    fn deselect(self, area: &ElementRef) {
        self.selecting.set(false);
        area.clear_selection();
    }

    /// 画面的高矮变了(弹出键盘，展开或收起快捷键)：原来停在最下面的，仍然停在最下面。
    fn resized(self, bounds: &Bounds<Points>, area: &ElementRef) {
        self.width.set(bounds.size.width);
        if self.viewport.get_untracked() == bounds.size.height {
            return;
        }
        self.viewport.set(bounds.size.height);
        if self.at_end.get_untracked() {
            self.to_end(area);
        }
    }

    /// 内容的高度变了，已经排好版。`joined` 是屏幕上接着几页：下面的都不变，变高总是因为上面接了内容，
    /// 而且要分几次排完，所以每次都按差值挪，眼前的几行不动。
    fn laid_out(self, bounds: &Bounds<Points>, area: &ElementRef, joined: bool) {
        let added = bounds.size.height - self.height.get_untracked();
        self.height.set(bounds.size.height);
        if let Some(place) = self.place.get_untracked() {
            self.place.set(None);
            let top = bounds.size.height * place - self.viewport.get_untracked() / 2.0;
            area.scroll_to(point(px(0.0), top.max(px(0.0))), false);
        } else if joined || self.grew.get_untracked() {
            self.grew.set(false);
            // 按差值挪，不打断正在进行的拖动和惯性。
            area.scroll_by(point(px(0.0), added));
        } else if self.at_end.get_untracked() && !self.selecting.get_untracked() {
            self.to_end(area);
        }
    }

    /// 是不是没法再往上滑、因而等不到“滑近顶部”。
    fn stuck_at_top(self) -> bool {
        stuck_at_top(
            self.at_end.get_untracked(),
            self.offset.get_untracked(),
            self.height.get_untracked(),
            self.viewport.get_untracked(),
        )
    }

    /// 立刻滚到最下面，之后继续跟着走。
    fn to_end(self, area: &ElementRef) {
        self.place.set(None);
        self.at_end.set(true);
        area.scroll_to_end(false);
    }

    /// 画面滚动了；返回是不是该加载更早的内容了。
    fn scrolled(self, event: &ScrollEvent) -> bool {
        let before = self.offset.get_untracked();
        self.offset.set(event.offset.y);
        self.at_end.set(still_at_end(
            self.at_end.get_untracked(),
            near_end(event),
            before.0,
            event.offset.y.0,
        ));
        self.bar
            .set(self.bar.get_untracked().scrolled(before, event));
        nears_top(event, before)
    }
}

/// 顶部栏跟着手指走：往前翻(手指往下)时收起，往回翻(手指往上)时出来，停在最下面时一直露着。
#[derive(Clone, Copy, Debug, PartialEq)]
struct Bar {
    shown: bool,
    /// 收起以来到过的最上面，或露出以来到过的最下面。从这里往回挪够 [`BAR_TRAVEL`] 才换。
    turn: Points,
}

impl Bar {
    /// 画面从 `before` 滚动到了 `event` 说的位置。
    fn scrolled(self, before: Points, event: &ScrollEvent) -> Self {
        // iOS 拉过顶以后还会弹回来，那一段不算。
        let offset = event.offset.y.max(px(0.0));
        if near_end(event) {
            return Self {
                shown: true,
                turn: offset,
            };
        }
        let moved = offset - before;
        // 一下子跳过一整屏的不是手指滑的，是上面加载出了内容，眼前看的没有变。
        if moved >= event.size.height || moved <= -event.size.height {
            return Self {
                turn: offset,
                ..self
            };
        }
        let travel = px(BAR_TRAVEL);
        match self.shown {
            true if offset <= self.turn - travel => Self {
                shown: false,
                turn: offset,
            },
            false if offset >= self.turn + travel => Self {
                shown: true,
                turn: offset,
            },
            true => Self {
                turn: self.turn.max(offset),
                ..self
            },
            false => Self {
                turn: self.turn.min(offset),
                ..self
            },
        }
    }
}

/// 正在往上滑，并且离顶部不到一屏：这时就加载更早的内容，滑到顶时多半已经到了。
fn nears_top(event: &ScrollEvent, before: Points) -> bool {
    event.offset.y < before && event.offset.y <= event.size.height && !near_end(event)
}

/// 高 `viewport` 的画面停在 `offset`，内容高 `height`：是不是内容不满一屏，或已经翻到最上面。
///
/// 还没排版时不算；跟着最新内容走(`at_end`)时位置可能还没更新，只看高度。
fn stuck_at_top(at_end: bool, offset: Points, height: Points, viewport: Points) -> bool {
    height > px(0.0) && viewport > px(0.0) && (height <= viewport || (!at_end && offset <= px(0.0)))
}

/// 画面是不是停在最下面。
fn near_end(event: &ScrollEvent) -> bool {
    let left = event.content_size.height - event.size.height - event.offset.y;
    left <= px(END_SLACK)
}

/// 一行对话下面的图片，点了才向 Mac 要：一张几百 KB，不在 Wi-Fi 下会花流量。
fn picture_list(
    ids: Vec<String>,
    pictures: Pictures,
    enlarged: Signal<Option<Enlarged>>,
    view_picture: impl Fn(String) + Clone + 'static,
) -> impl IntoElement {
    let several = ids.len() > 1;
    view()
        .gap_2()
        .children(ids.into_iter().enumerate().map(move |(index, id)| {
            let name = if several {
                format!("查看图片 {}", index + 1)
            } else {
                "查看图片".to_owned()
            };
            picture(name, id, pictures, enlarged, view_picture.clone())
        }))
}

fn picture(
    name: String,
    id: String,
    pictures: Pictures,
    enlarged: Signal<Option<Enlarged>>,
    view_picture: impl Fn(String) + Clone + 'static,
) -> impl IntoElement {
    let ready = {
        let id = id.clone();
        move || {
            pictures.with(|pictures| match pictures.get(&id) {
                Some(Picture::Ready(uri)) => Some(uri.clone()),
                _ => None,
            })
        }
    };
    let loaded = ready.clone();
    // 图片显示出来之前不知道宽高，先按常见的横图占位。
    let ratio = signal(16.0f32 / 9.0);
    when(
        move || loaded().is_some(),
        move || {
            let (ready, tapped) = (ready.clone(), ready.clone());
            button()
                .accessibility_label("全屏看图片")
                .on_press(move || {
                    let uri = untracked(&tapped).unwrap_or_default();
                    let ratio = ratio.get_untracked();
                    enlarged.set(Some(Enlarged { uri, ratio }));
                })
                .w_full()
                .child(
                    image(move || ImageSrc::from(ready().unwrap_or_default()))
                        .test_id("picture")
                        .on_load(move |size: &Size<DevicePixels>| {
                            if size.height.0 > 0 {
                                ratio.set(size.width.0 as f32 / size.height.0 as f32);
                            }
                        })
                        .w_full()
                        .aspect_ratio(move || ratio.get())
                        .rounded(px(ui::RADIUS_KEY))
                        .border_1()
                        .border_color(move || theme().border),
                )
        },
    )
    .otherwise(move || {
        let (label_id, name) = (id.clone(), name.clone());
        let (id, view_picture) = (id.clone(), view_picture.clone());
        ui::text_button(
            move || {
                pictures.with(|pictures| match pictures.get(&label_id) {
                    Some(Picture::Loading) => "正在读取图片…".to_owned(),
                    Some(Picture::Failed(reason)) => format!("{reason}，点这里重试"),
                    _ => name.clone(),
                })
            },
            ui::mint,
            move || view_picture(id.clone()),
        )
        .test_id("view-picture")
    })
}

/// 对话里的一行。内容变化时整行重建，所以行内不需要绑定信号。
fn conversation_row(
    item: ConversationRow,
    pictures: Pictures,
    enlarged: Signal<Option<Enlarged>>,
    view_picture: impl Fn(String) + Clone + 'static,
) -> AnyElement {
    let images = item.images.clone();
    let row = spoken_row(item);
    if images.is_empty() {
        return row;
    }
    view()
        .gap_1()
        .child(row)
        .child(picture_list(images, pictures, enlarged, view_picture))
        .into_element()
}

/// 对话里一行的文字部分。
fn spoken_row(item: ConversationRow) -> AnyElement {
    match item.speaker {
        Speaker::User => view()
            .pl(px(48.0))
            .child(
                view()
                    .self_end()
                    // 靠右的气泡按内容定宽，不设上限的话，一长串没有空格的文字会把它撑出屏幕。
                    .max_w_full()
                    .px(px(14.0))
                    .py(px(10.0))
                    .rounded(px(ui::RADIUS_LARGE))
                    .bg(move || theme().primary)
                    .child(
                        text(item.text)
                            .text_size(px(16.0))
                            .text_color(move || theme().primary_foreground)
                            .selection_color(ui::selection_on_dark()),
                    ),
            )
            .into_element(),
        Speaker::Assistant => view().child(text_view().markdown(item.text)).into_element(),
        Speaker::Tool | Speaker::Unknown => view()
            .flex_row()
            .gap(px(6.0))
            .child(
                view()
                    .pt(px(3.0))
                    .child(ui::glyph(Icon::Right, 11.0, || theme().muted_foreground)),
            )
            .child(
                view().flex_1().child(
                    text(item.text)
                        .number_of_lines(3)
                        .text_size(px(12.0))
                        .line_height(px(17.0))
                        .text_color(move || theme().muted_foreground),
                ),
            )
            .into_element(),
    }
}

/// “对话 | 终端”里的一段。
fn tab_button(
    label: &'static str,
    test_id: &'static str,
    tab: Signal<Tab>,
    this: Tab,
    show: impl Fn(Tab) + 'static,
) -> impl IntoElement {
    ui::small_segment(
        label,
        test_id,
        move || tab.get() == this,
        move || show(this),
    )
}

/// 输入框上方的提示：会话在等用户时，说明在这里怎么答复。
fn waiting_hint(tab: Tab, waiting: Option<Waiting>) -> Option<&'static str> {
    match (waiting?, tab) {
        // 画面里就是要答复的确认框：先说明怎么答复，不用等文字被退回来。
        (Waiting::Confirm, Tab::Terminal) => {
            Some("正在等你确认，用上下键选好，再点右下角的回车键。")
        }
        (Waiting::Confirm, Tab::Conversation) => None,
        (Waiting::Answer, _) => Some("正在等你回答，直接在下面输入就行。"),
    }
}

/// 会话正在等确认时，对话下面的提示，点了转到终端。
fn waiting_banner(show: impl Fn(Tab) + 'static) -> impl IntoElement {
    button()
        .test_id("go-terminal")
        .on_press(move || show(Tab::Terminal))
        .flex_row()
        .items_center()
        .gap_3()
        .px_4()
        .py_3()
        .rounded(px(ui::RADIUS_LARGE))
        .bg(ui::waiting_surface)
        .border_1()
        .border_color(move || ui::waiting().opacity(0.35))
        .active(|style| style.opacity(0.6))
        .child(ui::glyph(Icon::Bell, 22.0, ui::waiting))
        .child(
            view().flex_1().child(
                text("这个会话正在等你确认，点这里到“终端”查看并答复。")
                    .text_size(px(14.0))
                    .line_height(px(20.0))
                    .text_color(move || theme().foreground),
            ),
        )
}

/// 浮在终端右下角的按钮：agent 的界面翻上去以后，一次回到最新的一屏。
fn latest_button(on_press: impl Fn() + 'static) -> impl IntoElement {
    button()
        .test_id("back-to-latest")
        .on_press(on_press)
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .px(px(14.0))
        .min_h(px(ui::TOUCH))
        .rounded(px(ui::TOUCH / 2.0))
        .bg(move || theme().card)
        .border_1()
        .border_color(move || theme().border)
        .active(|style| style.bg(move || theme().accent))
        .child(ui::glyph(Icon::ArrowDown, 16.0, || theme().foreground))
        .child(
            text("回到最新")
                .text_size(px(15.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().foreground),
        )
}

/// 换终端的排版：按手机的宽度折行，或者和 Mac 上一样。写的是点了以后会变成哪一种。
fn layout_button(as_on_mac: Signal<bool>, on_press: impl Fn() + 'static) -> impl IntoElement {
    let label = move || if as_on_mac.get() { "折行" } else { "原样" };
    button()
        .test_id("terminal-layout")
        .on_press(on_press)
        .accessibility_label(move || {
            let label = if as_on_mac.get() {
                "按手机宽度折行显示"
            } else {
                "按 Mac 上的原样显示"
            };
            Some(SharedString::from(label))
        })
        .items_center()
        .justify_center()
        .px(px(14.0))
        .min_h(px(LAYOUT_BUTTON))
        .hit_slop(EdgeInsets::all(px((ui::TOUCH - LAYOUT_BUTTON) / 2.0)))
        .rounded(px(LAYOUT_BUTTON / 2.0))
        .bg(ui::terminal_raised)
        .border_1()
        .border_color(ui::terminal_foreground)
        .active(|style| style.opacity(0.6))
        .child(
            text(label)
                .text_size(px(13.0))
                .text_color(ui::terminal_foreground),
        )
}

/// 浮在内容上面的顶部栏。收起时往上滑出去，内容的位置和高矮都不变，正在看的地方不会跳。
fn top_bar(shown: impl Fn() -> bool + 'static, content: impl IntoElement) -> impl IntoElement {
    view()
        .test_id("session-bar")
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .pt_safe_area()
        .bg(move || theme().background)
        .border_b_1()
        .border_color(move || theme().border)
        .translate_y(move || DefiniteLength::from(px(if shown() { 0.0 } else { -BAR - 1.0 })))
        .when(!reduce_motion(), |bar| {
            bar.transition_transform().duration(BAR_SLIDE).ease_out()
        })
        .child(content)
}

/// 向 Mac 发出请求，由整页 `page` 等结果。对话和终端切换时，点过的按钮随那一半界面一起拆掉；
/// 结果如果由按钮来等就收不到了，“正在加载”会一直停着。
fn call(page: Owner, request: Request, done: impl FnOnce(Result<Response, String>) + 'static) {
    page.run(|| state::call(request, done));
}

/// 加载更早的一页对话。没有多出行来的话接着加载，直到多出来：一长串工具调用能占二十多页，
/// 全都并在同一行里。转去看终端了就停下。
fn load_older(
    page: Owner,
    surface_id: String,
    conversation: Signal<Option<Conversation>>,
    loading: Signal<bool>,
    tab: Signal<Tab>,
    follow: Follow,
) {
    let before = conversation.with_untracked(|shown| shown.as_ref()?.older);
    loading.set(before.is_some());
    if before.is_none() {
        return;
    }
    let request = Request::ReadConversation {
        surface_id: surface_id.clone(),
        before,
    };
    call(page, request, move |result| {
        let mut merged = false;
        if let Ok(Response::Conversation {
            available: true,
            items,
            next_before,
            ..
        }) = result
        {
            conversation.update(|shown| {
                // 等应答期间最新的一页可能换过(接不上时会整体替换)，位置对得上才接到前面。
                if let Some(shown) = shown
                    && shown.older == before
                {
                    merged = !shown.prepend(items, next_before);
                    if tab.get_untracked() == Tab::Conversation {
                        follow.grew.set(!merged);
                    }
                }
            });
        }
        if merged && tab.get_untracked() == Tab::Conversation {
            load_older(page, surface_id, conversation, loading, tab, follow);
        } else {
            loading.set(false);
        }
    });
}

pub(crate) fn session(surface_id: String, workspace_id: String, title: String) -> NavPage {
    let page = Owner::current();
    let screen = signal(String::new());
    // Mac 上现在的一屏原文。屏幕上显示的可能是接起来的几页，不能拿来判断翻没翻动。
    let raw = signal(String::new());
    let kept = state::kept(&surface_id);
    let (draft, sending) = (kept.draft, kept.sending);
    let field = Field::new(draft);
    let notice = signal(None::<String>);
    let closed = signal(false);
    let terminal = element_ref();
    // 读到的对话记录；没有记录，或还没读到时为空。
    let conversation = signal(None::<Conversation>);
    let tab = signal(Tab::Terminal);
    // 已经定下先看哪一种：第一次问到有没有记录时按情况选，用户自己选过就不再动。
    let opened = signal(false);
    // Mac 已经答过有没有记录。
    let answered = signal(false);
    // 能不能看对话。刚启动、还没发过话的 agent 也算，不然要等到发话以后才突然多出“对话”。
    let talks = {
        let surface_id = surface_id.clone();
        computed(move || conversation.with(Option::is_some) || state::keeps_record(&surface_id))
    };
    let chat = element_ref();
    let ticks = signal(0u32);
    let loading_older = signal(false);
    let pictures: Pictures = signal(BTreeMap::new());
    let enlarged = signal(None::<Enlarged>);
    let follow = Follow::new();
    // 这次读多少行终端画面；上面还有没有更早的行；是不是正在加载它们。
    let lines = signal(LINES);
    let more = signal(false);
    let loading_lines = signal(false);
    // 还能不能加载更早的行：上面还有，并且没到一次能读的上限。
    let can_load = move || more.get() && lines.get() < MAX_TERMINAL_LINES;
    // 在终端顶部下拉后正在转圈，读到画面为止。
    let pulling = signal(false);
    let up = pages_up().get(&surface_id).copied().unwrap_or_default();
    let paging = signal(Paging::resumed(up));
    // 上次翻完页以后，用户又用手指滑动过。
    let dragged = signal(false);
    // 自己接着翻到最新的次数。
    let onward = signal(0u32);
    effect({
        let surface_id = surface_id.clone();
        move || {
            // 键还没送到就离开的不算：真送到了，再进来时画面上会写着还没到最新。
            let up = paging.with(|pages| pages.up);
            pages_up().insert(surface_id.clone(), up);
        }
    });

    // 会话在 Mac 上关掉了：说一声，再回到列表。对话和终端都可能先得知，只处理一次。
    let shown = stored(surface_id.clone());
    let leave_closed = move || {
        if !closed.get_untracked() {
            closed.set(true);
            notice.set(Some("会话已关闭".to_owned()));
            set_timeout(Duration::from_millis(1500), move || {
                shown.with(|surface_id| nav::leave_session(surface_id));
            });
        }
    };
    let held = {
        let surface_id = surface_id.clone();
        move || {
            holds_still(
                follow.selecting.get_untracked(),
                state::waiting(&surface_id),
            )
        }
    };
    // 每次打开都先按手机的宽度排，要看原来的排版再点。
    let as_on_mac = signal(false);
    // 两种排版各记各的字号。双指缩放时先把整个画面放大缩小，抬手以后按新的字号重新排。
    let usual = terminal::zoomed(terminal::TEXT, 1.0, pixel_ratio());
    let fitted_size = signal(usual);
    let as_on_mac_size = signal(usual);
    let size = move || {
        if as_on_mac.get_untracked() {
            as_on_mac_size
        } else {
            fitted_size
        }
    };
    let layout = move || terminal::Layout {
        as_on_mac: as_on_mac.get_untracked(),
        size: size().get_untracked(),
    };
    // 弹出了确认框。这时不替用户翻页：翻页键可能落到选项上。
    let waiting = {
        let surface_id = surface_id.clone();
        move || state::waiting(&surface_id)
    };
    let confirming = computed({
        let waiting = waiting.clone();
        move || waiting() == Some(Waiting::Confirm)
    });
    // 确认框弹出以后，它的选项已经读到、显示了一会儿：这时回车才能用来答复。
    let choices = stored(false);
    // 在等第几次的选项：之前要的画面晚到时，不能当成这一次的。
    let awaited = stored(0u32);
    let await_choices = move || {
        choices.replace(false);
        awaited.replace(awaited.get().wrapping_add(1));
    };
    let problem = move || {
        notice.get().or_else(|| {
            if !state::input_allowed() {
                Some("Mac 已关闭手机输入".to_owned())
            } else {
                // 有确认框时先说怎么答复，这时的回车不是提交上一段。
                (kept.unsubmitted.get() && !confirming.get())
                    .then(|| "文字已输入到会话里，但没有提交，请点“回车”提交".to_owned())
            }
        })
    };
    // 读终端画面。`turn` 是刚请 agent 翻了页、要读翻完以后的那一屏；平时的刷新没有。
    let read_terminal = {
        let (surface_id, held) = (surface_id.clone(), held.clone());
        move |turn: Option<Turn>| {
            let asked = lines.get_untracked();
            // 确认框弹出之前、答复还没送到时要的画面里，没有要答复的选项。
            let expected =
                (confirming.get_untracked() && !sending.get_untracked()).then(|| awaited.get());
            let request = Request::ReadTerminal {
                surface_id: surface_id.clone(),
                lines: asked,
            };
            let (surface_id, held) = (surface_id.clone(), held.clone());
            call(page, request, move |result| {
                if session_gone(&result) {
                    return leave_closed();
                }
                let agent = state::is_agent(&surface_id);
                // 弹出了确认框要看着选项答复，agent 退出后是普通终端：都不能停在接起来的几页上。
                let live = !agent || confirming.get_untracked();
                let seen = match &result {
                    Ok(Response::Terminal { text, .. }) if tab.get_untracked() == Tab::Terminal => {
                        Some(text.as_str())
                    }
                    _ => None,
                };
                let mut pages = paging.get_untracked();
                let settle = turn.is_some_and(|turn| pages.landed(turn, seen));
                if let Some(screen) = seen {
                    pages.saw(screen);
                    raw.set(screen.to_owned());
                }
                if paging.with_untracked(|before| *before != pages) {
                    paging.set(pages);
                }
                let pages = paging.get_untracked();
                if pages.pending > 0 {
                    // 翻完的那一屏随后就到；先换上这一份的话，眼前的内容会跳两次。
                    return;
                }
                pulling.set(false);
                if turn.is_some() && pages.falls_short() && !live {
                    onward.update(|times| *times += 1);
                }
                let above = settle && turn == Some(Turn::Up) && !live;
                // 正看着接起来的几页：只往上面接，别的先不换，免得眼前的内容变掉。
                if pages.joined && !above && !live {
                    return;
                }
                // 等应答期间转去看对话了，或换了行数(按新行数要的那一份随后就到)：这一份用不上了。
                if tab.get_untracked() != Tab::Terminal || asked != lines.get_untracked() {
                    return;
                }
                // 正选着文字：换掉这一段会放掉选区，先不动。在加载更早的行时仍算没加载完，放掉选区后下次刷新再接上。
                if turn.is_none() && held() {
                    return;
                }
                let loaded = loading_lines.get_untracked();
                loading_lines.set(false);
                // 断线等暂时性失败不打扰用户，下次刷新再试。
                let Ok(Response::Terminal {
                    text,
                    more: left_above,
                    ..
                }) = result
                else {
                    return;
                };
                more.set(left_above);
                // 从接起来的几页换到现在的画面，不管正看到哪里。
                let left = pages.joined && live;
                if left {
                    paging.update(|pages| pages.joined = false);
                } else if keeps_reading(follow.at_end.get_untracked(), left_above, loaded) {
                    return;
                }
                let shown = screen.get_untracked();
                // 上面还有更早的行可读时不是占满整屏的界面，没有固定的那一行。
                let text = if agent && !left_above {
                    without_pinned(&text, pages.away()).to_owned()
                } else {
                    text
                };
                if above && !shown.is_empty() {
                    dragged.set(false);
                    follow.at_end.set(false);
                    screen.set(joined(&text, &shown));
                    return;
                }
                let text = match loaded.then(|| with_earlier(&text, &shown)) {
                    Some(Some(joined)) => joined,
                    // 这期间新的输出太多，没有读到正在看的开头：多读一些接着找，屏幕上先不动。
                    Some(None) if left_above && asked < MAX_TERMINAL_LINES => {
                        lines.set(more_lines(asked));
                        loading_lines.set(true);
                        return;
                    }
                    Some(None) if left_above => {
                        notice.set(Some(
                            "新的输出太多，接不上正在看的内容，请回到最下面重新加载".to_owned(),
                        ));
                        return;
                    }
                    _ => text,
                };
                if shown != text {
                    follow.grew.set(loaded);
                    screen.set(text);
                }
                if settle || left {
                    follow.to_end(&terminal);
                }
                if let Some(this) = expected {
                    page.run(|| {
                        set_timeout(CHOICES_SETTLE, move || {
                            if this == awaited.get() {
                                choices.replace(true);
                            }
                        });
                    });
                }
            });
        }
    };
    // 每次都从最新的看起：agent 还停在手机上次翻到的地方，就先请它回来，没有才读现在的画面。
    let read_latest = {
        let (surface_id, read_terminal) = (surface_id.clone(), read_terminal.clone());
        move || {
            if paging.with_untracked(Paging::stranded)
                && state::input_allowed()
                && state::is_agent(&surface_id)
                && !confirming.get_untracked()
            {
                onward.update(|times| *times += 1);
            } else {
                read_terminal(None);
            }
        }
    };
    // 换一种内容来看，从最新的看起。
    let show = {
        let read_latest = read_latest.clone();
        move |this: Tab| {
            opened.set(true);
            if tab.get_untracked() == this {
                return;
            }
            tab.set(this);
            follow.restart();
            if this == Tab::Terminal {
                // 看对话时不读终端，手里那份是旧的：先清掉再读，免得照着过时的画面选选项。
                await_choices();
                screen.set(String::new());
                raw.set(String::new());
                paging.update(Paging::look_afresh);
                lines.set(LINES);
                loading_lines.set(false);
                read_latest();
            }
        }
    };

    let read_conversation = {
        let (surface_id, show) = (surface_id.clone(), show.clone());
        move || {
            let request = Request::ReadConversation {
                surface_id: surface_id.clone(),
                before: None,
            };
            let (surface_id, show, held) = (surface_id.clone(), show.clone(), held.clone());
            call(page, request, move |result| {
                if session_gone(&result) {
                    return leave_closed();
                }
                let Ok(Response::Conversation {
                    available,
                    items,
                    next_before,
                    ..
                }) = result
                else {
                    return;
                };
                let first = !opened.get_untracked();
                opened.set(true);
                answered.set(true);
                if !available {
                    if conversation.with_untracked(Option::is_some) {
                        conversation.set(None);
                    }
                    if !talks.get_untracked() {
                        show(Tab::Terminal);
                    }
                    return;
                }
                if held() {
                    return;
                }
                let mut next = conversation.get_untracked().unwrap_or_default();
                next.refresh(items, next_before);
                if conversation.with_untracked(|shown| shown.as_ref() != Some(&next)) {
                    conversation.set(Some(next));
                }
                if first {
                    tab.set(opening_tab(state::waiting(&surface_id)));
                }
            });
        }
    };
    let load_older = {
        let surface_id = surface_id.clone();
        move || {
            if !loading_older.get_untracked() {
                load_older(
                    page,
                    surface_id.clone(),
                    conversation,
                    loading_older,
                    tab,
                    follow,
                );
            }
        }
    };

    // 最新的一页可能不满一屏(一长串工具调用只占一行)，这时没有东西可滑，自己接着加载。
    let fill_screen = {
        let load_older = load_older.clone();
        move || {
            if tab.get_untracked() == Tab::Conversation && follow.stuck_at_top() {
                load_older();
            }
        }
    };
    let view_picture = {
        let surface_id = surface_id.clone();
        move |id: String| {
            let set = move |id: String, picture: Picture| {
                pictures.update(|pictures| {
                    pictures.insert(id, picture);
                });
            };
            if pictures.with_untracked(|pictures| pictures.get(&id) == Some(&Picture::Loading)) {
                return;
            }
            set(id.clone(), Picture::Loading);
            let request = Request::ReadImage {
                surface_id: surface_id.clone(),
                image: id.clone(),
            };
            call(page, request, move |result| {
                let picture = match result {
                    Ok(Response::Image { mime, data }) => {
                        Picture::Ready(format!("data:{mime};base64,{data}").into())
                    }
                    Ok(Response::Error { message, .. }) => Picture::Failed(message),
                    Ok(_) => Picture::Failed("Mac 返回了无法识别的应答".to_owned()),
                    Err(reason) => Picture::Failed(reason),
                };
                set(id, picture);
            });
        }
    };

    let load_lines = {
        let read_terminal = read_terminal.clone();
        move || {
            if loading_lines.get_untracked() {
                return;
            }
            loading_lines.set(true);
            follow.at_end.set(false);
            lines.set(more_lines(lines.get_untracked()));
            read_terminal(None);
        }
    };

    let refresh = {
        let read_conversation = read_conversation.clone();
        let read_latest = read_latest.clone();
        let fill_screen = fill_screen.clone();
        move || {
            if closed.get_untracked() {
                return;
            }
            // 只刷新正在看的那一种内容；没有对话记录的会话隔一阵再问一次。
            let tick = ticks.get_untracked();
            ticks.set(tick.wrapping_add(1));
            let reading = tab.get_untracked() == Tab::Conversation;
            if reading
                || (conversation.with_untracked(Option::is_none)
                    && tick.is_multiple_of(ASK_AGAIN_EVERY))
            {
                read_conversation();
            }
            if reading {
                // 加载来的内容并进原来那一行时高度不变，排版那里等不到，所以每次刷新也看一眼。
                fill_screen();
                return;
            }
            // 回到最下面以后只看最近的，不必每次都读那么多行。
            if follow.at_end.get_untracked() {
                lines.set(LINES);
            }
            read_latest();
        }
    };
    // 确认框弹出或消失以后，之前的画面都不算数；弹出时立刻去读，不等下一次刷新。
    effect({
        let read_latest = read_latest.clone();
        move || {
            let confirming = confirming.get();
            await_choices();
            if confirming && tab.get_untracked() == Tab::Terminal {
                let read_latest = read_latest.clone();
                set_timeout(Duration::ZERO, read_latest);
            }
        }
    });
    refresh();
    set_interval(REFRESH, refresh.clone());

    // 准备发出一个请求，得到收尾的办法：成功后清掉提示并立刻刷新，失败时显示原因。
    let landing = {
        let refresh = refresh.clone();
        move |request: &Request| {
            let refresh = refresh.clone();
            let latest = returns_to_latest(request);
            paging.update(Paging::stay);
            move |result| match result {
                Ok(done @ (Response::Done | Response::Typed)) => {
                    notice.set(None);
                    // 要看 Mac 上现在的画面了。只输入没提交时，agent 还停在翻到的那一屏。
                    paging.update(|pages| {
                        pages.look_afresh();
                        if latest && done == Response::Done {
                            (pages.up, pages.shown, pages.marked) = (0, 0, false);
                        }
                    });
                    let area = match tab.get_untracked() {
                        Tab::Conversation => &chat,
                        Tab::Terminal => &terminal,
                    };
                    follow.deselect(area);
                    follow.to_end(area);
                    refresh();
                }
                other => notice.set(failure(other)),
            }
        }
    };
    let disabled = move || closed.get() || !state::input_allowed();
    // 占满整屏的 agent 界面，cmux 手里只有眼前这一屏，更早的内容要请 agent 自己翻出来。
    let can_page = {
        let surface_id = surface_id.clone();
        move || !more.get() && !disabled() && state::is_agent(&surface_id)
    };

    let key_request = {
        let (surface_id, workspace_id) = (surface_id.clone(), workspace_id.clone());
        move |key: Key| Request::SendKey {
            surface_id: surface_id.clone(),
            workspace_id: workspace_id.clone(),
            key,
        }
    };
    let read_again = read_terminal.clone();
    // 请 agent 翻页，等它重画完再读。Mac 按顺序处理请求，不必等按键的应答回来才开始计时。
    let turn_page = {
        let key_request = key_request.clone();
        move |turn: Turn| {
            let key = match turn {
                Turn::Up => Key::PageUp,
                Turn::Latest => Key::PageDown,
            };
            let times = paging.with_untracked(|pages| pages.presses(turn));
            paging.update(|pages| pages.start(turn, raw.get_untracked()));
            for _ in 0..times {
                call(page, key_request(key), move |result| {
                    let failed = failure(result);
                    paging.update(|pages| match &failed {
                        None => pages.pressed(turn),
                        Some(_) => pages.failed = true,
                    });
                    notice.set(failed);
                });
            }
            let read_terminal = read_terminal.clone();
            page.run(|| set_timeout(REPAINT, move || read_terminal(Some(turn))));
        }
    };
    effect({
        let turn_page = turn_page.clone();
        move || {
            if onward.get() > 0 {
                // 翻页要改信号，不能在 effect 里直接做。
                let turn_page = turn_page.clone();
                set_timeout(Duration::ZERO, move || turn_page(Turn::Latest));
            }
        }
    });
    // 按键不受“输入会打扰”的限制：终端里的对话框靠方向键和回车来答复。
    let press_key = {
        let (key_request, landing) = (key_request.clone(), landing.clone());
        move |key: Key| {
            let request = key_request(key);
            let landed = landing(&request);
            call(page, request, landed);
        }
    };

    let key_button = {
        let press_key = press_key.clone();
        move |key: Key, face: KeyFace, test_id: &'static str| {
            let press_key = press_key.clone();
            // 按键跟着光标走。有确认框、又没在打字时，方向键仍然用来选选项。
            let arrow = matches!(key, Key::Up | Key::Down | Key::Left | Key::Right);
            let press = move || {
                let choosing =
                    arrow && confirming.get_untracked() && draft.with_untracked(String::is_empty);
                if choosing || !field.press(key) {
                    press_key(key);
                }
            };
            let cap = button()
                .test_id(test_id)
                .disabled(disabled)
                .on_press(press)
                .flex_1()
                .items_center()
                .justify_center()
                .min_h(px(ui::TOUCH))
                .rounded(px(ui::RADIUS_KEY))
                .bg(move || theme().card)
                .border_1()
                .border_color(move || theme().border)
                .active(|style| style.bg(move || theme().accent))
                .disabled_style(|style| style.opacity(0.4));
            match face {
                KeyFace::Label(label) => cap.child(
                    text(label)
                        .text_size(px(16.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(move || theme().foreground),
                ),
                KeyFace::Glyph(icon, name) => {
                    cap.accessibility_label(name)
                        .child(ui::glyph(icon, 22.0, || theme().foreground))
                }
            }
        }
    };

    // 把输入框里的文字交给会话并提交。上一段还没有提交时只提交它，后写的留着：空的文字由 Mac 按一次回车，
    // 按之前会先看有没有确认框，不会把刚弹出来的答复了。
    let send_draft = {
        let (surface_id, workspace_id) = (surface_id.clone(), workspace_id.clone());
        let landing = landing.clone();
        move || {
            let text = if kept.unsubmitted.get_untracked() {
                String::new()
            } else {
                outgoing_text(&draft.get_untracked())
            };
            let request = Request::SendText {
                surface_id: surface_id.clone(),
                workspace_id: workspace_id.clone(),
                text: text.clone(),
                submit: true,
            };
            let landed = landing(&request);
            page.run(|| state::deliver(kept, request, Some(text), landed));
        }
    };
    // 按一次回车。有确认框时它就是答复，看得到选项才发；上一次发的还没有应答时也不发，
    // 免得把随后弹出的确认框答复了。
    let enter = {
        let (show, send_draft) = (show.clone(), send_draft.clone());
        move || {
            if disabled() || sending.get_untracked() {
                return;
            }
            if !confirming.get_untracked() {
                if kept.unsubmitted.get_untracked() {
                    return send_draft();
                }
                return press_key(Key::Enter);
            }
            // 在“对话”里看不到选项，先转过去。
            if tab.get_untracked() == Tab::Conversation {
                return show(Tab::Terminal);
            }
            // 往上滑去看前面的说明了，先回到选项那里；选项重新露出来，要重新等它显示够久。
            if !follow.at_end.get_untracked() {
                await_choices();
                follow.to_end(&terminal);
                return read_latest();
            }
            if !choices.get() {
                return;
            }
            await_choices();
            let request = key_request(Key::Enter);
            let landed = landing(&request);
            page.run(|| state::deliver(kept, request, None, landed));
        }
    };
    let submit = {
        let enter = enter.clone();
        move || {
            // 输入框空着时就是一次回车：答复对话框、提交已经在终端里的输入都靠它。
            if draft.with_untracked(String::is_empty) {
                return enter();
            }
            // 上一次还没有应答：再发一遍会在会话里提交两次。
            if !disabled() && !sending.get_untracked() {
                send_draft();
            }
        }
    };
    let to_latest = turn_page.clone();
    let pull_pages = can_page.clone();
    let show_terminal = show.clone();
    // 快捷键平时收着，腾出地方，用户点按钮展开；只有出现确认框时自己露出来，因为要靠它们答复。
    let keys_shown = linked_signal(move || confirming.get());
    let hint = {
        let waiting = waiting.clone();
        move || waiting_hint(tab.get(), waiting())
    };
    let enters = computed(move || {
        draft.with(|draft| presses_enter(draft, kept.unsubmitted.get(), tab.get(), waiting()))
    });
    // agent 会随手改会话的标题，所以跟着清单走；清单里没有时用打开时的。
    let heading = {
        let (surface_id, opened) = (surface_id.clone(), title.clone());
        move || {
            let (titled, placed, opened) = (surface_id.clone(), surface_id.clone(), opened.clone());
            ui::session_title(
                move || state::titles(&titled).map_or_else(|| opened.clone(), |(title, _)| title),
                move || {
                    let (title, workspace) = state::titles(&placed)?;
                    ui::workspace_line(&workspace, &title).map(str::to_owned)
                },
            )
        }
    };

    let shown_passages = {
        let surface_id = surface_id.clone();
        move || {
            // 别的程序里也会有这两个符号，不一定是用户发的。
            let agent = state::is_agent(&surface_id);
            screen.with(|screen| {
                if agent {
                    passages(screen)
                } else {
                    let text = screen.clone();
                    vec![Passage { mine: false, text }]
                }
            })
        }
    };
    let relayout = {
        let shown_passages = shown_passages.clone();
        move |before: terminal::Layout| {
            let after = layout();
            // 已经最大或最小了，排版没有变，不用再对位置。
            if after != before {
                let passages = untracked(&shown_passages);
                follow
                    .reflow(|place, width| terminal::moved(&passages, place, before, after, width));
            }
        }
    };
    let switch_layout = {
        let relayout = relayout.clone();
        move || {
            let before = layout();
            as_on_mac.update(|as_on_mac| *as_on_mac = !*as_on_mac);
            relayout(before);
        }
    };
    let pinch = terminal::Pinch::new();
    let touched = move |event: &TouchEvent| {
        let Some(by) = pinch.touched(event) else {
            return;
        };
        let before = layout();
        size().update(|size| *size = terminal::zoomed(*size, by, pixel_ratio()));
        relayout(before);
    };
    let shown = computed(move || follow.bar.with(|bar| bar.shown));
    // 横屏打字时，键盘上面只剩一小条，顶部栏也让出来；点一下内容收起键盘，它就回来。
    let bar_shown =
        move || shown.get() && !(ui::landscape() && keyboard_height() > px(0.0)) || screen_reader();
    let managed = surface_id.clone();
    let bar_content = ui::header_with(
        view()
            .flex_row()
            .items_center()
            .gap_2()
            .child(view().flex_1().child(heading()))
            .child(when(
                move || talks.get(),
                move || {
                    ui::segments()
                        .child(tab_button(
                            "对话",
                            "tab-conversation",
                            tab,
                            Tab::Conversation,
                            show.clone(),
                        ))
                        .child(tab_button(
                            "终端",
                            "tab-terminal",
                            tab,
                            Tab::Terminal,
                            show.clone(),
                        ))
                },
            ))
            .child(when(state::can_manage, move || {
                let surface_id = managed.clone();
                ui::icon_button(Icon::More, "管理会话", move || {
                    nav::push(nav::Route::Manage {
                        surface_id: surface_id.clone(),
                    });
                })
                .test_id("manage-session")
            })),
    );

    nav_page()
        .title(title)
        // 系统的页头收起时会让内容重新排版，这一页自己画一条浮在内容上面。
        .header_visible(false)
        .child(
            view()
                .flex_1()
                .px_safe_area()
                .bg(move || theme().background)
                .pb_keyboard()
                .child(
                    // 不想往回翻时，点一下内容顶部栏也出来；里面的按钮和链接照常各管各的。
                    view()
                        .flex_1()
                        .overflow_hidden()
                        .accessible(false)
                        .on_press(move || {
                            follow.show_bar();
                            field.leave();
                        })
                        .child(
                            when(
                                move || tab.get() == Tab::Conversation,
                                move || {
                                    let near_top = load_older.clone();
                                    let fill_screen = fill_screen.clone();
                                    let view_picture = view_picture.clone();
                                    let show = show_terminal.clone();
                                    let load_older = {
                                        let load_older = load_older.clone();
                                        move || {
                                            // 点了按钮就是要看上面的，之后有新内容也不拉回最下面。
                                            follow.at_end.set(false);
                                            load_older();
                                        }
                                    };
                                    scroll()
                                        .element_ref(&chat)
                                        .test_id("chat-screen")
                                        .on_layout(move |bounds: &Bounds<Points>| {
                                            follow.resized(bounds, &chat);
                                        })
                                        .on_scroll(move |event: &ScrollEvent| {
                                            if follow.scrolled(event) {
                                                near_top();
                                            }
                                        })
                                        .flex_1()
                                        .child(
                                            view()
                                                .on_layout(move |bounds: &Bounds<Points>| {
                                                    follow.laid_out(bounds, &chat, false);
                                                    set_timeout(SETTLE, fill_screen.clone());
                                                })
                                                .px_4()
                                                .pt_safe_area_plus(px(BAR + 12.0))
                                                .pb_3()
                                                .gap_3()
                                                .child(when(
                                                    move || {
                                                        conversation.with(|shown| {
                                                            shown.as_ref().is_some_and(|shown| {
                                                                shown.older.is_some()
                                                            })
                                                        })
                                                    },
                                                    move || {
                                                        ui::text_button(
                                                            move || {
                                                                if loading_older.get() {
                                                                    "正在加载…"
                                                                } else {
                                                                    "加载更早的内容"
                                                                }
                                                                .to_owned()
                                                            },
                                                            ui::mint,
                                                            load_older.clone(),
                                                        )
                                                        .test_id("load-older")
                                                        .self_center()
                                                    },
                                                ))
                                                .child(
                                                    // 长按选中，可以跨段拖着选，再用系统菜单复制。
                                                    view()
                                                        .gap_3()
                                                        .selectable(true)
                                                        .selection_color(ui::selection)
                                                        .on_text_selection_change(
                                                            move |event: &TextSelectionEvent| {
                                                                follow.selected(event)
                                                            },
                                                        )
                                                        .child(each(
                                                            move || {
                                                                conversation
                                                                    .with(|shown| {
                                                                        shown
                                                                            .as_ref()
                                                                            .map(Conversation::rows)
                                                                    })
                                                                    .unwrap_or_default()
                                                            },
                                                            |row: &ConversationRow| row.key.clone(),
                                                            move |row, _| {
                                                                conversation_row(
                                                                    row.get_untracked(),
                                                                    pictures,
                                                                    enlarged,
                                                                    view_picture.clone(),
                                                                )
                                                            },
                                                        )),
                                                )
                                                .child(when(
                                                    move || conversation.with(Option::is_none),
                                                    move || {
                                                        ui::hint(move || {
                                                            if answered.get() {
                                                                "还没有对话，在下面发一句话就开始。"
                                                            } else {
                                                                "正在读取对话…"
                                                            }
                                                            .to_owned()
                                                        })
                                                        .test_id("no-conversation")
                                                        .text_center()
                                                    },
                                                ))
                                                .child(when(
                                                    move || confirming.get(),
                                                    move || waiting_banner(show.clone()),
                                                )),
                                        )
                                },
                            )
                            .otherwise(move || {
                                let load_lines = load_lines.clone();
                                let shown_passages = shown_passages.clone();
                                let can_page = pull_pages.clone();
                                let scrolled = {
                                    let (load_lines, turn_page, can_page) =
                                        (load_lines.clone(), turn_page.clone(), can_page.clone());
                                    move |event: &ScrollEvent| {
                                        let before = follow.offset.get_untracked();
                                        let near_top = follow.scrolled(event);
                                        // 选着文字往上拖时不加载，放掉以后再往上滑才接着加载。
                                        if follow.selecting.get_untracked() {
                                            return;
                                        }
                                        if near_top && can_load() {
                                            return load_lines();
                                        }
                                        // 只认手指拖出来的：接上内容以后，iOS 下拉的回弹还会接着挪几下。
                                        if !dragged.get_untracked() || !can_page() {
                                            return;
                                        }
                                        let to_end = event.offset.y > before && near_end(event);
                                        let confirming = confirming.get_untracked();
                                        let turn = paging.with_untracked(|pages| {
                                            pages.on_reaching(near_top, to_end, confirming)
                                        });
                                        if let Some(turn) = turn {
                                            turn_page(turn);
                                        }
                                    }
                                };
                                let pulled = {
                                    let (turn_page, load_lines, read_terminal) =
                                        (turn_page.clone(), load_lines.clone(), read_again.clone());
                                    move || {
                                        pulling.set(true);
                                        if can_page() {
                                            // 正在翻的话等它翻完：连着翻两页，中间那一屏就看不到了。
                                            if paging.with_untracked(|pages| pages.pending == 0) {
                                                turn_page(Turn::Up);
                                            }
                                        } else if can_load() {
                                            load_lines();
                                        } else {
                                            read_terminal(None);
                                        }
                                    }
                                };
                                let screen = scroll()
                                    .element_ref(&terminal)
                                    .bind_scale(&pinch.scale)
                                    .test_id("terminal-screen")
                                    .on_layout(move |bounds: &Bounds<Points>| {
                                        follow.resized(bounds, &terminal);
                                    })
                                    .on_scroll(scrolled)
                                    .on_scroll_drag_start(move |_: &Point<Points>| {
                                        dragged.set(true);
                                        follow.dragged();
                                    })
                                    .refreshing(move || pulling.get())
                                    .on_refresh(pulled)
                                    .flex_1()
                                    .bg(ui::terminal)
                                    .child(
                                        view()
                                            .on_layout(move |bounds: &Bounds<Points>| {
                                                let joined =
                                                    paging.with_untracked(|pages| pages.joined);
                                                follow.laid_out(bounds, &terminal, joined);
                                            })
                                            // 内容不满一屏时，空着的地方也能双指缩放。
                                            .min_h(relative(1.0))
                                            .claim_touches(terminal::two_fingers())
                                            .on_touch(touched.clone())
                                            .pt_safe_area_plus(px(BAR))
                                            .child(when(can_load, move || {
                                                ui::text_button(
                                                    move || {
                                                        if loading_lines.get() {
                                                            "正在加载…"
                                                        } else {
                                                            "加载更早的内容"
                                                        }
                                                        .to_owned()
                                                    },
                                                    ui::terminal_foreground,
                                                    load_lines.clone(),
                                                )
                                                .test_id("load-lines")
                                                .self_center()
                                            }))
                                            .child(
                                                view()
                                                    .selectable(true)
                                                    .selection_color(ui::selection_on_dark())
                                                    .on_text_selection_change(
                                                        move |event: &TextSelectionEvent| {
                                                            follow.selected(event)
                                                        },
                                                    )
                                                    .test_id("terminal")
                                                    .pt_3()
                                                    .pb(px(UNDER_BUTTONS))
                                                    .child(
                                                        when(move || as_on_mac.get(), {
                                                            let shown = shown_passages.clone();
                                                            move || {
                                                                terminal::as_on_mac(
                                                                    shown.clone(),
                                                                    as_on_mac_size,
                                                                )
                                                            }
                                                        })
                                                        .otherwise(move || {
                                                            terminal::fitted(
                                                                shown_passages.clone(),
                                                                fitted_size,
                                                            )
                                                        }),
                                                    ),
                                            ),
                                    );
                                // 画面放大时不盖到外面，缩小时四周还是终端的底色。
                                view()
                                    .flex_1()
                                    .overflow_hidden()
                                    .bg(ui::terminal)
                                    .child(screen)
                            }),
                        )
                        .child(
                            view()
                                .absolute()
                                .right(px(12.0))
                                .bottom(px(12.0))
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(when(
                                    move || {
                                        tab.get() == Tab::Terminal
                                            && (shown.get() || screen_reader())
                                    },
                                    move || layout_button(as_on_mac, switch_layout.clone()),
                                ))
                                .child(when(
                                    move || {
                                        tab.get() == Tab::Terminal
                                            && paging.with(Paging::away)
                                            && can_page()
                                    },
                                    move || {
                                        let turn_page = to_latest.clone();
                                        latest_button(move || {
                                            // 翻到一半时又点：已经在回了，不用再来一批。
                                            if !paging.with_untracked(Paging::heading_down) {
                                                turn_page(Turn::Latest);
                                            }
                                        })
                                    },
                                )),
                        )
                        // 开着读屏时一直露着，读屏的用户找不到收起来的东西。
                        .child(top_bar(bar_shown, bar_content))
                        // 盖住状态栏后面，内容和收起的顶部栏都不从那里露出来。
                        .child(
                            view()
                                .absolute()
                                .top_0()
                                .left_0()
                                .right_0()
                                .pt_safe_area()
                                .bg(move || theme().background),
                        ),
                )
                .child(when(
                    {
                        let hint = hint.clone();
                        move || !disabled() && hint().is_some()
                    },
                    move || {
                        let hint = hint.clone();
                        view().px_4().pt_2().child(
                            text(move || hint().unwrap_or_default().to_owned())
                                .test_id("waiting-hint")
                                .text_size(px(13.0))
                                .text_color(ui::waiting),
                        )
                    },
                ))
                .child(when(
                    move || problem().is_some(),
                    move || {
                        view().px_4().pt_2().child(
                            text(move || problem().unwrap_or_default())
                                .text_size(px(13.0))
                                .text_color(move || theme().destructive),
                        )
                    },
                ))
                .child(
                    // 横屏时快捷按键放在输入框左边，不另占一行。
                    view()
                        .style_when(ui::landscape, |style| style.flex_row().items_end())
                        // 快捷按键排成一行：选选项用方向键，几个选项都够用，所以不放数字键。
                        .child(when(
                            move || keys_shown.get(),
                            move || {
                                view()
                                    .flex_row()
                                    .gap(px(KEY_GAP))
                                    .px_4()
                                    .pt_3()
                                    .style_with(|style| {
                                        if ui::landscape() {
                                            style.flex_1().pt_2().pr(px(0.0)).pb(px(8.0) + below())
                                        } else {
                                            style
                                        }
                                    })
                                    .child(key_button(
                                        Key::Escape,
                                        KeyFace::Label("Esc"),
                                        "key-esc",
                                    ))
                                    .child(key_button(
                                        Key::ShiftEnter,
                                        KeyFace::Label("换行"),
                                        "key-newline",
                                    ))
                                    .child(key_button(
                                        Key::Backspace,
                                        KeyFace::Label("退格"),
                                        "key-backspace",
                                    ))
                                    .child(key_button(
                                        Key::Left,
                                        KeyFace::Glyph(Icon::ArrowLeft, "向左"),
                                        "key-left",
                                    ))
                                    .child(key_button(
                                        Key::Up,
                                        KeyFace::Glyph(Icon::ArrowUp, "向上"),
                                        "key-up",
                                    ))
                                    .child(key_button(
                                        Key::Down,
                                        KeyFace::Glyph(Icon::ArrowDown, "向下"),
                                        "key-down",
                                    ))
                                    .child(key_button(
                                        Key::Right,
                                        KeyFace::Glyph(Icon::ArrowRight, "向右"),
                                        "key-right",
                                    ))
                            },
                        ))
                        .child(
                            view()
                                .style_when(ui::landscape, |style| style.flex_1())
                                .child(composer(
                                    field,
                                    keys_shown,
                                    enters,
                                    closed,
                                    move || disabled() || sending.get(),
                                    enter,
                                    submit,
                                )),
                        ),
                )
                .child(when(
                    move || enlarged.with(Option::is_some),
                    move || {
                        let shown = enlarged.get_untracked().unwrap_or_default();
                        picture_viewer(shown, move || enlarged.set(None))
                    },
                )),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一屏 600 高的画面，内容总高 `content`，滚到了 `offset`。
    fn scrolled_to(offset: f32, content: f32) -> ScrollEvent {
        ScrollEvent {
            offset: point(px(0.0), px(offset)),
            content_size: size(px(390.0), px(content)),
            size: size(px(390.0), px(600.0)),
            ..ScrollEvent::default()
        }
    }

    #[test]
    fn reading_further_up_is_not_the_end() {
        assert!(!near_end(&scrolled_to(0.0, 2900.0)));
        assert!(!near_end(&scrolled_to(2100.0, 2900.0)));
    }

    #[test]
    fn two_lines_that_arrived_while_scrolling_down_still_count_as_the_end() {
        assert!(near_end(&scrolled_to(2300.0, 2900.0)));
        assert!(near_end(&scrolled_to(2300.0, 2900.0 + 29.0)));
    }

    /// 依次滚动到这些位置(内容高 2900，画面高 600)，返回每次之后顶部栏露没露着。
    fn bar_while_scrolling(start: f32, stops: &[f32]) -> Vec<bool> {
        let mut before = px(start);
        let mut bar = Bar {
            shown: true,
            turn: before,
        };
        let mut shown = Vec::new();
        for &stop in stops {
            bar = bar.scrolled(before, &scrolled_to(stop, 2900.0));
            before = px(stop);
            shown.push(bar.shown);
        }
        shown
    }

    #[test]
    fn the_bar_hides_while_reading_back_and_returns_on_the_way_down() {
        // 往前翻一段收起，接着翻一直收着；往回翻一点就出来，不用回到最下面。
        assert_eq!(
            bar_while_scrolling(2300.0, &[2200.0, 1900.0, 1500.0, 1540.0, 1600.0]),
            [false, false, false, true, true]
        );
        // 手指停着时的轻微抖动不算。
        assert_eq!(
            bar_while_scrolling(1500.0, &[1495.0, 1501.0, 1450.0, 1456.0, 1452.0]),
            [true, true, false, false, false]
        );
        // 慢慢地往回翻，每次只挪一点，加起来够了也算。
        assert_eq!(
            bar_while_scrolling(1500.0, &[1400.0, 1406.0, 1412.0, 1418.0]),
            [false, false, false, true]
        );
    }

    #[test]
    fn the_bar_stays_at_the_end_and_ignores_jumps_and_bounces() {
        // 停在最下面时露着，收起键盘让画面变高、位置跟着变小也一样。
        assert_eq!(bar_while_scrolling(2300.0, &[2290.0, 2260.0]), [true, true]);
        // 上面加载出一大段，眼前的内容没动，位置却一下子变大：不是手指滑的。
        assert_eq!(
            bar_while_scrolling(800.0, &[300.0, 1700.0, 1690.0]),
            [false, false, false]
        );
        // iOS 拉过顶以后弹回来。
        assert_eq!(
            bar_while_scrolling(100.0, &[0.0, -80.0, -20.0, 0.0]),
            [false, false, false, false]
        );
    }

    #[test]
    fn sliding_up_within_a_screen_of_the_top_asks_for_earlier_content() {
        assert!(nears_top(&scrolled_to(580.0, 2900.0), px(700.0)));
        // 离顶部还远；正往下滑；内容不到一屏多、其实停在最下面。
        assert!(!nears_top(&scrolled_to(1200.0, 2900.0), px(1300.0)));
        assert!(!nears_top(&scrolled_to(580.0, 2900.0), px(500.0)));
        assert!(!nears_top(&scrolled_to(80.0, 700.0), px(100.0)));
    }

    #[test]
    fn a_page_that_cannot_be_scrolled_up_needs_more_without_being_asked() {
        // 不满一屏；翻到了最上面。
        assert!(stuck_at_top(true, px(0.0), px(300.0), px(600.0)));
        assert!(stuck_at_top(false, px(0.0), px(2900.0), px(600.0)));
        // 还能往上滑；刚打开，正要滚到最下面；还没有排版。
        assert!(!stuck_at_top(false, px(1200.0), px(2900.0), px(600.0)));
        assert!(!stuck_at_top(true, px(0.0), px(2900.0), px(600.0)));
        assert!(!stuck_at_top(true, px(0.0), px(0.0), px(600.0)));
        assert!(!stuck_at_top(true, px(0.0), px(300.0), px(0.0)));
    }

    #[test]
    fn the_hint_says_how_to_answer_where_it_can_be_done() {
        let (confirm, answer) = (Some(Waiting::Confirm), Some(Waiting::Answer));
        assert_eq!(waiting_hint(Tab::Terminal, None), None);
        assert!(waiting_hint(Tab::Terminal, confirm).is_some_and(|hint| hint.contains("回车")));
        // 对话里另有一张卡片，点了转到终端去确认。
        assert_eq!(waiting_hint(Tab::Conversation, confirm), None);
        for tab in [Tab::Conversation, Tab::Terminal] {
            assert!(waiting_hint(tab, answer).is_some_and(|hint| hint.contains("输入")));
        }
    }

    #[test]
    fn content_that_fits_on_the_screen_is_always_at_the_end() {
        assert!(near_end(&scrolled_to(0.0, 200.0)));
    }
}
