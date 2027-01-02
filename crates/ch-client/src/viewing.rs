//! 看一个会话时的判断：先看哪一种内容、什么时候不换掉屏幕上的内容、发送以后怎么收尾。

use std::time::Duration;

use ch_proto::{AgentKind, ErrorCode, Response, Session};

use crate::outgoing_text;

/// 会话页上显示哪一种内容。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tab {
    Conversation,
    Terminal,
}

/// 会话停下来等用户，等的是什么。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waiting {
    /// 屏幕上有确认框，要在终端里按键答复。
    Confirm,
    /// agent 提了问题，直接发一句话就是回答。
    Answer,
}

/// 会话里跑的是不是会留对话记录的 agent。刚启动的要到第一次发话才写记录，在那之前也按有对话来显示。
pub fn keeps_record(session: &Session) -> bool {
    matches!(
        session.agent,
        Some(AgentKind::ClaudeCode | AgentKind::Codex)
    )
}

/// 有对话记录的会话先显示哪一种。对话比终端画面好读；屏幕上有确认框的留在终端，只有那里能答复。
pub fn opening_tab(waiting: Option<Waiting>) -> Tab {
    if waiting == Some(Waiting::Confirm) {
        Tab::Terminal
    } else {
        Tab::Conversation
    }
}

/// 确认框的选项显示出来以后，至少过这么久，回车才算答复。
///
/// 看清选项再按不会这么快；更快的是连点的第二下，局域网里它到的时候下一个确认框可能刚显示出来。
pub const CHOICES_SETTLE: Duration = Duration::from_millis(500);

/// 输入框右边的按钮这时是不是“回车”；不是就是“发送”。
///
/// 画面里开着确认框时，输入框里有字也是回车：这时文字发不进去，选好的选项要靠它提交。
/// 上一段文字已经输入到会话里、还没有提交(`unsubmitted`)时也是：先把它提交了，后写的不接在它后面一起发。
pub fn presses_enter(draft: &str, unsubmitted: bool, tab: Tab, waiting: Option<Waiting>) -> bool {
    draft.is_empty() || unsubmitted || (tab == Tab::Terminal && waiting == Some(Waiting::Confirm))
}

/// 用户正选着文字，先不换掉屏幕上的内容：一换，选区就没了，要复制的那几行也可能不见。
/// 会话等确认时照常换，按键答复要照着最新的选项。
pub fn holds_still(selecting: bool, waiting: Option<Waiting>) -> bool {
    selecting && waiting != Some(Waiting::Confirm)
}

/// 正在往上翻着看，这次读到的又只是最近的一段(`more`：上面还有)：不拿它换掉屏幕上的内容。
/// 最近的一段随新的输出往下挪，换上去的话，眼前那几行会不停地变。自己点的“加载更早”(`loaded`)不算。
pub fn keeps_reading(at_end: bool, more: bool, loaded: bool) -> bool {
    more && !at_end && !loaded
}

/// 画面滚动以后，还算不算停在最新的内容上(有新内容时跟着走)。
///
/// 只有往上挪了才算离开：内容分几次排完时，滚到最下面的通知可能晚到一步，那时下面又长出了一截，
/// 不是用户往上翻了。`was` 是滚动之前算不算，`near` 是现在离最下面够不够近，`before` 和 `now`
/// 是滚动前后离内容顶部多远。
pub fn still_at_end(was: bool, near: bool, before: f32, now: f32) -> bool {
    near || (was && now >= before)
}

/// 全屏看一张图片时它的宽和高：不变形，整张都看得到。`ratio` 是图片的宽除以高，`width`、`height` 是屏幕的。
pub fn fitted(ratio: f32, width: f32, height: f32) -> (f32, f32) {
    if ratio * height > width {
        (width, width / ratio)
    } else {
        (ratio * height, height)
    }
}

/// 发送成功以后输入框里该剩下什么。等应答期间接着写的内容要留着，`sent` 是已经发出去的那段；
/// 只是给上一段补提交时它是空的，输入框里的原样留着。
pub fn unsent(draft: &str, sent: &str) -> String {
    if sent.is_empty() {
        return draft.to_owned();
    }
    outgoing_text(draft)
        .strip_prefix(sent)
        .map_or_else(|| draft.to_owned(), str::to_owned)
}

/// Mac 是不是说这个会话已经不在了。
pub fn session_gone(result: &Result<Response, String>) -> bool {
    matches!(
        result,
        Ok(Response::Error {
            code: ErrorCode::SessionNotFound,
            ..
        })
    )
}

/// 一次输入没有办成时给用户看的原因；办成了为空。
pub fn failure(result: Result<Response, String>) -> Option<String> {
    match result {
        Ok(Response::Done | Response::Typed) => None,
        Ok(Response::Error { message, .. }) => Some(message),
        Ok(_) => Some("Mac 返回了无法识别的应答".to_owned()),
        Err(reason) => Some(reason),
    }
}

