//! 请占满整屏的 agent 界面翻页，以及一次读多少行终端画面。

use ch_proto::{Key, MAX_TERMINAL_LINES, Request};

use crate::screen::{says_more_below, turned};

/// 平时读取的终端行数。
pub const LINES: u32 = 200;
/// 往上翻到顶时，每加载一次多读这么多行。
const MORE_LINES: u32 = 600;
/// 回到最新时比翻上去的多翻这么多页：看的这一阵子里可能又有新的输出，已经在最下面时多翻的不起作用。
const SPARE_PAGES: u32 = 3;
/// “回到最新”翻完还没到时，接着每轮翻这么多页：看的这一阵子里新的输出比 [`SPARE_PAGES`] 还多。
const CHASE_PAGES: u32 = 20;
/// 最多接着翻这么多轮，免得认错了那行字、画面又一直在变时停不下来。
const CHASES: u32 = 5;

/// 请占满整屏的 agent 界面翻页。cmux 手里只有它眼前的一屏，更早的内容要它自己翻出来。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Turn {
    /// 往上一页。
    Up,
    /// 一直翻到最新的一屏。
    Latest,
}

/// agent 的界面翻上去了几页。页数按会话收下的翻页键算，画面只用来判断是不是翻到头了：
/// 一次翻页没读到结果又点了“回到最新”时，中间的画面看不到。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Paging {
    /// 已经请 agent 翻页、还没读到结果的次数。
    pub pending: u32,
    /// 翻之前的画面，连着翻几次时是第一次之前的；没有画面时为空。
    before: Option<String>,
    /// 等着的都是同一种时是哪一种；两种都有时为空，画面没变也不说明翻到头了。
    only: Option<Turn>,
    /// 有翻页键没送到，比如正好断线。
    pub failed: bool,
    /// 按收下的键算，现在翻上去了几页，是个大概的数：到顶以后再翻也算在内，会多；在电脑上也翻了页，
    /// 或者窗口变矮、一页比原来短，会少，所以还要看 [`marked`](Self::marked)。
    pub up: u32,
    /// 上一次读到结果时翻上去了几页。
    pub shown: u32,
    /// 上一次读到的画面自己写着还没到最新。只说明现在，不记到页数里：在电脑上翻回去以后就没有了。
    pub marked: bool,
    /// 屏幕上是接起来的几页。这时不跟着 Mac 上的画面更新，回到最新以后才换掉。
    pub joined: bool,
    /// 已经翻到最早的一屏了。
    topped: bool,
    /// 已经请过 agent 回到最新。没成时等用户再点，不跟着定时刷新一遍遍地发键。
    pub recalled: bool,
    /// 正在回到最新时，翻完还没到、接着翻到了第几轮，刚点下去是 0；没有在回时为空。
    chase: Option<u32>,
}

impl Paging {
    /// 回到一个会话，上次离开时翻上去了 `up` 页。
    pub fn resumed(up: u32) -> Self {
        Self {
            up,
            shown: up,
            ..Self::default()
        }
    }

    /// 要翻页了，`screen` 是现在的画面，还没有读到时为空。
    pub fn start(&mut self, turn: Turn, screen: String) {
        self.recalled = turn == Turn::Latest;
        self.chase = (turn == Turn::Latest).then(|| self.chase.unwrap_or_default());
        if self.pending == 0 {
            self.before = (!screen.is_empty()).then_some(screen);
            self.only = Some(turn);
        } else if self.only != Some(turn) {
            self.only = None;
        }
        self.pending += 1;
    }

    /// 会话收下了一次翻页键。
    pub fn pressed(&mut self, turn: Turn) {
        self.up = match turn {
            Turn::Up => self.up + 1,
            Turn::Latest => self.up.saturating_sub(1),
        };
    }

    /// 要按几次翻页键。
    pub fn presses(&self, turn: Turn) -> u32 {
        let left = self.up + self.pending;
        match turn {
            Turn::Up => 1,
            Turn::Latest if self.falls_short() => left + CHASE_PAGES,
            Turn::Latest => left + SPARE_PAGES,
        }
    }

    /// 已经在回到最新，正等着这一批翻完。
    pub fn heading_down(&self) -> bool {
        self.pending > 0 && self.chase.is_some()
    }

