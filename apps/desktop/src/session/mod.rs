//! 右边的会话：读取“对话”和“终端”、发送文字和按键、请 agent 翻页，以及整块界面怎么摆。

mod composer;
mod conversation;
mod follow;
mod picture;
mod terminal;

use std::collections::BTreeMap;
use std::time::Duration;

use ch_client::{
    Conversation, ConversationRow,
    paging::{LINES, Paging, Turn, more_lines, returns_to_latest},
    screen::{Passage, joined, passages, with_earlier, without_pinned},
    viewing::{
        CHOICES_SETTLE, Tab, Waiting, failure, holds_still, keeps_reading, opening_tab,
        session_gone,
    },
};
use ch_proto::{Key, MAX_TERMINAL_LINES, Request, Response};
use nsh_base::{ButtonElement, button, theme, title_bar};
use nsh_core::{keyboard::KeyCapture, keymap::Keystroke, prelude::*};

use crate::{
    Shell,
    state::{self, Selected},
    ui::{self, Icon},
};
use composer::{Composer, Cursor, composer};
use conversation::{Picture, Pictures, conversation_row, waiting_banner};
use follow::{Follow, near_end};
use picture::{Enlarged, picture_viewer};

/// 打开着一个会话时的刷新间隔。
const REFRESH: Duration = Duration::from_secs(2);
/// 会话没有对话记录时，隔多少次刷新再问一次(之后可能启动了 agent)。
const ASK_AGAIN_EVERY: u32 = 15;
/// 请 agent 翻页以后，等它重画完再读画面。
const REPAINT: Duration = Duration::from_millis(300);
/// 对话排好版以后隔一小会儿，再看要不要接着加载。
const SETTLE: Duration = Duration::from_millis(200);
/// 对话和输入区最宽到这里，再宽一行太长，不好读。
const MEASURE: f32 = 720.0;
/// 在最上面接着往上滚够这么远，才请 agent 翻页，免得碰一下就翻。
const PULL: f32 = 60.0;
/// 鼠标滚轮滚一格算多远。
const NOTCH: f32 = 20.0;
/// 终端放大和缩小最多各几档。
const ZOOMS: (i32, i32) = (-4, 12);

/// 把终端放大的档数由 `zoom` 改变 `by`，到头为止。
pub(crate) fn zoomed(zoom: i32, by: i32) -> i32 {
    (zoom + by).clamp(ZOOMS.0, ZOOMS.1)
}

/// 正在看的一个会话。换了会话就重新建一个。
#[derive(Clone, Copy)]
pub(crate) struct Viewer {
    /// 整块界面的作用域。对话和终端切换时，点过的按钮随那一半界面一起拆掉；结果如果由按钮来等就收不到了，
    /// “正在加载”会一直停着，所以请求都由它来等。
    page: Owner,
    target: Stored<Selected>,
    /// 光标在输入框里还是在终端上。点过标题栏上的按钮以后焦点回到输入框，接着用键盘就行。
    cursor: Cursor,
    tab: Signal<Tab>,
    /// 已经定下先看哪一种：第一次问到有没有记录时按情况选，用户自己选过就不再动。
    opened: Stored<bool>,
    /// 对方已经答过有没有记录。
    answered: Signal<bool>,
    /// 能不能看对话。刚启动、还没发过话的 agent 也算。
    talks: Memo<bool>,
    /// 读到的对话记录；没有记录，或还没读到时为空。
    conversation: Signal<Option<Conversation>>,
    loading_older: Signal<bool>,
    pictures: Pictures,
    /// 正在全屏看的图片。
    enlarged: Signal<Option<Enlarged>>,
    chat: Follow,
    /// 屏幕上显示的终端内容，可能是接起来的几页。
    screen: Signal<String>,
    /// 对方现在的一屏原文，用来判断翻没翻动。
    raw: Stored<String>,
    /// 这次读多少行；上面还有没有更早的行；是不是正在加载它们。
    lines: Signal<u32>,
    more: Signal<bool>,
    loading_lines: Signal<bool>,
    paging: Signal<Paging>,
    terminal: Follow,
    /// 上次翻完页以后，用户又自己滚动过。
    by_hand: Stored<bool>,
    /// 在最上面接着往上滚了多远。
    pulled: Stored<f32>,
    /// 上一次操作没有办成的原因，或要用户接着做什么。
    notice: Signal<Option<String>>,
    waiting: Memo<Option<Waiting>>,
    /// 确认框弹出以后读到的画面已经显示了一会儿：看得到选项，回车才算答复。
    choices: Stored<bool>,
    /// 第几次重新等选项显示出来。更早发起的读屏里可能还是上一个确认框，不算数。
    asked: Stored<u32>,
    ticks: Stored<u32>,
}

impl Viewer {
    fn new(selected: Selected) -> Self {
        let surface = stored(selected.surface_id.clone());
        let up = untracked(|| state::pages_up(&selected.surface_id));
        let conversation = signal(None::<Conversation>);
        Self {
            page: Owner::current(),
            target: stored(selected),
            cursor: Cursor::new(),
            tab: signal(Tab::Terminal),
            opened: stored(false),
            answered: signal(false),
            talks: computed(move || {
                conversation.with(Option::is_some) || surface.with(|id| state::keeps_record(id))
            }),
            conversation,
            loading_older: signal(false),
            pictures: signal(BTreeMap::new()),
            enlarged: signal(None),
            chat: Follow::new(),
            screen: signal(String::new()),
            raw: stored(String::new()),
            lines: signal(LINES),
            more: signal(false),
            loading_lines: signal(false),
            paging: signal(Paging::resumed(up)),
            terminal: Follow::new(),
            by_hand: stored(false),
            pulled: stored(0.0),
            notice: signal(None),
            waiting: computed(move || surface.with(|id| state::waiting(id))),
            choices: stored(false),
            asked: stored(0),
            ticks: stored(0),
        }
    }

