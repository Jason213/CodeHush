//! 从 Codex 的记录里看它有没有提问在等用户回答。
//!
//! cmux 不上报 Codex 的提问(它的文档写明，提问留在 Codex 自己的界面里)；Codex 提问以后还会接着工作，
//! 问题收在输入框上方的一行里，屏幕上也没有对话框。提问和回答都写在记录里，所以从记录得知。

use std::fs::File;
use std::io::{self, BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::transcript::{CodexItem, CodexRecord, question_replies};

/// 跟着一份 Codex 记录往下读，记住还没有回答的提问。
pub(crate) struct OpenQuestions {
    path: PathBuf,
    /// 读到了文件的什么位置，总是一行的开头。
    offset: u64,
    /// 还没有回答的问题：提问那条信息的标识，和它是其中第几个。
    open: Vec<(String, usize)>,
}

impl OpenQuestions {
    /// 从头读起。
    pub(crate) fn new(path: PathBuf) -> Self {
        Self {
            path,
            offset: 0,
            open: Vec::new(),
        }
    }

    /// 正在读的记录文件。
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// 是不是有提问在等回答。
    pub(crate) fn any(&self) -> bool {
        !self.open.is_empty()
    }

    /// 读完上次之后新写进来的行。
    ///
    /// # 错误
    /// 文件不存在或无法读取时返回错误，已经读到的仍然有效。
    pub(crate) fn catch_up(&mut self) -> io::Result<()> {
        let mut file = File::open(&self.path)?;
        file.seek(SeekFrom::Start(self.offset))?;
        let mut reader = BufReader::new(file);
        let mut line = Vec::new();
        loop {
            line.clear();
            reader.read_until(b'\n', &mut line)?;
            // 读完了；末尾没写完的半行留给下一次。
            if line.last() != Some(&b'\n') {
                return Ok(());
            }
            self.offset += line.len() as u64;
            if let Ok(record) = serde_json::from_slice::<CodexRecord>(&line) {
                self.note(record);
            }
        }
    }

    fn note(&mut self, record: CodexRecord) {
        match (record.payload.kind.as_str(), record.payload.item) {
            // 用户打断了 Codex，提问随之收起。
            ("turn_aborted", _) => self.open.clear(),
            ("item_completed", Some(item)) => match item.kind.as_str() {
                "AgentMessage" => {
                    let asked = item.questions.map_or(0, |questions| questions.len());
                    self.open
                        .extend((0..asked).map(|index| (item.id.clone(), index)));
                }
                "UserMessage" => self.answered(&item),
                _ => {}
            },
            _ => {}
        }
    }

    /// 用户说话了。逐个回答的，划掉答过的那几个；直接说别的，Codex 会收起全部提问，按那句话往下做。
    fn answered(&mut self, item: &CodexItem) {
        for block in &item.content {
            let Some(replies) = question_replies(&block.text) else {
                self.open.clear();
                return;
            };
            for reply in replies {
                self.open.retain(|asked| reply.question != *asked);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use serde_json::{Value, json};

    use super::*;

    fn item(item: Value) -> String {
        let payload = json!({"type": "item_completed", "turn_id": "u1", "item": item});
        format!("{}\n", json!({"type": "event_msg", "payload": payload}))
    }

    fn user(text: &str) -> String {
        item(json!({"type": "UserMessage", "id": "m", "content": [{"type": "text", "text": text}]}))
    }

    /// 一次提 `count` 个问题。
    fn ask(id: &str, count: usize) -> String {
        let questions =
            vec![json!({"title": "先改哪一边？", "options": ["接口", "页面"]}); count];
        item(json!({
            "type": "AgentMessage", "id": id, "phase": "final_answer", "delivery": "async",
            "content": [{"type": "text", "text": "先改哪一边？"}], "questions": questions,
        }))
    }

    /// 在 Codex 的提问界面里回答第 `index` 个问题。
    fn reply(id: &str, index: usize) -> String {
        let question = json!(["request_user_input_async", id, index]).to_string();
        let replies =
            json!([{"answer": "接口", "question": "先改哪一边？", "questionItemId": question}]);
        user(&format!(
            "<send_user_message_question_reply>\n{replies}\n</send_user_message_question_reply>"
        ))
    }

    /// 依次写入各段内容，每写一段读一次，返回每次读完之后有没有提问在等回答。
    fn after_each(parts: &[&str]) -> Vec<bool> {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        let mut questions = OpenQuestions::new(file.path().to_owned());
        parts
            .iter()
            .map(|part| {
                file.write_all(part.as_bytes()).unwrap();
                questions.catch_up().unwrap();
                questions.any()
            })
            .collect()
    }

    #[test]
    fn a_question_waits_until_it_is_answered() {
        let working = item(json!({"type": "CommandExecution", "id": "c", "command": ["ls"]}));
        let said = item(
            json!({"type": "AgentMessage", "id": "a", "content": [{"type": "text", "text": "先看代码。"}]}),
        );

        assert_eq!(
            after_each(&[
                &user("改一下导出"),
                &said,
                &ask("call_1", 1),
                &working,
                &reply("call_1", 0),
            ]),
            vec![false, false, true, true, false]
        );
    }

    #[test]
    fn each_of_several_questions_needs_its_own_answer() {
        assert_eq!(
            after_each(&[
                &ask("call_1", 2),
                &reply("call_1", 0),
                &ask("call_2", 1),
                &reply("call_1", 1),
                &reply("call_2", 0),
            ]),
            vec![true, true, true, true, false]
        );
    }

    #[test]
    fn saying_something_else_or_interrupting_ends_the_wait() {
        let interrupted = format!(
            "{}\n",
            json!({"type": "event_msg", "payload": {"type": "turn_aborted", "reason": "interrupted"}})
        );

        assert_eq!(
            after_each(&[&ask("call_1", 2), &user("都按你说的来")]),
            vec![true, false]
        );
        assert_eq!(
            after_each(&[&ask("call_1", 1), &interrupted]),
            vec![true, false]
        );
    }

    #[test]
    fn a_question_nobody_answered_still_waits_after_codex_stops() {
        let done = format!(
            "{}\n",
            json!({"type": "event_msg", "payload": {"type": "task_complete", "turn_id": "u1"}})
        );

        assert_eq!(after_each(&[&ask("call_1", 1), &done]), vec![true, true]);
    }

    #[test]
    fn a_line_still_being_written_is_read_once_it_is_whole() {
        let question = ask("call_1", 1);
        let (head, tail) = question.split_at(question.len() / 2);

        assert_eq!(after_each(&[head, tail]), vec![false, true]);
    }
}