    /// 不再接着翻到最新：用户做了别的。
    pub fn stay(&mut self) {
        self.chase = None;
    }

    /// “回到最新”翻完了，画面上却写着还没到：要接着翻。
    pub fn falls_short(&self) -> bool {
        self.pending == 0 && self.chase.is_some()
    }

    /// agent 还停在手机翻到的地方，屏幕上却没有接着看：离开过这一页、看过对话，或者按过别的键。
    pub fn stranded(&self) -> bool {
        self.up > 0 && !self.joined && !self.recalled && self.pending == 0
    }

    /// 手指滑到离顶不远(`top`)或最下面(`end`)时，要不要接着翻。`confirming` 是有确认框，这时不替用户翻。
    pub fn on_reaching(&self, top: bool, end: bool, confirming: bool) -> Option<Turn> {
        if self.pending > 0 || confirming {
            None
        } else if top && self.joined && !self.topped {
            Some(Turn::Up)
        } else {
            (end && self.away()).then_some(Turn::Latest)
        }
    }

    /// 重新看终端：不再停在接起来的几页上。
    pub fn look_afresh(&mut self) {
        (self.joined, self.recalled) = (false, false);
    }

    /// 现在是不是翻上去了：按键算出来是，或者画面上这样写着。
    pub fn away(&self) -> bool {
        self.shown > 0 || self.marked
    }

    /// 读到了画面，记下上面写没写还没到最新。
    pub fn saw(&mut self, screen: &str) {
        if self.pending > 0 {
            return;
        }
        self.marked = says_more_below(screen);
    }

    /// 翻页后读到了结果，`screen` 是读到的画面，没读到或正在看对话时为空。返回是不是翻到了新的一屏。
    pub fn landed(&mut self, turn: Turn, screen: Option<&str>) -> bool {
        self.pending -= 1;
        if self.pending > 0 {
            return false;
        }
        let failed = std::mem::take(&mut self.failed);
        let moved = match (self.before.take(), screen) {
            (Some(before), Some(screen)) => turned(&before, screen),
            _ => true,
        };
        // 画面不再动就是到头了，那行字多半是正文里的。
        let short = moved && !failed && screen.is_some_and(says_more_below);
        self.chase = self
            .chase
            .filter(|&round| short && round < CHASES)
            .map(|round| round + 1);
        if !moved && !failed && self.only.is_some() {
            // 翻到头了：往上时这几次不算，往下时已经是最新的。
            self.up = if turn == Turn::Up { self.shown } else { 0 };
        } else if turn == Turn::Latest && screen.is_none() {
            // 没看到画面，不知道到没到，当作还差一页。
            self.up = self.up.max(1);
        }
        self.shown = self.up;
        let settled = !failed && (moved || turn == Turn::Latest);
        self.topped = turn == Turn::Up && !failed && !moved;
        // 还要接着翻到最新的，等到了再换，免得屏幕上一屏一屏地闪过去。
        if settled && !self.falls_short() {
            self.joined = turn == Turn::Up && screen.is_some();
        }
        settled
    }
}

/// 会话收下这次输入以后，翻上去的 agent 会不会自己回到最新的一屏。
///
/// 在 Codex 0.180.0 上实测：提交文字、回车和 Esc 会，方向键和换行不会。
pub fn returns_to_latest(request: &Request) -> bool {
    matches!(
        request,
        Request::SendText { .. }
            | Request::SendKey {
                key: Key::Enter | Key::Escape,
                ..
            }
    )
}