    fn surface_id(self) -> String {
        self.target.with(|target| target.surface_id.clone())
    }

    /// 向对方发出请求，由整块界面等结果。
    fn call(self, request: Request, done: impl FnOnce(Result<Response, String>) + 'static) {
        self.page.run(|| state::call(request, done));
    }

    fn is_agent(self) -> bool {
        self.target
            .with(|target| state::is_agent(&target.surface_id))
    }

    /// 弹出了确认框。这时不替用户翻页：翻页键可能落到选项上。
    fn confirming(self) -> bool {
        self.waiting.get() == Some(Waiting::Confirm)
    }

    /// 还能不能加载更早的行：上面还有，并且没到一次能读的上限。
    fn can_load(self) -> bool {
        self.more.get() && self.lines.get() < MAX_TERMINAL_LINES
    }

    /// 占满整屏的 agent 界面，cmux 手里只有眼前这一屏，更早的内容要请 agent 自己翻出来。
    fn can_page(self) -> bool {
        !self.more.get() && state::input_allowed() && self.is_agent()
    }

    fn holds_still(self, area: Follow) -> bool {
        holds_still(area.selecting.get(), self.waiting.get_untracked())
    }

    /// 会话在对方那里关掉了。
    fn leave_closed(self) {
        state::leave_closed(&self.surface_id());
    }

    /// 改变翻页的状态。翻上去的页数另外记着，离开再回来时接着算。
    fn turn(self, change: impl FnOnce(&mut Paging)) {
        self.paging.update(change);
        let up = self.paging.with_untracked(|pages| pages.up);
        let surface_id = self.surface_id();
        if untracked(|| state::pages_up(&surface_id)) != up {
            state::keep_pages_up(&surface_id, up);
        }
    }

    /// 用户换一种内容来看。没有对话可看时不换。
    pub(crate) fn show(self, tab: Tab) {
        if !self.page.is_live() || (tab == Tab::Conversation && !self.talks.get_untracked()) {
            return;
        }
        self.cursor.field.focus();
        self.opened.replace(true);
        self.switch(tab);
    }

    /// 换一种内容，从最新的看起。
    fn switch(self, tab: Tab) {
        if self.tab.get_untracked() == tab {
            return;
        }
        self.tab.set(tab);
        // 全屏看着图片时也能用菜单切走，不关掉的话切回来又会弹出来。
        self.enlarged.set(None);
        match tab {
            Tab::Conversation => {
                self.chat.restart();
                self.read_conversation();
            }
            Tab::Terminal => {
                self.terminal.restart();
                // 看对话时不读终端，手里那份是旧的：先清掉再读，免得照着过时的画面选选项。
                self.screen.set(String::new());
                self.raw.replace(String::new());
                self.await_choices();
                self.turn(Paging::look_afresh);
                self.lines.set(LINES);
                self.loading_lines.set(false);
                self.read_latest();
            }
        }
    }

    /// 刷新正在看的那一种内容。
    fn refresh(self) {
        let tick = self.ticks.get();
        self.ticks.replace(tick.wrapping_add(1));
        let reading = self.tab.get_untracked() == Tab::Conversation;
        // 没有对话记录的会话隔一阵再问一次。
        let ask_again = self.conversation.with_untracked(Option::is_none)
            && tick.is_multiple_of(ASK_AGAIN_EVERY);
        if reading || ask_again {
            self.read_conversation();
        }
        if reading {
            // 加载来的内容并进原来那一行时高度不变，排版那里等不到，所以每次刷新也看一眼。
            return self.fill_screen();
        }
        // 回到最下面以后只看最近的，不必每次都读那么多行。
        if self.terminal.at_end.get() {
            self.lines.set(LINES);
        }
        self.read_latest();
    }

