//! 手机上一份会话的对话内容：把一页一页读到的条目拼起来。

use ch_proto::{ConversationItem, Speaker};

/// 一行合并后的工具调用最多显示多少个字符。
const MAX_ROW_CHARS: usize = 160;

/// 输入框里的文字发出去之前的整理。
///
/// 用拼音键盘输入、还没选字就点发送时，iOS 交出来的文字里带着它显示拼音分段用的 U+2006，这里去掉。
pub fn outgoing_text(draft: &str) -> String {
    draft.replace('\u{2006}', "")
}

/// 已经读到的对话内容。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Conversation {
    /// 条目，按时间先后。
    pub items: Vec<ConversationItem>,
    /// 再往前读时传给 Mac 的位置；没有更早的内容时为空。
    pub older: Option<u64>,
}

impl Conversation {
    /// 并入最新的一页。与已有内容重叠时只更新尾部，之前往前翻出来的内容保留；
    /// 接不上(离开期间新增超过一页)时只保留这一页。空页不改变任何内容。
    pub fn refresh(&mut self, page: Vec<ConversationItem>, next_before: Option<u64>) {
        let Some(first) = page.first() else {
            return;
        };
        match self.items.iter().position(|item| item.id == first.id) {
            Some(overlap) => self.items.truncate(overlap),
            None => {
                self.items.clear();
                self.older = next_before;
            }
        }
        self.items.extend(page);
    }

    /// 把更早的一页接到前面，返回界面上有没有多出行：整页都是工具调用时会并进最上面那一行，看着和没有加载一样。
    pub fn prepend(&mut self, page: Vec<ConversationItem>, next_before: Option<u64>) -> bool {
        let rows = self.rows().len();
        self.items.splice(0..0, page);
        self.older = next_before;
        self.rows().len() > rows
    }

    /// 界面上要显示的行。连续的工具调用合成一行，否则真实会话里满屏都是工具调用。
    pub fn rows(&self) -> Vec<ConversationRow> {
        let mut rows = Vec::new();
        let mut rest = self.items.as_slice();
        while let Some(first) = rest.first() {
            if first.speaker != Speaker::Tool {
                rows.push(ConversationRow {
                    key: first.id.clone(),
                    speaker: first.speaker,
                    text: first.text.clone(),
                    images: first.images.clone(),
                });
                rest = &rest[1..];
                continue;
            }
            let run = rest
                .iter()
                .take_while(|item| item.speaker == Speaker::Tool)
                .count();
            let steps: Vec<&str> = rest[..run].iter().map(|item| item.text.as_str()).collect();
            let text = match run {
                1 => first.text.clone(),
                _ => format!("{run} 步：{}", steps.join("、")),
            };
            rows.push(ConversationRow {
                // 这一串变长时标识跟着变，界面据此重画这一行。
                key: format!("{}+{run}", first.id),
                speaker: Speaker::Tool,
                text: match text.char_indices().nth(MAX_ROW_CHARS) {
                    Some((at, _)) => format!("{}…", &text[..at]),
                    None => text,
                },
                images: rest[..run]
                    .iter()
                    .flat_map(|item| item.images.iter().cloned())
                    .collect(),
            });
            rest = &rest[run..];
        }
        rows
    }
}

/// 界面上的一行：一句话，或一串连续的工具调用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationRow {
    /// 这一行的标识，内容变化时随之变化。
    pub key: String,
    /// 谁说的。
    pub speaker: Speaker,
    /// 文字。
    pub text: String,
    /// 这一行里的图片。
    pub images: Vec<String>,
}

#[cfg(test)]
mod tests {
    use ch_proto::Speaker;

    use super::*;

    fn item(id: &str) -> ConversationItem {
        ConversationItem {
            id: id.to_owned(),
            speaker: Speaker::User,
            text: format!("内容 {id}"),
            images: Vec::new(),
        }
    }

    fn ids(conversation: &Conversation) -> Vec<&str> {
        conversation
            .items
            .iter()
            .map(|item| item.id.as_str())
            .collect()
    }

    #[test]
    fn outgoing_text_drops_the_separators_of_unfinished_pinyin_input() {
        // 拼音键盘里还没选字的字母，iOS 用 U+2006 分隔显示。
        assert_eq!(outgoing_text("wai\u{2006}t"), "wait");
        assert_eq!(outgoing_text("git push 到远程"), "git push 到远程");
    }

    fn said(id: &str, speaker: Speaker, text: &str) -> ConversationItem {
        ConversationItem {
            id: id.to_owned(),
            speaker,
            text: text.to_owned(),
            images: Vec::new(),
        }
    }

    fn shown(conversation: &Conversation) -> Vec<(String, Speaker, String)> {
        conversation
            .rows()
            .into_iter()
            .map(|row| (row.key, row.speaker, row.text))
            .collect()
    }