/// 再往上加载一次时该要多少行。
pub fn more_lines(lines: u32) -> u32 {
    (lines + MORE_LINES).min(MAX_TERMINAL_LINES)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screen_that_is_scrolled_back_keeps_the_way_back() {
        let back = "更早的回答\n\n   ↓ Back to bottom · esc\n› Ask Codex to do anything";
        // 按键算已经回到最新，画面上写着还没有：在电脑上也翻了页，或者窗口变矮了。
        let mut pages = Paging::default();
        pages.saw(back);
        assert!(pages.away());
        assert_eq!(pages.presses(Turn::Latest), SPARE_PAGES);
        // 算出来的页数更多时照旧。
        let mut pages = Paging::resumed(4);
        pages.saw(back);
        assert_eq!((pages.up, pages.shown), (4, 4));
        // 正在等翻页的结果，中间的画面不算。
        let mut pages = Paging::default();
        pages.start(Turn::Latest, back.to_owned());
        pages.saw(back);
        assert!(!pages.away());
    }

    #[test]
    fn joined_pages_stay_until_the_agent_is_back_at_the_latest() {
        let back = |line: &str| format!("{line}\n\n   ↓ Back to bottom · esc\n› Ask Codex");
        let latest = "最新的回答\n\n› Ask Codex";
        let up = |pages: &mut Paging, from: &str, to: &str| {
            pages.start(Turn::Up, from.to_owned());
            pages.pressed(Turn::Up);
            pages.landed(Turn::Up, Some(to))
        };
        let mut pages = Paging::default();
        assert!(up(&mut pages, latest, &back("第一屏")));
        assert!(pages.joined && !pages.topped && !pages.stranded());
        // 滑到两头时接着翻；有确认框时不替用户翻。
        assert_eq!(pages.on_reaching(true, false, false), Some(Turn::Up));
        assert_eq!(pages.on_reaching(false, true, false), Some(Turn::Latest));
        assert_eq!(pages.on_reaching(false, false, false), None);
        assert_eq!(pages.on_reaching(true, false, true), None);
        assert_eq!(pages.on_reaching(false, true, true), None);
        // 翻不动了：到顶了，接起来的还在。
        assert!(!up(&mut pages, &back("第一屏"), &back("第一屏")));
        assert!(pages.joined && pages.topped);
        // 还没翻到最新时先不换，到了再换。
        pages.start(Turn::Latest, back("第一屏"));
        pages.pressed(Turn::Latest);
        pages.landed(Turn::Latest, Some(&back("第二屏")));
        assert!(pages.joined && !pages.topped);
        pages.start(Turn::Latest, back("第二屏"));
        pages.landed(Turn::Latest, Some(latest));
        assert!(!pages.joined && !pages.stranded());
        // 离开以后再回来，或者翻的时候转去看对话了：agent 还停在上面，要请它回来。
        assert!(Paging::resumed(2).stranded());
        pages.start(Turn::Up, latest.to_owned());
        pages.pressed(Turn::Up);
        pages.landed(Turn::Up, None);
        assert!(!pages.joined && pages.stranded());
        // 回到最新的途中转去看对话，没看到到没到：回来以后再翻一次。
        let mut pages = Paging::resumed(1);
        pages.start(Turn::Latest, back("第一屏"));
        pages.pressed(Turn::Latest);
        pages.landed(Turn::Latest, None);
        assert!(pages.away());
        // 只请一次：一直读不到画面时，不能每次刷新都再发一批键。切回终端才算另一次。
        assert!(!pages.stranded());
        pages.look_afresh();
        assert!(pages.stranded());
        // 在电脑上翻走的不归手机管。
        let mut pages = Paging::default();
        pages.saw(&back("第一屏"));
        assert!(pages.away() && !pages.stranded());
    }

    #[test]
    fn going_to_the_latest_page_keeps_turning_until_it_is_there() {
        let back = |line: &str| {
            format!(
                "{line}\n\n   New activity · ↓ Back to bottom · esc\n› Ask Codex to do anything"
            )
        };
        let latest = "最新的回答\n\n› Ask Codex to do anything";
        // 翻上去两页，看的这一阵子里又多出很多输出：按记的页数翻完，画面上写着还没到，就接着翻。
        let mut pages = Paging::resumed(2);
        pages.start(Turn::Latest, back("第一屏"));
        for _ in 0..2 + SPARE_PAGES {
            pages.pressed(Turn::Latest);
        }
        assert!(pages.landed(Turn::Latest, Some(&back("第二屏"))));
        assert!(pages.falls_short());
        let more = pages.presses(Turn::Latest);
        assert!(more > SPARE_PAGES, "{more}");
        // 到了就停。
        pages.start(Turn::Latest, back("第二屏"));
        assert!(!pages.falls_short());
        assert!(pages.landed(Turn::Latest, Some(latest)));
        assert!(!pages.falls_short());
        assert_eq!(pages.presses(Turn::Latest), SPARE_PAGES);
        // 画面不再动，那行字多半是正文里的：不接着按。
        let mut pages = Paging::default();
        pages.start(Turn::Latest, back("不动"));
        pages.landed(Turn::Latest, Some(&back("不动")));
        assert!(!pages.falls_short());
        // 键没有送到、正在看对话，都不接着按。
        let mut pages = Paging::resumed(2);
        pages.start(Turn::Latest, back("第一屏"));
        pages.failed = true;
        pages.landed(Turn::Latest, Some(&back("第二屏")));
        assert!(!pages.falls_short());
        pages.start(Turn::Latest, back("第三屏"));
        pages.landed(Turn::Latest, None);
        assert!(!pages.falls_short());
        // 一直到不了也有个头，之后再点从头来。
        let mut pages = Paging::default();
        let mut rounds = 0;
        for n in 0..100 {
            pages.start(Turn::Latest, back(&format!("{n}")));
            pages.landed(Turn::Latest, Some(&back(&format!("{}", n + 1))));
            if !pages.falls_short() {
                break;
            }
            rounds += 1;
        }
        assert_eq!(rounds, CHASES);
        assert_eq!(pages.presses(Turn::Latest), SPARE_PAGES);
    }

    #[test]
    fn going_to_the_latest_page_is_one_errand() {
        let back =
            |line: &str| format!("{line}\n\n   ↓ Back to bottom · esc\n› Ask Codex to do anything");
        // 从点下去到停下来都算一次，这期间再点不再多发一批。
        let mut pages = Paging::resumed(1);
        assert!(!pages.heading_down());
        pages.start(Turn::Latest, back("第一屏"));
        assert!(pages.heading_down());
        pages.landed(Turn::Latest, Some(&back("第二屏")));
        assert!(pages.falls_short());
        pages.start(Turn::Latest, back("第二屏"));
        assert!(pages.heading_down());
        pages.landed(Turn::Latest, Some("最新的回答"));
        assert!(!pages.heading_down());
        // 往上翻还没读到结果时点，照样算数。
        let mut pages = Paging::default();
        pages.start(Turn::Up, "最新".to_owned());
        assert!(!pages.heading_down());
        pages.start(Turn::Latest, "最新".to_owned());
        pages.landed(Turn::Up, Some(&back("第一屏")));
        assert!(pages.heading_down());
        // 途中又往上翻、提交了文字，就不再接着翻，之后还能再点。
        let mut pages = Paging::resumed(1);
        pages.start(Turn::Latest, back("第一屏"));
        pages.start(Turn::Up, back("第一屏"));
        assert!(!pages.heading_down());
        let mut pages = Paging::resumed(1);
        pages.start(Turn::Latest, back("第一屏"));
        pages.stay();
        pages.landed(Turn::Latest, Some(&back("第二屏")));
        assert!(!pages.falls_short() && !pages.heading_down());
    }

    #[test]
    fn coming_back_on_the_computer_leaves_nothing_behind() {
        let latest = "最新的回答\n\n› Ask Codex to do anything";
        // 手机一次也没有按过翻页键，在电脑上翻走，又在电脑上翻回来。
        let mut pages = Paging::default();
        pages.saw("更早的回答\n\n   ↓ Back to bottom · esc\n› Ask Codex to do anything");
        pages.saw(latest);
        assert!(!pages.away());
        assert_eq!(pages, Paging::default());
        // 手机翻上去的几页，不因为一次没有看到那行字就忘掉。
        let mut pages = Paging::resumed(2);
        pages.saw(latest);
        assert!(pages.away());
    }

    #[test]
    fn only_submitting_and_escape_bring_a_paged_agent_back_to_the_latest() {
        let press = |key| Request::SendKey {
            surface_id: "S".to_owned(),
            workspace_id: "W".to_owned(),
            key,
        };
        for key in [Key::Enter, Key::Escape] {
            assert!(returns_to_latest(&press(key)), "{key:?}");
        }
        for key in [Key::Up, Key::Down, Key::ShiftEnter] {
            assert!(!returns_to_latest(&press(key)), "{key:?}");
        }
        assert!(returns_to_latest(&Request::SendText {
            surface_id: "S".to_owned(),
            workspace_id: "W".to_owned(),
            text: "好".to_owned(),
            submit: true,
        }));
    }

    #[test]
    fn quick_page_presses_are_all_counted() {
        let mut pages = Paging::default();
        // 两次键都在第一次读屏之前到了会话里，两次读到的是同一屏。
        pages.start(Turn::Up, "最新".to_owned());
        pages.start(Turn::Up, "最新".to_owned());
        pages.pressed(Turn::Up);
        pages.pressed(Turn::Up);
        assert!(!pages.landed(Turn::Up, Some("更早")));
        assert!(pages.landed(Turn::Up, Some("更早")));
        assert_eq!(pages.shown, 2);
    }

    #[test]
    fn a_page_still_counts_after_switching_to_the_conversation() {
        let mut pages = Paging::default();
        pages.start(Turn::Up, "最新".to_owned());
        pages.pressed(Turn::Up);
        pages.landed(Turn::Up, None);
        assert_eq!(pages.shown, 1);
    }

    #[test]
    fn reaching_either_end_corrects_the_count() {
        // 只有一屏，没有更早的可翻：不出现“回到最新”，画面也不动。
        let mut pages = Paging::default();
        pages.start(Turn::Up, "最新".to_owned());
        pages.pressed(Turn::Up);
        assert!(!pages.landed(Turn::Up, Some("最新")));
        assert_eq!(pages.shown, 0);
        // 页数记多了，其实已经在最新的一屏：再点一次“回到最新”，画面没变也算回到了。
        let mut pages = Paging {
            up: 3,
            shown: 3,
            ..Paging::default()
        };
        pages.start(Turn::Latest, "最新".to_owned());
        pages.pressed(Turn::Latest);
        assert!(pages.landed(Turn::Latest, Some("最新")));
        assert_eq!(pages.shown, 0);
    }

    #[test]
    fn turning_twice_at_the_top_leaves_the_screen_where_it_is() {
        let mut pages = Paging {
            up: 3,
            shown: 3,
            ..Paging::default()
        };
        pages.start(Turn::Up, "最早".to_owned());
        pages.start(Turn::Up, "最早".to_owned());
        pages.pressed(Turn::Up);
        pages.pressed(Turn::Up);
        assert!(!pages.landed(Turn::Up, Some("最早")));
        assert!(!pages.landed(Turn::Up, Some("最早")));
        assert_eq!(pages.shown, 3);
    }

    #[test]
    fn turning_both_ways_at_once_proves_nothing_about_the_ends() {
        let mut pages = Paging {
            up: 2,
            shown: 2,
            ..Paging::default()
        };
        pages.start(Turn::Latest, "更早".to_owned());
        pages.start(Turn::Up, "更早".to_owned());
        pages.pressed(Turn::Latest);
        pages.pressed(Turn::Up);
        assert!(!pages.landed(Turn::Latest, Some("更早")));
        assert!(!pages.landed(Turn::Up, Some("更早")));
        assert_eq!(pages.shown, 2);
    }

    #[test]
    fn going_back_before_the_page_arrives_ends_at_the_latest() {
        let mut pages = Paging::default();
        pages.start(Turn::Up, "最新".to_owned());
        pages.start(Turn::Latest, "最新".to_owned());
        pages.pressed(Turn::Up);
        pages.pressed(Turn::Latest);
        assert!(!pages.landed(Turn::Up, Some("最新")));
        assert!(pages.landed(Turn::Latest, Some("最新")));
        assert_eq!(pages.shown, 0);
    }

    #[test]
    fn going_to_the_latest_page_can_be_retried_when_the_keys_did_not_arrive() {
        let mut pages = Paging {
            up: 2,
            shown: 2,
            ..Paging::default()
        };
        // 断线时点的，键没送到；读屏时已经连回来，看到的还是原来那一屏。
        pages.start(Turn::Latest, "更早".to_owned());
        pages.failed = true;
        assert!(!pages.landed(Turn::Latest, Some("更早")));
        assert_eq!(pages.shown, 2);
        pages.start(Turn::Latest, "更早".to_owned());
        for _ in 0..5 {
            pages.pressed(Turn::Latest);
        }
        assert!(pages.landed(Turn::Latest, Some("最新")));
        assert_eq!(pages.shown, 0);
    }

    #[test]
    fn asking_for_more_lines_stops_at_what_the_mac_gives() {
        assert_eq!(more_lines(200), 800);
        assert_eq!(more_lines(1400), 2000);
        assert_eq!(more_lines(2000), 2000);
    }
}
