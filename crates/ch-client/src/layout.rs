//! 终端画面怎么排进比 Mac 窄的地方：分成能折行的和不能折的几块，并算出各占几格、折成几行。
//!
//! 这里只管文字，不涉及界面框架。

use std::collections::HashMap;

use crate::screen::Passage;

/// 比这更宽的行在手机竖屏上可能放不下，要排成会折行的样子。常见手机一行放得下 50 到 60 格。
const NARROW: usize = 40;
/// 折下来的部分最多缩进这么多格，再深就只剩窄窄一条，不如照常折行。
const DEEP: usize = 16;
/// 连着这么多个横线字符，就当作一条横线。
const LONG_RULE: usize = 20;
/// 横线两边的文字最多这么宽，才放得进同一行。
const RULE_TITLE: usize = 30;

/// 画横线用的字符。
const RULES: [char; 7] = ['─', '━', '═', '╌', '-', '=', '_'];
/// 表格每一行开头的边框。
const EDGES: [char; 16] = [
    '│', '┃', '║', '┌', '├', '└', '┏', '┣', '┗', '╔', '╠', '╚', '╭', '╰', '|', '+',
];
/// 两栏之间的框线交点，只有表格里才有：确认框和目录树没有。
const JUNCTIONS: [char; 15] = [
    '┬', '┼', '┴', '┳', '╋', '┻', '╦', '╬', '╩', '╤', '╪', '╧', '╥', '╫', '╨',
];

/// 排版后的一块，块与块上下相接。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Block {
    /// 连着的几行，放不下时照常折行。
    Lines(String),
    /// 放不下的一行：`lead` 是缩进和列表记号，`rest` 折下来的部分和自己的开头对齐，不回到最左边。
    Hanging { lead: String, rest: String },
    /// 一条横线，不管多长只占一行，两边的文字留着。
    Rule {
        before: String,
        line: String,
        after: String,
    },
    /// 带框线的表格，折了就看不懂，保持原样单独左右滑。
    Table(String),
}

/// 把一段画面排成适合窄屏宽度的几块。
pub fn blocks(text: &str) -> Vec<Block> {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut blocks = Vec::new();
    let mut plain: Vec<String> = Vec::new();
    // 到这一行为止已经看过，里面没有表格。大段的代码差异每行都以加号开头，不能每行都重看一遍。
    let mut checked = 0;
    let mut at = 0;
    while at < lines.len() {
        let mut rows = 0;
        if at >= checked {
            let (framed, table) = framed_rows(&lines[at..]);
            checked = at + framed;
            if table {
                rows = framed;
            }
        }
        let block = if rows > 0 {
            Block::Table(lines[at..at + rows].join("\n"))
        } else if cells(lines[at]) <= NARROW {
            plain.push(lines[at].to_owned());
            at += 1;
            continue;
        } else if let Some(rule) = rule(lines[at]) {
            rule
        } else {
            let line = shorter_rules(lines[at]);
            let (lead, rest) = line.split_at(lead(&line));
            if lead.is_empty() {
                plain.push(line);
                at += 1;
                continue;
            }
            Block::Hanging {
                lead: lead.to_owned(),
                rest: rest.to_owned(),
            }
        };
        if !plain.is_empty() {
            blocks.push(Block::Lines(plain.join("\n")));
            plain.clear();
        }
        blocks.push(block);
        at += rows.max(1);
    }
    if !plain.is_empty() {
        blocks.push(Block::Lines(plain.join("\n")));
    }
    blocks
}

/// 一段文字在终端里占多少格：中文和全角符号占两格。
pub fn cells(text: &str) -> usize {
    text.chars().map(width).sum()
}

/// 一个字符占多少格。
fn width(c: char) -> usize {
    match c {
        // 状态栏主题用的私有图标，一格。
        '\u{e000}'..='\u{f8ff}' => 1,
        '\u{2e80}'.. => 2,
        _ => 1,
    }
}

/// 最宽的一行有几列。
pub fn widest(text: &str) -> usize {
    text.lines().map(cells).max().unwrap_or(0)
}