    fn read_conversation(self) {
        let request = Request::ReadConversation {
            surface_id: self.surface_id(),
            before: None,
        };
        self.call(request, move |result| {
            if session_gone(&result) {
                return self.leave_closed();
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
            let first = !self.opened.replace(true);
            self.answered.set(true);
            if !available {
                self.conversation.set(None);
                if !self.talks.get_untracked() {
                    self.switch(Tab::Terminal);
                }
                return;
            }
            if self.holds_still(self.chat) {
                return;
            }
            let mut next = self.conversation.get_untracked().unwrap_or_default();
            next.refresh(items, next_before);
            if self
                .conversation
                .with_untracked(|shown| shown.as_ref() != Some(&next))
            {
                self.conversation.set(Some(next));
            }
            if first {
                self.tab.set(opening_tab(self.waiting.get_untracked()));
            }
        });
    }

    /// 加载更早的一页对话。没有多出行来的话接着加载，直到多出来：一长串工具调用能占二十多页，
    /// 全都并在同一行里。转去看终端了就停下。
    fn load_older(self) {
        if !self.loading_older.get_untracked() {
            self.load_older_page();
        }
    }

    fn load_older_page(self) {
        let before = self
            .conversation
            .with_untracked(|shown| shown.as_ref()?.older);
        self.loading_older.set(before.is_some());
        if before.is_none() {
            return;
        }
        let request = Request::ReadConversation {
            surface_id: self.surface_id(),
            before,
        };
        self.call(request, move |result| {
            let reading = || self.tab.get_untracked() == Tab::Conversation;
            let mut merged = false;
            if let Ok(Response::Conversation {
                available: true,
                items,
                next_before,
                ..
            }) = result
            {
                self.conversation.update(|shown| {
                    // 等应答期间最新的一页可能换过(接不上时会整体替换)，位置对得上才接到前面。
                    if let Some(shown) = shown
                        && shown.older == before
                    {
                        merged = !shown.prepend(items, next_before);
                        if reading() {
                            self.chat.grew.replace(!merged);
                        }
                    }
                });
            }
            if merged && reading() {
                self.load_older_page();
            } else {
                self.loading_older.set(false);
            }
        });
    }

    /// 最新的一页可能不满一屏(一长串工具调用只占一行)，这时没有东西可滚，自己接着加载。
    fn fill_screen(self) {
        if self.tab.get_untracked() == Tab::Conversation && self.chat.stuck_at_top() {
            self.load_older();
        }
    }

    fn view_picture(self, id: String) {
        let set = move |id: String, picture: Picture| {
            self.pictures.update(|pictures| {
                pictures.insert(id, picture);
            });
        };
        let loading = |pictures: &BTreeMap<_, _>| pictures.get(&id) == Some(&Picture::Loading);
        if self.pictures.with_untracked(loading) {
            return;
        }
        set(id.clone(), Picture::Loading);
        let request = Request::ReadImage {
            surface_id: self.surface_id(),
            image: id.clone(),
        };
        self.call(request, move |result| {
            let picture = match result {
                Ok(Response::Image { mime, data }) => {
                    Picture::Ready(format!("data:{mime};base64,{data}").into())
                }
                Ok(Response::Error { message, .. }) => Picture::Failed(message),
                Ok(_) => Picture::Failed("对方返回了无法识别的应答".to_owned()),
                Err(reason) => Picture::Failed(reason),
            };
            set(id, picture);
        });
    }

    /// 每次都从最新的看起：agent 还停在上次翻到的地方，就先请它回来，没有才读现在的画面。
    fn read_latest(self) {
        let stranded = self.paging.with_untracked(Paging::stranded);
        let may_page =
            || state::input_allowed() && self.is_agent() && self.waiting.get() != CONFIRMING;
        if stranded && untracked(may_page) {
            self.turn_page(Turn::Latest);
        } else {
            self.read_terminal(None);
        }
    }

    /// 读终端画面。`turn` 是刚请 agent 翻了页、要读翻完以后的那一屏；平时的刷新没有。
    fn read_terminal(self, turn: Option<Turn>) {
        let asked = self.lines.get_untracked();
        // 确认框弹出之前、答复还没送到时要的画面里，没有要答复的选项。
        let ready = untracked(|| self.confirming() && !self.sending());
        let choices = ready.then(|| self.asked.get());
        let request = Request::ReadTerminal {
            surface_id: self.surface_id(),
            lines: asked,
        };
        self.call(request, move |result| {
            if session_gone(&result) {
                self.leave_closed();
            } else {
                untracked(|| self.saw_terminal(turn, asked, choices, result));
            }
        });
    }

    /// 读到了终端画面，决定屏幕上换不换、怎么换。
    ///
    /// `asked` 是当时要了多少行，`choices` 是当时在等第几次的选项，没有在等时为空。
    fn saw_terminal(
        self,
        turn: Option<Turn>,
        asked: u32,
        choices: Option<u32>,
        result: Result<Response, String>,
    ) {
        let agent = self.is_agent();
        let looking = self.tab.get() == Tab::Terminal;
        // 弹出了确认框要看着选项答复，agent 退出后是普通终端：都不能停在接起来的几页上。
        let live = !agent || self.confirming();
        let seen = match &result {
            Ok(Response::Terminal { text, .. }) if looking => Some(text.as_str()),
            _ => None,
        };
        let mut pages = self.paging.get();
        let settle = turn.is_some_and(|turn| pages.landed(turn, seen));
        if let Some(screen) = seen {
            pages.saw(screen);
            self.raw.replace(screen.to_owned());
        }
        if self.paging.with(|before| *before != pages) {
            self.turn(|before| *before = pages.clone());
        }
        if pages.pending > 0 {
            // 翻完的那一屏随后就到；先换上这一份的话，眼前的内容会跳两次。
            return;
        }
        if turn.is_some() && pages.falls_short() && !live {
            self.turn_page(Turn::Latest);
        }
        let above = settle && turn == Some(Turn::Up) && !live;
        // 正看着接起来的几页：只往上面接，别的先不换，免得眼前的内容变掉。
        if pages.joined && !above && !live {
            return;
        }
        // 等应答期间转去看对话了，或换了行数(按新行数要的那一份随后就到)：这一份用不上了。
        if !looking || asked != self.lines.get() {
            return;
        }
        // 正选着文字：换掉这一段会放掉选区，先不动。在加载更早的行时仍算没加载完，放掉选区后下次刷新再接上。
        if turn.is_none() && self.holds_still(self.terminal) {
            return;
        }
        // 确认框弹出以后第一次读到画面：不管正看到哪里，都换上它并滚到最下面，让选项露出来。
        let expected = choices == Some(self.asked.get());
        let reveal = expected && self.confirming() && !self.choices.get();
        let loaded = self.loading_lines.get() && !reveal;
        self.loading_lines.set(false);
        // 断线等暂时性失败不打扰用户，下次刷新再试。
        let Ok(Response::Terminal {
            text,
            more: left_above,
            ..
        }) = result
        else {
            return;
        };
        self.more.set(left_above);
        // 从接起来的几页换到现在的画面，不管正看到哪里。
        let left = pages.joined && live;
        if left {
            self.turn(|pages| pages.joined = false);
        } else if !reveal && keeps_reading(self.terminal.at_end.get(), left_above, loaded) {
            return;
        }
        let shown = self.screen.get();
        // 上面还有更早的行可读时不是占满整屏的界面，没有固定的那一行。
        let text = if agent && !left_above {
            without_pinned(&text, pages.away()).to_owned()
        } else {
            text
        };
        if above && !shown.is_empty() {
            self.by_hand.replace(false);
            self.terminal.at_end.replace(false);
            self.screen.set(joined(&text, &shown));
            return;
        }
        let text = match loaded.then(|| with_earlier(&text, &shown)) {
            Some(Some(joined)) => joined,
            // 这期间新的输出太多，没有读到正在看的开头：多读一些接着找，屏幕上先不动。
            Some(None) if left_above && asked < MAX_TERMINAL_LINES => {
                self.lines.set(more_lines(asked));
                self.loading_lines.set(true);
                return;
            }
            Some(None) if left_above => {
                let reason = "新的输出太多，接不上正在看的内容，请回到最下面重新加载";
                return self.notice.set(Some(reason.to_owned()));
            }
            _ => text,
        };
        if shown != text {
            self.terminal.grew.replace(loaded);
            self.screen.set(text);
        }
        if settle || left || reveal {
            self.terminal.to_end();
        }
        if reveal {
            self.page.run(|| {
                set_timeout(CHOICES_SETTLE, move || {
                    if choices == Some(self.asked.get()) {
                        self.choices.replace(true);
                    }
                });
            });
        }
    }

    /// 多读一些更早的行，接到正在看的上面。
    fn load_lines(self) {
        if self.loading_lines.get_untracked() {
            return;
        }
        self.loading_lines.set(true);
        self.terminal.at_end.replace(false);
        self.lines.set(more_lines(self.lines.get_untracked()));
        self.read_terminal(None);
    }

    /// 请 agent 翻页，等它重画完再读。对方按顺序处理请求，不必等按键的应答回来才开始计时。
    fn turn_page(self, turn: Turn) {
        let key = match turn {
            Turn::Up => Key::PageUp,
            Turn::Latest => Key::PageDown,
        };
        let times = self.paging.with_untracked(|pages| pages.presses(turn));
        self.turn(|pages| pages.start(turn, self.raw.get()));
        for _ in 0..times {
            self.call(self.key_request(key), move |result| {
                let failed = failure(result);
                self.turn(|pages| match &failed {
                    None => pages.pressed(turn),
                    Some(_) => pages.failed = true,
                });
                self.notice.set(failed);
            });
        }
        self.page
            .run(|| set_timeout(REPAINT, move || self.read_terminal(Some(turn))));
    }

    /// 往上翻一页，正在翻或有确认框时不翻：连着翻两页，中间那一屏就看不到了。
    fn page_up(self) {
        self.pulled.replace(0.0);
        let idle = self.paging.with_untracked(|pages| pages.pending == 0);
        if idle && untracked(|| self.can_page() && !self.confirming()) {
            self.turn_page(Turn::Up);
        }
    }

    /// 回到最新的一屏。翻到一半时又点：已经在回了，不用再来一批。
    fn to_latest(self) {
        if !self.paging.with_untracked(Paging::heading_down) {
            self.turn_page(Turn::Latest);
        }
    }

    /// 终端画面滚动了。
    fn terminal_scrolled(self, event: &ScrollEvent) {
        let before = self.terminal.offset.get();
        let near_top = self.terminal.scrolled(event);
        // 选着文字往上拖时不加载，放掉以后再往上滚才接着加载。
        if self.terminal.selecting.get() {
            return;
        }
        if near_top && untracked(|| self.can_load()) {
            return self.load_lines();
        }
        // 只认用户自己滚出来的：接上内容以后，画面自己还会挪几下。
        if !self.by_hand.get() || !untracked(|| self.can_page()) {
            return;
        }
        let to_end = event.offset.y > before && near_end(event);
        let confirming = untracked(|| self.confirming());
        let turn = self
            .paging
            .with_untracked(|pages| pages.on_reaching(near_top, to_end, confirming));
        if let Some(turn) = turn {
            self.turn_page(turn);
        }
    }

    /// 在终端上滚了滚轮或触控板。已经在最上面还往上滚，就是要看更早的内容。
    fn wheeled(self, event: &WheelEvent) {
        self.by_hand.replace(true);
        self.terminal.moved_by_hand();
        let up = -event.delta.points(px(NOTCH)).y.0;
        let on_top = self.terminal.offset.get() <= px(0.0) && !self.terminal.selecting.get();
        let pulled = if up > 0.0 && on_top {
            self.pulled.get() + up
        } else {
            0.0
        };
        self.pulled.replace(pulled);
        if pulled >= PULL {
            self.page_up();
        }
    }

    /// 焦点在终端上时按了键：翻页键翻手边的内容，翻到头再请 agent 翻，其余的发给会话。
    fn key_pressed(self, event: &KeyEvent) {
        // 菜单的快捷键也会先报到这里。只管归终端处理的那几个，带修饰键的不算。
        if !event.default_prevented {
            return;
        }
        let up = match event.key.as_ref() {
            "PageUp" => true,
            "PageDown" => false,
            name => {
                let key = match name {
                    "ArrowUp" => Key::Up,
                    "ArrowDown" => Key::Down,
                    "ArrowLeft" => Key::Left,
                    "ArrowRight" => Key::Right,
                    "Backspace" => Key::Backspace,
                    "Enter" if event.modifiers.shift => Key::ShiftEnter,
                    // 按住不放时只算一次，免得把后面的确认框也答复了。
                    "Enter" if !event.repeat => return self.enter(),
                    "Escape" if !event.repeat => Key::Escape,
                    _ => return,
                };
                return self.press(key);
            }
        };
        self.by_hand.replace(true);
        self.terminal.moved_by_hand();
        let at_end = self.terminal.at_end.get();
        let on_top = self.terminal.page(up);
        if up && on_top {
            if untracked(|| self.can_load()) {
                self.load_lines();
            } else {
                self.page_up();
            }
        } else if !up
            && at_end
            && self.paging.with_untracked(Paging::away)
            && !untracked(|| self.confirming())
        {
            self.to_latest();
        }
    }

    fn key_request(self, key: Key) -> Request {
        self.target.with(|target| Request::SendKey {
            surface_id: target.surface_id.clone(),
            workspace_id: target.workspace_id.clone(),
            key,
        })
    }

    /// 正在看的会话有文字或答复还在等应答。
    fn sending(self) -> bool {
        self.target
            .with(|target| state::sending(&target.surface_id))
    }

    /// 正在看的会话里有文字输入进去了，还没有提交。
    fn unsubmitted(self) -> bool {
        self.target
            .with(|target| state::unsubmitted(&target.surface_id))
    }

    /// 之前的画面不算数了：再读到一份、显示出来以后，回车才能答复确认框。
    fn await_choices(self) {
        self.choices.replace(false);
        self.asked.replace(self.asked.get().wrapping_add(1));
    }

    /// 向会话发一次回车。有确认框时它就是答复，看得到选项才发；上一次发的还没有应答时也不发，
    /// 免得把随后弹出的确认框答复了。
    fn enter(self) {
        if untracked(|| self.sending()) {
            return;
        }
        if !untracked(|| self.confirming()) {
            // 有一段还没有提交时就是提交它。
            if untracked(|| self.unsubmitted() && state::input_allowed()) {
                return self.send();
            }
            return self.press(Key::Enter);
        }
        // 在“对话”里看不到选项，先转过去。
        if self.tab.get_untracked() == Tab::Conversation {
            return self.show(Tab::Terminal);
        }
        // 往上滚去看前面的说明了，先回到选项那里；选项重新露出来，要重新等它显示够久。
        if !self.terminal.at_end.get() {
            self.await_choices();
            self.terminal.to_end();
            return self.read_terminal(None);
        }
        if !self.choices.get() || !untracked(state::input_allowed) {
            return;
        }
        self.await_choices();
        self.turn(Paging::stay);
        let (surface_id, request) = (self.surface_id(), self.key_request(Key::Enter));
        let latest = returns_to_latest(&request);
        self.page.run(|| {
            state::deliver(surface_id, request, None, move |result| {
                self.sent(latest, result)
            });
        });
    }

    /// 向会话发一个键。不受“输入会打扰”的限制：终端里的确认框靠方向键和回车来答复。
    fn press(self, key: Key) {
        if !untracked(state::input_allowed) {
            return;
        }
        let request = self.key_request(key);
        let latest = returns_to_latest(&request);
        self.turn(Paging::stay);
        self.call(request, move |result| self.sent(latest, result));
    }

    /// 发送输入框里的文字；空着时就是一次回车，答复确认框、提交已经在终端里的输入都靠它。
    fn submit(self) {
        let id = self.surface_id();
        let (empty, blocked) = untracked(|| {
            let empty = state::draft(&id).is_empty();
            (empty, !state::input_allowed() || state::sending(&id))
        });
        // 上一次还没有应答时再发一遍，会在会话里提交两次。
        if blocked {
            return;
        }
        if empty {
            return self.enter();
        }
        self.send();
    }

    /// 把输入框里的文字，或上一段还没有提交的，交给会话。
    fn send(self) {
        let target = self.target.get();
        self.turn(Paging::stay);
        self.page
            .run(|| state::send_draft(&target, move |result| self.sent(true, result)));
    }

    /// 发出去的有了结果：成功后清掉提示并立刻刷新，失败时显示原因。
    /// `latest` 是会话收下以后，翻上去的 agent 会不会自己回到最新的一屏。
    fn sent(self, latest: bool, result: Result<Response, String>) {
        let Ok(done @ (Response::Done | Response::Typed)) = result else {
            return self.notice.set(failure(result));
        };
        self.notice.set(None);
        // 要看现在的画面了。只输入没提交时，agent 还停在翻到的那一屏。
        self.turn(|pages| {
            pages.look_afresh();
            if latest && done == Response::Done {
                (pages.up, pages.shown, pages.marked) = (0, 0, false);
            }
        });
        let area = match self.tab.get_untracked() {
            Tab::Conversation => self.chat,
            Tab::Terminal => self.terminal,
        };
        area.deselect();
        area.to_end();
        self.refresh();
    }

    /// 屏幕上的终端内容，按谁说的分段。
    fn passages(self) -> Vec<Passage> {
        // 别的程序里也会有 agent 用的那两个符号，不一定是用户发的。
        let agent = self.is_agent();
        self.screen.with(|screen| {
            if agent {
                passages(screen)
            } else {
                let text = screen.clone();
                vec![Passage { mine: false, text }]
            }
        })
    }
}

/// 有确认框在等。
const CONFIRMING: Option<Waiting> = Some(Waiting::Confirm);

/// 输入框下面的一句提示：现在按键去哪里，或怎么答复。`typed` 是输入框里有字，`focused` 是焦点在终端上。
fn hint(tab: Tab, waiting: Option<Waiting>, typed: bool, focused: bool) -> Option<&'static str> {
    match (waiting, tab) {
        (CONFIRMING, Tab::Terminal) if typed && !focused => {
            Some("正在等你确认：先清空输入框，或点一下终端，再用上下键和回车答复")
        }
        (CONFIRMING, Tab::Terminal) => Some("正在等你确认：用上下键选好，按回车"),
        (Some(Waiting::Answer), _) => Some("正在等你回答，直接输入就行"),
        _ if focused => Some("方向键、回车和 Esc 会直接发给会话"),
        _ => None,
    }
}