#[cfg(test)]
mod tests {
    use ch_proto::SessionState;

    use super::*;

    #[test]
    fn content_that_grows_below_does_not_count_as_scrolling_away() {
        // 刚滚到底，下面又排出了一截。
        assert!(still_at_end(true, false, 0.0, 2300.0));
        assert!(still_at_end(true, false, 2300.0, 2300.0));
        // 用户往上翻了。
        assert!(!still_at_end(true, false, 2300.0, 2200.0));
        // 正在往回翻，还没有到最下面。
        assert!(!still_at_end(false, false, 1000.0, 1200.0));
        assert!(still_at_end(false, true, 1000.0, 2300.0));
    }

    #[test]
    fn a_picture_fills_the_screen_without_being_stretched_or_cut() {
        // 横图顶到左右两边，竖的长图顶到上下两边。
        assert_eq!(fitted(2.0, 400.0, 800.0), (400.0, 200.0));
        assert_eq!(fitted(0.25, 400.0, 800.0), (200.0, 800.0));
    }

    #[test]
    fn a_fresh_agent_has_a_conversation_to_show_before_its_first_message() {
        let session = |agent: Option<AgentKind>| Session {
            surface_id: "S".to_owned(),
            workspace_id: "W".to_owned(),
            title: "终端".to_owned(),
            is_agent: agent.is_some(),
            agent,
            state: SessionState::Idle,
            question: false,
        };
        assert!(keeps_record(&session(Some(AgentKind::Codex))));
        assert!(keeps_record(&session(Some(AgentKind::ClaudeCode))));
        // 别的 agent 读不到记录；旧版的 Mac 不说是哪种。
        assert!(!keeps_record(&session(Some(AgentKind::Other))));
        assert!(!keeps_record(&session(None)));
    }

    #[test]
    fn the_content_holds_still_while_text_is_selected_unless_a_dialog_waits() {
        assert!(holds_still(true, None));
        assert!(holds_still(true, Some(Waiting::Answer)));
        assert!(!holds_still(true, Some(Waiting::Confirm)));
        assert!(!holds_still(false, None));
    }

    #[test]
    fn new_output_does_not_replace_the_lines_being_read() {
        assert!(keeps_reading(false, true, false));
        // 停在最下面要跟着走；自己点了加载更早；整屏都在手里(agent 的全屏界面，或已经全部加载)。
        assert!(!keeps_reading(true, true, false));
        assert!(!keeps_reading(false, true, true));
        assert!(!keeps_reading(false, false, false));
    }

    #[test]
    fn submitting_the_previous_text_leaves_the_draft_as_it_is() {
        // 用拼音写到一半时，里面有 iOS 分段用的 U+2006。
        assert_eq!(unsent("ni\u{2006}hao", ""), "ni\u{2006}hao");
    }

    #[test]
    fn what_was_typed_while_sending_stays_in_the_box() {
        assert_eq!(unsent("第一句", "第一句"), "");
        assert_eq!(unsent("第一句\n第二句", "第一句"), "\n第二句");
        // 拼音键盘留下的分段符不影响核对。
        assert_eq!(unsent("ni\u{2006}hao", "nihao"), "");
        // 等应答期间改成了别的内容：整段留着。
        assert_eq!(unsent("换一句", "第一句"), "换一句");
    }

    #[test]
    fn only_a_confirmation_opens_in_the_terminal() {
        assert_eq!(opening_tab(None), Tab::Conversation);
        assert_eq!(opening_tab(Some(Waiting::Answer)), Tab::Conversation);
        assert_eq!(opening_tab(Some(Waiting::Confirm)), Tab::Terminal);
    }

    #[test]
    fn a_dialog_can_be_answered_with_a_draft_left_in_the_input() {
        let confirm = Some(Waiting::Confirm);
        // 上一段只输入了没提交：先补回车，后写的留着。
        assert!(presses_enter("后写的话", true, Tab::Conversation, None));
        assert!(presses_enter("", false, Tab::Conversation, None));
        assert!(!presses_enter("没写完的话", false, Tab::Terminal, None));
        assert!(presses_enter("没写完的话", false, Tab::Terminal, confirm));
        // 看对话时看不到选中的是哪一项，不替用户提交。
        assert!(!presses_enter(
            "没写完的话",
            false,
            Tab::Conversation,
            confirm
        ));
        assert!(!presses_enter(
            "没写完的话",
            false,
            Tab::Terminal,
            Some(Waiting::Answer)
        ));
    }

    #[test]
    fn only_a_missing_session_counts_as_closed() {
        let error = |code| {
            Ok(Response::Error {
                code,
                message: String::new(),
            })
        };
        assert!(session_gone(&error(ErrorCode::SessionNotFound)));
        assert!(!session_gone(&error(ErrorCode::TooLarge)));
        assert!(!session_gone(&Ok(Response::Done)));
        assert!(!session_gone(&Err("连接已断开".to_owned())));
    }
}