/// `lines` 开头连着几行是以框线开头的，以及它们是不是一个表格。
fn framed_rows(lines: &[&str]) -> (usize, bool) {
    let divides = |row: &str| {
        // 数据库命令行和 Markdown 的表格：`+----+----+`、`| --- | --- |`。
        let typed = row.chars().all(|c| "+|-=: ".contains(c))
            && row.contains("--")
            && row.matches(['+', '|']).count() >= 3;
        typed || row.contains(JUNCTIONS)
    };
    let (mut count, mut table) = (0, false);
    for line in lines {
        let line = line.trim();
        // 命令结果的第一行前面有个记号。
        let row = line.strip_prefix('⎿').unwrap_or(line).trim_start();
        if !row.starts_with(EDGES) {
            break;
        }
        count += 1;
        table |= divides(row);
    }
    (count, table)
}

/// 这一行主要是一条横线时，拆成横线和两边的文字。
fn rule(line: &str) -> Option<Block> {
    let (mut longest, mut run, mut last) = ((0, 0..0), (0, 0), None);
    for (at, c) in line.char_indices() {
        if last != Some(c) {
            run = (0, at);
            last = Some(c);
        }
        run.0 += 1;
        if RULES.contains(&c) && run.0 > longest.0 {
            longest = (run.0, run.1..at + c.len_utf8());
        }
    }
    let (count, place) = longest;
    let (before, after) = (&line[..place.start], &line[place.end..]);
    (count >= LONG_RULE && cells(before) + cells(after) <= RULE_TITLE).then(|| Block::Rule {
        before: before.to_owned(),
        line: line[place].to_owned(),
        after: after.to_owned(),
    })
}

/// 要折行的一行里，夹在中间的长横线收短，否则会单独折出好几行横线。别的都和原来一样。
fn shorter_rules(line: &str) -> String {
    const SHORT: usize = 8;
    let mut shorter = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(c) = rest.chars().next() {
        let run = rest.len() - rest.trim_start_matches(c).len();
        let count = run / c.len_utf8();
        let kept = if RULES.contains(&c) && count >= LONG_RULE {
            SHORT
        } else {
            count
        };
        shorter.push_str(&rest[..kept * c.len_utf8()]);
        rest = &rest[run..];
    }
    shorter
}

/// 行首的缩进和列表记号(`⏺ `、`⎿  `、`- `、`1. `)一共多少字节；没有，或者太深时为 0。
fn lead(line: &str) -> usize {
    let spaces =
        |at: usize| line[at..].len() - line[at..].trim_start_matches([' ', '\u{a0}']).len();
    let mut at = spaces(0);
    // 选中的选项有两个记号：`❯ 1. `。
    for _ in 0..2 {
        let text = &line[at..];
        let digits = text.len() - text.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let mark = match text[digits..].chars().next() {
            Some('.' | ')') if digits > 0 => digits + 1,
            Some(c) if digits == 0 && !c.is_alphanumeric() => c.len_utf8(),
            _ => break,
        };
        let gap = spaces(at + mark);
        if gap == 0 {
            break;
        }
        at += mark + gap;
    }
    if cells(&line[..at]) <= DEEP && at < line.len() {
        at
    } else {
        0
    }
}

/// 给每一块编号：内容相同的，按先后数第几次出现。
///
/// 输出往上挪时，没有变的块带着自己的位置一起挪，表格滑到哪里就还在哪里。
pub fn numbered(blocks: Vec<Block>) -> Vec<(usize, Block)> {
    let mut seen: HashMap<Block, usize> = HashMap::new();
    blocks
        .into_iter()
        .map(|block| {
            let nth = seen.entry(block.clone()).or_default();
            *nth += 1;
            (*nth - 1, block)
        })
        .collect()
}

/// 一行文字在 `columns` 列宽的地方会折成几行。
///
/// 单词放不下就整个挪到下一行，比一行还长的才从中间断开。
pub fn folded(line: &str, columns: usize) -> usize {
    let columns = columns.max(1);
    let (mut rows, mut used) = (1, 0);
    let mut rest = line;
    while !rest.is_empty() {
        let (word, after) = rest.split_at(word_end(rest));
        let text = word.trim_end_matches(' ');
        let width = cells(text);
        if used > 0 && used + width > columns {
            rows += 1;
            used = 0;
        }
        used += width;
        // 行末的空格不占宽度，所以先看文字放不放得下，再算空格。
        let more = used.saturating_sub(1) / columns;
        rows += more;
        used = used - more * columns + (word.len() - text.len());
        rest = after;
    }
    rows
}