/// 右边显示的会话。
pub(crate) fn session(selected: Selected, shell: Shell) -> impl IntoElement {
    let viewer = Viewer::new(selected);
    shell.viewer.replace(Some(viewer));
    viewer.refresh();
    set_interval(REFRESH, move || viewer.refresh());
    // 确认框弹出或消失以后，之前的画面都不算数；弹出时立刻去读，不等下一次刷新。
    effect(move || {
        let confirming = viewer.confirming();
        viewer.await_choices();
        if confirming && viewer.tab.get_untracked() == Tab::Terminal {
            viewer.read_terminal(None);
        }
    });

    let surface = stored(viewer.surface_id());
    let terminal_focused = signal(false);
    let height = signal(0.0);
    let draft = computed(move || surface.with(|id| state::draft(id)));
    let typed = move || draft.with(|draft| !draft.is_empty());
    let blocked =
        computed(move || !state::input_allowed() || surface.with(|id| state::sending(id)));
    let looking = move || viewer.tab.get() == Tab::Terminal;
    let parts = Composer {
        cursor: viewer.cursor,
        height,
        draft,
        // 上一段还没有提交时先提交它。有确认框时提交不了，和平时一样，清空输入框才是回车。
        enters: computed(move || !typed() || (viewer.unsubmitted() && !viewer.confirming())),
        // 有确认框、又没在打字时，输入框里的方向键和 Esc 也归会话，不用先去点终端。
        lends_keys: computed(move || looking() && viewer.confirming() && !typed()),
        blocked,
        waiting: viewer.waiting,
        hint: computed(move || {
            hint(
                viewer.tab.get(),
                viewer.waiting.get(),
                typed(),
                looking() && terminal_focused.get(),
            )
        }),
    };
    view()
        .test_id("session")
        .on_layout(move |bounds: &Bounds<Points>| height.set(bounds.size.height.0))
        .flex_1()
        // 焦点在内容上时直接打字，字进输入框。
        .capture_keys(KeyCapture::Text)
        .child(header(viewer, shell))
        .child(
            view().flex_1().child(
                when(
                    move || viewer.tab.get() == Tab::Conversation,
                    move || chat(viewer),
                )
                .otherwise(move || terminal_pane(viewer, shell, terminal_focused)),
            ),
        )
        .child(problems(viewer))
        .child(composer(
            parts,
            move |text| surface.with(|id| state::write_draft(id, text)),
            move |key| viewer.press(key),
            move || viewer.submit(),
        ))
}

