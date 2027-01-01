//! 快捷键盘的按键落在输入框里时怎么改文字。位置都按 UTF-16 数，和输入框报来的一致。

use ch_proto::Key;
use unicode_segmentation::UnicodeSegmentation;

/// 一个键对输入框里的文字做的改动。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edit {
    /// 在光标处写入，选中的文字换掉。
    Insert(&'static str),
    /// 删掉从第一个位置到第二个位置之间的文字；两个位置相同时没有可删的。
    Delete(u32, u32),
    /// 光标挪到这里。
    Move(u32),
}

/// `text` 里选中了 `start` 到 `end`(相同时只是光标，往回选的可以是反的)，按下 `key` 之后怎么改。
///
/// 输入框用不上的键返回空，应当发给会话。上下键按写下的换行走，不管一段话在屏幕上折成了几行。
pub fn edit(text: &str, start: u32, end: u32, key: Key) -> Option<Edit> {
    let stops = Stops::new(text);
    let (start, end) = (stops.at_most(start.min(end)), stops.at_most(start.max(end)));
    let selected = start != end;
    Some(match key {
        Key::ShiftEnter => Edit::Insert("\n"),
        Key::Backspace if selected => Edit::Delete(start, end),
        Key::Backspace => Edit::Delete(stops.before(start), start),
        Key::Left if selected => Edit::Move(start),
        Key::Left => Edit::Move(stops.before(start)),
        Key::Right if selected => Edit::Move(end),
        Key::Right => Edit::Move(stops.after(end)),
        Key::Up => Edit::Move(stops.above(start)),
        Key::Down => Edit::Move(stops.below(end)),
        _ => return None,
    })
}

/// 光标可以停的位置，从小到大。表情这类由几个字符拼成的算一个字，不会停在中间。
struct Stops {
    all: Vec<u32>,
    /// 各行开头的位置。
    lines: Vec<u32>,
}

impl Stops {
    fn new(text: &str) -> Self {
        let (mut at, mut all, mut lines) = (0, vec![0], vec![0]);
        for cluster in text.graphemes(true) {
            at += cluster.encode_utf16().count() as u32;
            all.push(at);
            if cluster.ends_with('\n') {
                lines.push(at);
            }
        }
        Self { all, lines }
    }

    fn end(&self) -> u32 {
        self.all.last().copied().unwrap_or(0)
    }

    /// 不超过 `at` 的最后一个位置。
    fn at_most(&self, at: u32) -> u32 {
        let next = self.all.partition_point(|&stop| stop <= at);
        self.all[next - 1]
    }

    fn before(&self, at: u32) -> u32 {
        let index = self.all.partition_point(|&stop| stop < at);
        self.all[index.saturating_sub(1)]
    }

    fn after(&self, at: u32) -> u32 {
        let index = self.all.partition_point(|&stop| stop <= at);
        self.all.get(index).copied().unwrap_or(at)
    }

    /// `at` 在第几行。
    fn line(&self, at: u32) -> usize {
        self.lines.partition_point(|&start| start <= at) - 1
    }

    /// 上一行的同一处；已经在第一行时是最前面。
    fn above(&self, at: u32) -> u32 {
        let line = self.line(at);
        match line.checked_sub(1) {
            Some(above) => self.on_line(above, at - self.lines[line]),
            None => 0,
        }
    }

    /// 下一行的同一处；已经在最后一行时是最后面。
    fn below(&self, at: u32) -> u32 {
        let line = self.line(at);
        if line + 1 < self.lines.len() {
            self.on_line(line + 1, at - self.lines[line])
        } else {
            self.end()
        }
    }

    /// 一行里往后数 `column` 的位置，这一行没有那么长时是行尾。
    fn on_line(&self, line: usize, column: u32) -> u32 {
        let last = match self.lines.get(line + 1) {
            Some(&next) => self.before(next),
            None => self.end(),
        };
        self.at_most((self.lines[line] + column).min(last))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backspace_deletes_the_selection_or_one_whole_character() {
        assert_eq!(
            edit("第一行", 3, 3, Key::Backspace),
            Some(Edit::Delete(2, 3))
        );
        assert_eq!(
            edit("第一行", 0, 2, Key::Backspace),
            Some(Edit::Delete(0, 2))
        );
        assert_eq!(
            edit("第一行", 0, 0, Key::Backspace),
            Some(Edit::Delete(0, 0))
        );
        // 一家三口的表情由五个字符拼成，占 8 个单位。
        assert_eq!(edit("好👨‍👩‍👧", 9, 9, Key::Backspace), Some(Edit::Delete(1, 9)));
    }

    #[test]
    fn a_selection_made_backwards_works_the_same() {
        // Android 上用外接键盘往左选，报来的两头是反的。
        for key in [Key::Backspace, Key::Left, Key::Right, Key::Up, Key::Down] {
            assert_eq!(edit("a😀bc\nde", 4, 1, key), edit("a😀bc\nde", 1, 4, key));
        }
        assert_eq!(
            edit("a😀bc", 4, 1, Key::Backspace),
            Some(Edit::Delete(1, 4))
        );
    }

    #[test]
    fn sideways_keys_move_the_caret_and_let_go_of_a_selection() {
        assert_eq!(edit("ab😀c", 4, 4, Key::Left), Some(Edit::Move(2)));
        assert_eq!(edit("ab😀c", 2, 2, Key::Right), Some(Edit::Move(4)));
        assert_eq!(edit("ab😀c", 1, 4, Key::Left), Some(Edit::Move(1)));
        assert_eq!(edit("ab😀c", 1, 4, Key::Right), Some(Edit::Move(4)));
        assert_eq!(edit("ab😀c", 0, 0, Key::Left), Some(Edit::Move(0)));
        assert_eq!(edit("ab😀c", 5, 5, Key::Right), Some(Edit::Move(5)));
    }

    #[test]
    fn up_and_down_keep_the_column_where_the_line_is_long_enough() {
        let text = "abcd\nx\n12345";
        assert_eq!(edit(text, 10, 10, Key::Up), Some(Edit::Move(6)));
        assert_eq!(edit(text, 6, 6, Key::Up), Some(Edit::Move(1)));
        assert_eq!(edit(text, 1, 1, Key::Up), Some(Edit::Move(0)));
        assert_eq!(edit(text, 3, 3, Key::Down), Some(Edit::Move(6)));
        assert_eq!(edit(text, 5, 5, Key::Down), Some(Edit::Move(7)));
        assert_eq!(edit(text, 9, 9, Key::Down), Some(Edit::Move(12)));
    }

    #[test]
    fn a_caret_past_the_text_counts_as_its_end_and_other_keys_are_not_for_the_input() {
        // 文字刚被清空时，记着的光标还是原来的位置。
        assert_eq!(edit("", 9, 9, Key::Backspace), Some(Edit::Delete(0, 0)));
        assert_eq!(edit("ab", 1, 1, Key::ShiftEnter), Some(Edit::Insert("\n")));
        for key in [Key::Escape, Key::Enter, Key::Digit1, Key::PageUp] {
            assert_eq!(edit("ab", 1, 1, key), None);
        }
    }
}