/// `text` 开头的单词连同后面的空格到哪里为止：下一个字可以换到下一行。
fn word_end(text: &str) -> usize {
    let mut chars = text.char_indices().peekable();
    while let Some((_, c)) = chars.next() {
        let Some(&(at, next)) = chars.peek() else {
            break;
        };
        let ends = match c {
            ' ' => next != ' ',
            '-' | '/' | '?' => next.is_alphabetic(),
            _ => next != ' ' && (width(c) == 2 || width(next) == 2),
        };
        if ends {
            return at;
        }
    }
    text.len()
}

/// 换了排版以后，画面原来停在全部内容的 `place` 处(0 到 1)的那一行在哪里。
///
/// `before`、`after` 是两种排版一行放得下多少列，不折行的为空。按每一行会折成几行估算：
/// 长行和短行变高变矮的程度不一样，按整页的比例算会差出几十行。
pub fn moved(passages: &[Passage], place: f32, before: Option<usize>, after: Option<usize>) -> f32 {
    let (before, after) = (rows_taken(passages, before), rows_taken(passages, after));
    let total = |rows: &[usize]| rows.iter().sum::<usize>() as f32;
    let mut left = place * total(&before);
    let mut above = 0.0;
    for (&was, &is) in before.iter().zip(&after) {
        let (was, is) = (was as f32, is as f32);
        if left <= was {
            above += left / was * is;
            break;
        }
        left -= was;
        above += is;
    }
    above / total(&after)
}