/// 顶部一条：标题、所在的工作区和类型，右边切换“对话”和“终端”。按住可以拖动窗口。
fn header(viewer: Viewer, shell: Shell) -> impl IntoElement {
    // agent 会随手改会话的标题，所以跟着清单走；清单里没有时用打开时的。
    let known = computed(move || {
        viewer
            .target
            .with(|target| state::session(&target.surface_id))
    });
    let title = move || {
        known.with(|known| match known {
            Some((_, session)) => session.title.clone(),
            None => viewer.target.with(|target| target.title.clone()),
        })
    };
    let detail = move || {
        known.with(|known| {
            let Some((workspace, session)) = known else {
                return String::new();
            };
            let kind = ui::kind_text(session);
            match ui::workspace_line(workspace, &session.title) {
                Some(workspace) => format!("{workspace} · {kind}"),
                None => kind.to_owned(),
            }
        })
    };
    let segment = move |label: &'static str, id: &'static str, tab: Tab| {
        ui::segment(
            label,
            id,
            move || viewer.tab.get() == tab,
            move || viewer.show(tab),
        )
    };
    title_bar()
        .h(px(ui::HEADER))
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .px(px(16.0))
        .border_b_1()
        .border_color(move || theme().border)
        .child(
            view()
                .flex_1()
                .child(
                    ui::body(title)
                        .test_id("session-title")
                        .number_of_lines(1)
                        .font_weight(FontWeight::SEMIBOLD),
                )
                .child(ui::hint(detail).number_of_lines(1)),
        )
        .child(when(
            move || viewer.tab.get() == Tab::Terminal,
            move || {
                let label = move || {
                    if shell.wrapped.get() {
                        "不折行"
                    } else {
                        "折行"
                    }
                    .to_owned()
                };
                ui::text_button(
                    label,
                    || theme().muted_foreground,
                    move || {
                        shell.wrapped.update(|wrapped| *wrapped = !*wrapped);
                        viewer.cursor.field.focus();
                    },
                )
                .test_id("terminal-layout")
            },
        ))
        .child(when(
            move || viewer.talks.get(),
            move || {
                ui::segments()
                    .child(segment("对话", "tab-conversation", Tab::Conversation))
                    .child(segment("终端", "tab-terminal", Tab::Terminal))
            },
        ))
        .child(when(state::can_manage, move || {
            ui::icon_button(Icon::More, 16.0, "管理会话", move || {
                crate::manage::menu(shell, viewer.target.get());
            })
            .test_id("manage-session")
        }))
}