    #[test]
    fn consecutive_tool_calls_become_one_row() {
        let conversation = Conversation {
            items: vec![
                said("10:0", Speaker::User, "改一下阈值"),
                said("20:0", Speaker::Assistant, "先看实现。"),
                said("20:1", Speaker::Tool, "读取 rate_limit.php"),
                said("30:0", Speaker::Tool, "编辑 rate_limit.php"),
                said("40:0", Speaker::Tool, "运行 phpunit"),
                said("50:0", Speaker::Assistant, "测试通过。"),
                said("50:1", Speaker::Tool, "运行 git push"),
            ],
            older: None,
        };

        assert_eq!(
            shown(&conversation),
            vec![
                ("10:0".to_owned(), Speaker::User, "改一下阈值".to_owned()),
                (
                    "20:0".to_owned(),
                    Speaker::Assistant,
                    "先看实现。".to_owned()
                ),
                (
                    "20:1+3".to_owned(),
                    Speaker::Tool,
                    "3 步：读取 rate_limit.php、编辑 rate_limit.php、运行 phpunit".to_owned()
                ),
                (
                    "50:0".to_owned(),
                    Speaker::Assistant,
                    "测试通过。".to_owned()
                ),
                (
                    "50:1+1".to_owned(),
                    Speaker::Tool,
                    "运行 git push".to_owned()
                ),
            ]
        );
    }

    #[test]
    fn a_row_carries_the_images_of_everything_in_it() {
        let with = |mut item: ConversationItem, images: &[&str]| {
            item.images = images.iter().map(|id| (*id).to_owned()).collect();
            item
        };
        let conversation = Conversation {
            items: vec![
                with(said("10:0", Speaker::User, "看这两张"), &["10:0", "10:1"]),
                said("20:0", Speaker::Tool, "读取 a.png"),
                with(said("30:0", Speaker::Tool, "图片"), &["30:0"]),
                said("40:0", Speaker::Tool, "读取 b.png"),
                with(said("50:0", Speaker::Tool, "图片"), &["50:0"]),
            ],
            older: None,
        };

        let images: Vec<_> = conversation
            .rows()
            .into_iter()
            .map(|row| row.images)
            .collect();

        assert_eq!(images, vec![vec!["10:0", "10:1"], vec!["30:0", "50:0"]]);
    }

    #[test]
    fn a_long_run_of_tool_calls_is_cut_short() {
        let conversation = Conversation {
            items: (0..80)
                .map(|n| {
                    said(
                        &format!("{n}:0"),
                        Speaker::Tool,
                        &format!("读取 file_{n:02}.rs"),
                    )
                })
                .collect(),
            older: None,
        };

        let rows = conversation.rows();

        assert_eq!(rows.len(), 1);
        assert!(
            rows[0]
                .text
                .starts_with("80 步：读取 file_00.rs、读取 file_01.rs")
        );
        assert!(rows[0].text.ends_with('…'));
        assert_eq!(rows[0].text.chars().count(), MAX_ROW_CHARS + 1);
    }

    #[test]
    fn first_page_fills_an_empty_conversation() {
        let mut conversation = Conversation::default();

        conversation.refresh(vec![item("30:0"), item("40:0")], Some(30));

        assert_eq!(ids(&conversation), vec!["30:0", "40:0"]);
        assert_eq!(conversation.older, Some(30));
    }

    #[test]
    fn newer_page_extends_the_tail_and_keeps_what_was_loaded_before() {
        let mut conversation = Conversation::default();
        conversation.refresh(vec![item("30:0"), item("40:0")], Some(30));
        conversation.prepend(vec![item("10:0"), item("20:0")], None);

        // 最新的一页往后挪了一条：与已有内容从 40:0 起重叠。
        conversation.refresh(vec![item("40:0"), item("50:0"), item("50:1")], Some(40));

        assert_eq!(
            ids(&conversation),
            vec!["10:0", "20:0", "30:0", "40:0", "50:0", "50:1"]
        );
        assert_eq!(conversation.older, None);
    }

    #[test]
    fn a_page_that_no_longer_overlaps_replaces_everything() {
        let mut conversation = Conversation::default();
        conversation.refresh(vec![item("30:0"), item("40:0")], None);

        // 离开期间新增的内容超过一页：中间有缺口，只保留最新的一页。
        conversation.refresh(vec![item("900:0"), item("910:0")], Some(900));

        assert_eq!(ids(&conversation), vec!["900:0", "910:0"]);
        assert_eq!(conversation.older, Some(900));
    }

    #[test]
    fn an_empty_page_changes_nothing() {
        let mut conversation = Conversation::default();
        conversation.refresh(vec![item("30:0")], Some(30));

        conversation.refresh(Vec::new(), None);

        assert_eq!(ids(&conversation), vec!["30:0"]);
        assert_eq!(conversation.older, Some(30));
    }

    #[test]
    fn a_page_of_nothing_but_tool_calls_adds_no_row() {
        let step = |id: &str| said(id, Speaker::Tool, "运行 make");
        let mut conversation = Conversation::default();
        conversation.refresh(vec![step("50:0"), item("60:0")], Some(50));

        assert!(!conversation.prepend(vec![step("30:0"), step("40:0")], Some(30)));
        assert!(!conversation.prepend(Vec::new(), Some(20)));
        assert!(conversation.prepend(vec![item("10:0"), step("20:0")], None));
        assert_eq!(conversation.rows().len(), 3);
    }

    #[test]
    fn older_page_goes_in_front() {
        let mut conversation = Conversation::default();
        conversation.refresh(vec![item("30:0")], Some(30));

        conversation.prepend(vec![item("10:0"), item("20:0")], Some(10));

        assert_eq!(ids(&conversation), vec!["10:0", "20:0", "30:0"]);
        assert_eq!(conversation.older, Some(10));
    }
}