/// 画面原文的每一行大约占几行，`columns` 是一行放得下多少列，不折行时为空。
fn rows_taken(passages: &[Passage], columns: Option<usize>) -> Vec<usize> {
    let mut rows = Vec::new();
    for passage in passages {
        let Some(columns) = columns else {
            rows.extend(passage.text.split('\n').map(|_| 1));
            continue;
        };
        for block in blocks(&passage.text) {
            match block {
                Block::Lines(lines) => {
                    rows.extend(lines.split('\n').map(|line| folded(line, columns)));
                }
                Block::Hanging { lead, rest } => {
                    rows.push(folded(&rest, columns.saturating_sub(cells(&lead))));
                }
                Block::Rule { .. } => rows.push(1),
                Block::Table(table) => rows.extend(table.split('\n').map(|_| 1)),
            }
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROSE: &str = "先查三个环境的当前状态，再对照它引用的代码位置，最后把结论整理成表格";

    fn lines(text: &str) -> Block {
        Block::Lines(text.to_owned())
    }

    fn hanging(lead: &str, rest: &str) -> Block {
        Block::Hanging {
            lead: lead.to_owned(),
            rest: rest.to_owned(),
        }
    }

    #[test]
    fn long_lines_hang_under_their_own_text() {
        let command = "S=scripts/config; node $S/cli.js get value --app demo.api --source active";
        assert_eq!(
            blocks(&format!(
                "⏺ {PROSE}\n  {PROSE}\n  ⎿  {command}\n❯ 1. {PROSE}\n{PROSE}"
            )),
            [
                hanging("⏺ ", PROSE),
                hanging("  ", PROSE),
                hanging("  ⎿  ", command),
                hanging("❯ 1. ", PROSE),
                // 没有缩进的行照常折行。
                lines(PROSE),
            ]
        );
        // 缩进太深的话，对齐以后剩不下几个字。
        let deep = format!("{}{command}", " ".repeat(30));
        assert_eq!(blocks(&deep), [lines(&deep)]);
    }

    #[test]
    fn lines_that_fit_stay_together_as_they_are() {
        // 复制出来要和原来一样：缩进、对齐用的空格和空行都在。
        let screen = "⏺ 好的\n\n  1. 先看代码\n      if ready {\n\n名称      状态";
        assert_eq!(blocks(screen), [lines(screen)]);
        assert_eq!(blocks(""), [lines("")]);
    }

    #[test]
    fn a_long_rule_takes_one_line_and_keeps_its_title() {
        let rule = |before: &str, count: usize, after: &str| Block::Rule {
            before: before.to_owned(),
            line: "─".repeat(count),
            after: after.to_owned(),
        };
        let screen = [
            "─".repeat(142),
            format!("{} 字幕需求 ──", "─".repeat(129)),
            format!("─ 用时 2 分钟 {}", "─".repeat(120)),
            "────".to_owned(),
        ];
        assert_eq!(
            blocks(&screen.join("\n")),
            [
                rule("", 142, ""),
                rule("", 129, " 字幕需求 ──"),
                rule("─ 用时 2 分钟 ", 120, ""),
                lines("────"),
            ]
        );
    }

    #[test]
    fn a_table_is_kept_whole() {
        let table = "  ┌──────┬────────┐\n  │ 环境 │ 分支   │\n  ├──────┼────────┤\n  │ 测试 │ dev    │\n  └──────┴────────┘";
        assert_eq!(
            blocks(&format!("⏺ 结论：\n\n{table}\n\n  完成")),
            [
                lines("⏺ 结论：\n"),
                Block::Table(table.to_owned()),
                lines("\n  完成"),
            ]
        );
        // 命令结果里的第一行前面有记号；数据库命令行的表格用加号和竖线画。
        let result = "  ⎿  +----+------+\n     | id | name |\n     +----+------+\n     |  1 | 甲   |\n     +----+------+";
        assert_eq!(blocks(result), [Block::Table(result.to_owned())]);
        let markdown = "| 名称 | 说明 |\n| --- | :--- |\n| 甲 | 乙 |";
        assert_eq!(blocks(markdown), [Block::Table(markdown.to_owned())]);
    }

    #[test]
    fn a_frame_or_a_tree_is_not_a_table() {
        // 确认框和目录树要直接看得到，不能横着滑才看全。
        let frame = "╭──────────╮\n│ 要继续吗 │\n│ ❯ 1. 是  │\n╰──────────╯";
        assert_eq!(blocks(frame), [lines(frame)]);
        let tree = "src\n├── lib.rs\n│   └── ui.rs\n└── main.rs";
        assert_eq!(blocks(tree), [lines(tree)]);
        let steps = "• Ran cargo test\n  │ --workspace\n  └ ok";
        assert_eq!(blocks(steps), [lines(steps)]);
        let options = "a || b\n| 管道";
        assert_eq!(blocks(options), [lines(options)]);
    }

    #[test]
    fn lines_that_wrap_keep_their_content() {
        // 缩进、引号里和两栏之间的空格、正文里重复的符号，都和原来一样，看代码差异和复制时才不会错。
        for (before, after) in [
            ("", "+    return compute_everything(first, second);"),
            ("  ", "标题                                      右边的说明"),
            ("", "printf \"a     b\" ------------ | tee /tmp/output.log"),
        ] {
            let line = format!("{before}{after}");
            let whole: String = blocks(&line)
                .into_iter()
                .map(|block| match block {
                    Block::Lines(lines) => lines,
                    Block::Hanging { lead, rest } => lead + &rest,
                    other => panic!("{other:?}"),
                })
                .collect();
            assert_eq!(whole, line);
        }
        // 只有夹在文字中间的长横线收短，两边的文字都留着。
        let notes = "左边的说明文字比较长一些，放不进一行里";
        assert_eq!(
            blocks(&format!("{notes} {} {notes}", "─".repeat(60))),
            [lines(&format!("{notes} {} {notes}", "─".repeat(8)))]
        );
    }

    #[test]
    fn a_long_diff_is_looked_through_only_once() {
        // 每一行开头都是加号，像表格又不是。每行都把后面的重看一遍的话，要很久。
        let diff = vec!["+ 一行改动"; 20_000].join("\n");
        let started = std::time::Instant::now();
        assert_eq!(blocks(&diff), [lines(&diff)]);
        assert!(started.elapsed().as_secs() < 3);
    }

    #[test]
    fn lines_fold_between_words() {
        // 61 列放得下 106 列的大约一半，但两个标识放不进同一行，第二个和文件名也放不进。
        let id = "a".repeat(40);
        assert_eq!(folded(&format!("{id} {id} {}", "b".repeat(24)), 61), 3);
        // 比一行还长的词从中间断开，后面的接在它后头。
        assert_eq!(folded(&format!("{} 完成", "x".repeat(140)), 56), 3);
        assert_eq!(folded(&"x".repeat(112), 56), 2);
        // 中文在哪里都能断，行末的空格不算宽度。
        assert_eq!(folded(&"中".repeat(56), 56), 2);
        assert_eq!(folded(&format!("左边{}右边", " ".repeat(90)), 56), 2);
        assert_eq!(folded("", 56), 1);
    }

    #[test]
    fn the_same_block_twice_keeps_apart() {
        let numbered = numbered(vec![lines("甲"), lines("乙"), lines("甲")]);
        let keys: Vec<usize> = numbered.iter().map(|(nth, _)| *nth).collect();
        assert_eq!(keys, [0, 0, 1]);
    }
}