/// “加载更早的内容”，滚到顶时自己也会加载。
fn load_button(
    id: &'static str,
    loading: Signal<bool>,
    tint: fn() -> nsh_core::element::AdaptiveColor,
    on_press: impl Fn() + 'static,
) -> ButtonElement {
    let label = move || {
        if loading.get() {
            "正在加载…"
        } else {
            "加载更早的内容"
        }
        .to_owned()
    };
    ui::text_button(label, tint, on_press)
        .test_id(id)
        .self_center()
}

/// “对话”。
fn chat(viewer: Viewer) -> impl IntoElement {
    let follow = viewer.chat;
    let shown = move || viewer.conversation.with(Option::is_some);
    let has_older = move || {
        viewer
            .conversation
            .with(|shown| shown.as_ref().is_some_and(|shown| shown.older.is_some()))
    };
    let rows = move || {
        viewer
            .conversation
            .with(|shown| shown.as_ref().map(Conversation::rows))
            .unwrap_or_default()
    };
    let empty = move || {
        if viewer.answered.get() {
            "还没有对话，在下面发一句话就开始。"
        } else {
            "正在读取对话…"
        }
        .to_owned()
    };
    scroll()
        .element_ref(&follow.area)
        .test_id("chat-screen")
        .on_layout(move |bounds: &Bounds<Points>| follow.resized(bounds))
        .on_scroll(move |event: &ScrollEvent| {
            if follow.scrolled(event) {
                viewer.load_older();
            }
        })
        .flex_1()
        .child(
            view()
                .on_layout(move |bounds: &Bounds<Points>| {
                    follow.laid_out(bounds, false);
                    set_timeout(SETTLE, move || viewer.fill_screen());
                })
                .items_center()
                .px(px(24.0))
                .py(px(16.0))
                .child(
                    view()
                        .w_full()
                        .max_w(px(MEASURE))
                        .gap(px(14.0))
                        .child(when(has_older, move || {
                            load_button("load-older", viewer.loading_older, ui::mint, move || {
                                // 点了按钮就是要看上面的，之后有新内容也不拉回最下面。
                                follow.at_end.replace(false);
                                viewer.cursor.field.focus();
                                viewer.load_older();
                            })
                        }))
                        .child(
                            view()
                                .gap(px(14.0))
                                .selectable(true)
                                .selection_color(ui::selection)
                                .on_text_selection_change(move |event: &TextSelectionEvent| {
                                    follow.selected(event)
                                })
                                .child(each(
                                    rows,
                                    |row: &ConversationRow| row.key.clone(),
                                    move |row, _| {
                                        conversation_row(
                                            row.get_untracked(),
                                            viewer.pictures,
                                            viewer.enlarged,
                                            move |id| viewer.view_picture(id),
                                        )
                                    },
                                )),
                        )
                        .child(when(
                            move || !shown(),
                            move || ui::hint(empty).test_id("no-conversation").text_center(),
                        ))
                        .child(when(
                            move || viewer.confirming(),
                            move || waiting_banner(move || viewer.show(Tab::Terminal)),
                        ))
                        .child(when(
                            move || viewer.enlarged.with(Option::is_some),
                            move || {
                                let shown = viewer.enlarged.get_untracked().unwrap_or_default();
                                picture_viewer(shown, move || viewer.enlarged.set(None))
                            },
                        )),
                ),
        )
}

/// “终端”。点一下以后，方向键、回车和 Esc 直接发给会话。
fn terminal_pane(viewer: Viewer, shell: Shell, focused: Signal<bool>) -> impl IntoElement {
    let follow = viewer.terminal;
    let pane = viewer.cursor.pane;
    let layout = computed(move || terminal::Layout::new(shell.wrapped.get(), shell.zoom.get()));
    let size = computed(move || layout.get().size);
    // 换了排版或字号以后，仍然停在眼前这几行。
    let laid = stored(layout.get_untracked());
    effect(move || {
        let after = layout.get();
        let before = laid.replace(after);
        if before != after {
            let passages = untracked(|| viewer.passages());
            follow.reflow(|place, width| terminal::moved(&passages, place, before, after, width));
        }
    });
    cleanup(move || {
        focused.set(false);
        viewer.cursor.in_terminal.set(false);
    });
    let keys = TERMINAL_KEYS
        .iter()
        .filter_map(|key| Keystroke::parse_with(key, true).ok());
    let screen = scroll()
        .element_ref(&follow.area)
        .test_id("terminal-screen")
        .on_layout(move |bounds: &Bounds<Points>| follow.resized(bounds))
        .on_scroll(move |event: &ScrollEvent| viewer.terminal_scrolled(event))
        .on_scroll_drag_start(move |_: &Point<Points>| {
            viewer.by_hand.replace(true);
            follow.moved_by_hand();
        })
        .on_wheel(move |event: &WheelEvent| viewer.wheeled(event))
        .flex_1()
        .child(
            view()
                .on_layout(move |bounds: &Bounds<Points>| {
                    let joined = viewer.paging.with_untracked(|pages| pages.joined);
                    follow.laid_out(bounds, joined);
                })
                .min_h(relative(1.0))
                .child(when(
                    move || viewer.can_load(),
                    move || {
                        let tint = ui::terminal_foreground;
                        load_button("load-lines", viewer.loading_lines, tint, move || {
                            viewer.cursor.field.focus();
                            viewer.load_lines();
                        })
                        .mt(px(8.0))
                    },
                ))
                .child(when(
                    move || viewer.can_page() && !viewer.confirming(),
                    move || {
                        let label = move || {
                            if viewer.paging.with(|pages| pages.pending > 0) {
                                "正在翻页…"
                            } else {
                                "往上翻一页"
                            }
                            .to_owned()
                        };
                        let turn = move || {
                            viewer.cursor.field.focus();
                            viewer.page_up();
                        };
                        ui::text_button(label, ui::terminal_foreground, turn)
                            .test_id("page-up")
                            .self_center()
                            .mt(px(8.0))
                    },
                ))
                .child(
                    view()
                        .selectable(true)
                        .selection_color(ui::selection_on_dark())
                        .on_text_selection_change(move |event: &TextSelectionEvent| {
                            follow.selected(event)
                        })
                        .test_id("terminal")
                        .py(px(12.0))
                        .child(
                            when(
                                move || shell.wrapped.get(),
                                move || terminal::wrapped(move || viewer.passages(), size),
                            )
                            .otherwise(move || terminal::as_is(move || viewer.passages(), size)),
                        ),
                ),
        );
    view()
        .element_ref(&pane)
        .test_id("terminal-pane")
        .flex_1()
        .overflow_hidden()
        .focusable(true)
        .label("终端，方向键、回车和 Esc 直接发给会话")
        .on_press(move || pane.focus())
        .on_focus(move || {
            focused.set(true);
            viewer.cursor.in_terminal.set(true);
        })
        .on_blur(move || focused.set(false))
        .capture_keys(KeyCapture::keys(keys))
        .on_key_down(move |event: &KeyEvent| viewer.key_pressed(event))
        .bg(ui::terminal)
        .border_1()
        // 焦点在这里时，按键会发到对方那里，要看得出来。
        .border_color(move || {
            if focused.get() {
                ui::mint()
            } else {
                ui::terminal()
            }
        })
        .child(screen)
        .child(
            view()
                .absolute()
                .right(px(16.0))
                .bottom(px(12.0))
                .child(when(
                    move || viewer.paging.with(Paging::away) && viewer.can_page(),
                    move || {
                        // 点完按钮就没了，键盘还给输入框。
                        latest_button(move || {
                            viewer.cursor.field.focus();
                            viewer.to_latest();
                        })
                    },
                )),
        )
}

/// 焦点在终端上时归它处理的键。
const TERMINAL_KEYS: [&str; 10] = [
    "up",
    "down",
    "left",
    "right",
    "enter",
    "shift+enter",
    "escape",
    "pageup",
    "pagedown",
    "backspace",
];

/// 浮在终端右下角的按钮：agent 的界面翻上去以后，一次回到最新的一屏。
fn latest_button(on_press: impl Fn() + 'static) -> impl IntoElement {
    button()
        .test_id("back-to-latest")
        .on_press(on_press)
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .px(px(12.0))
        .h(px(30.0))
        .rounded(px(15.0))
        .bg(move || theme().card)
        .border_1()
        .border_color(move || theme().border)
        .hover(|style| style.bg(move || theme().accent))
        .active(|style| style.opacity(0.7))
        .child(ui::glyph(Icon::ArrowDown, 13.0, || theme().foreground))
        .child(ui::body("回到最新").font_weight(FontWeight::MEDIUM))
}

/// 输入区上面的一句：上次操作没办成的原因，或对方没有允许输入。
fn problems(viewer: Viewer) -> impl IntoElement {
    let reason = move || {
        state::input_refusal()
            .or_else(|| viewer.notice.get())
            .or_else(|| {
                // 有确认框时先说怎么答复，这时的回车不是提交上一段。
                let typed = viewer.unsubmitted() && !viewer.confirming();
                typed.then(|| "文字已输入到会话里，但没有提交，请再按一次回车提交".to_owned())
            })
    };
    when(
        move || reason().is_some(),
        move || {
            view().items_center().px(px(24.0)).pt(px(8.0)).child(
                view().w_full().max_w(px(MEASURE)).child(
                    ui::problem(move || reason().unwrap_or_default()).test_id("session-problem"),
                ),
            )
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hint_says_where_the_keys_go() {
        let confirm = Some(Waiting::Confirm);
        assert_eq!(hint(Tab::Terminal, None, false, false), None);
        assert_eq!(
            hint(Tab::Terminal, None, false, true),
            Some("方向键、回车和 Esc 会直接发给会话")
        );
        assert_eq!(
            hint(Tab::Terminal, confirm, false, false),
            Some("正在等你确认：用上下键选好，按回车")
        );
        // 输入框里有字时，回车是发送，方向键是移动光标，都到不了确认框。
        assert_eq!(
            hint(Tab::Terminal, confirm, true, false),
            Some("正在等你确认：先清空输入框，或点一下终端，再用上下键和回车答复")
        );
        assert_eq!(
            hint(Tab::Terminal, confirm, true, true),
            Some("正在等你确认：用上下键选好，按回车")
        );
        // 对话里另有一条提示，点了转到终端。
        assert_eq!(hint(Tab::Conversation, confirm, false, false), None);
        assert_eq!(
            hint(Tab::Conversation, Some(Waiting::Answer), true, false),
            Some("正在等你回答，直接输入就行")
        );
    }

    #[test]
    fn zooming_stops_at_both_ends() {
        assert_eq!(zoomed(0, 1), 1);
        assert_eq!(zoomed(ZOOMS.1, 1), ZOOMS.1);
        assert_eq!(zoomed(ZOOMS.0, -1), ZOOMS.0);
    }
}
