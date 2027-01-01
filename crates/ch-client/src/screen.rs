//! 认出 agent 画面里的内容：哪些是用户说的、还有没有更新的、翻出来的一页怎么接上。
//!
//! cmux 给的画面只有文字，没有颜色和结构，只能照 Claude Code 和 Codex 的写法来认，它们换了写法就要跟着改。

/// 终端画面里连着的一段。
#[derive(Clone, Debug, PartialEq)]
pub struct Passage {
    /// 是用户发的，不是 agent 的输出。
    pub mine: bool,
    /// 原文，和画面上一样换行。
    pub text: String,
}

/// 把 agent 的画面按“用户发的”和其他内容分段。
///
/// cmux 给的画面没有颜色，只能看行首：用户发的内容在 Claude Code 里以 `❯` 开头，在 Codex 里以 `›` 开头，
/// 后面的行缩进两格。画面里最后一个这样的标记不是发过的内容，是输入区，或确认框里选中的那一项。
///
/// 回答比一屏长时，Codex 把它对应的那句话固定在屏幕第一行，只占一行，下面接着就是回答，也缩进两格。
/// 所以第一行的标记只算一行。
pub fn passages(screen: &str) -> Vec<Passage> {
    const MARKS: [char; 2] = ['❯', '›'];
    /// Codex 的推理强度选到 Ultra 时，输入区换成这个记号，发过的内容不变。
    const ULTRA: char = '»';
    /// 命令和工具的结果，跟在用户发的内容后面，也缩进两格。
    const RESULTS: [char; 2] = ['⎿', '└'];

    let lines: Vec<&str> = screen.split('\n').collect();
    let prompt = lines
        .iter()
        .rposition(|line| line.trim_start().starts_with(MARKS) || line.starts_with(ULTRA))
        .unwrap_or(0);
    let mut passages = Vec::new();
    let mut add = |mine: bool, lines: &[&str]| {
        if !lines.is_empty() {
            let text = lines.join("\n");
            passages.push(Passage { mine, text });
        }
    };
    let (mut others, mut at) = (0, 0);
    while at < prompt {
        let start = at;
        at += 1;
        let Some(first) = lines[start].strip_prefix(MARKS) else {
            continue;
        };
        if first.trim().is_empty() {
            continue;
        }
        let end = if start == 0 { at } else { prompt };
        for (index, line) in lines.iter().enumerate().take(end).skip(at) {
            if line.trim().is_empty() {
                // 可能是两段之间的空行，也可能到这里就说完了，看后面还有没有。
                continue;
            }
            let more = line.strip_prefix("  ");
            if more.is_none_or(|more| more.trim_start().starts_with(RESULTS)) {
                break;
            }
            at = index + 1;
        }
        add(false, &lines[others..start]);
        add(true, &lines[start..at]);
        others = at;
    }
    add(false, &lines[others..]);
    passages
}

/// agent 的画面最下面写着还没到最新。
///
/// Codex 在输入区上面单独写一行“↓ Back to bottom”，窗口窄时短一些。Claude Code 写在输入框上边那条横线的
/// 上一行末尾，“Jump to bottom”，有新的输出时改成写有几条。
pub fn says_more_below(screen: &str) -> bool {
    more_below_line(screen).is_some()
}

/// [`says_more_below`] 说的那一行是第几行，正文到它上面为止。没有写时为空。
fn more_below_line(screen: &str) -> Option<usize> {
    let lines = written_lines(screen);
    // 最下面只有输入区和状态栏，再往上就是正文了。
    let codex = lines.iter().rev().take(30).find(|(_, line)| {
        let label = line.strip_prefix("New activity · ").unwrap_or(line);
        let label = label.strip_prefix("New · ").unwrap_or(label);
        let label = label.strip_suffix(" · esc").unwrap_or(label);
        matches!(label, "↓ Back to bottom" | "↓ Bottom")
    });
    let input = lines
        .windows(2)
        .rposition(|pair| pair[0].1.starts_with("──") && pair[1].1.starts_with('❯'));
    let claude = input
        .and_then(|at| lines.get(at.checked_sub(1)?))
        .filter(|(_, line)| ends_with_jump(line));
    codex.or(claude).map(|&(at, _)| at)
}

/// agent 的正文到第几行为止，不含这一行：到“还没到最新”那一行，认不出来就到输入区。
///
/// 那一行的写法随版本和操作方式变，不能只靠它：认不出来时，翻完会停错地方。
fn content_end(screen: &str) -> usize {
    more_below_line(screen).unwrap_or_else(|| {
        let lines = written_lines(screen);
        let input = lines
            .iter()
            .rposition(|(_, line)| line.starts_with(['❯', '›', '»']));
        let Some(input) = input else {
            return screen.lines().count();
        };
        // Claude Code 的输入区上面有一条横线。
        let rule = input
            .checked_sub(1)
            .filter(|&above| lines[above].1.starts_with("──"));
        lines[rule.unwrap_or(input)].0
    })
}

/// 画面里写了字的行，每行带它是第几行。
fn written_lines(screen: &str) -> Vec<(usize, &str)> {
    screen
        .lines()
        .map(str::trim)
        .enumerate()
        .filter(|(_, line)| !line.is_empty())
        .collect()
}

/// 去掉 agent 固定在屏幕第一行的那句话。`away` 是画面翻上去了。
///
/// 回答比一屏长时，Codex 和 Claude Code 都把它对应的那句话固定在第一行，只占一行，不跟着翻，也不算在正文里。
/// 正好翻到那句话自己在第一行时分不出来，也先去掉：再往上翻一页，它会和上面的内容一起出现。
/// 没翻上去时下面空着一行的，是那句话自己，留着。
pub fn without_pinned(screen: &str, away: bool) -> &str {
    const MARKS: [char; 3] = ['❯', '›', '»'];
    let Some((first, rest)) = screen.split_once('\n') else {
        return screen;
    };
    let said = first
        .strip_prefix(MARKS)
        .is_some_and(|said| !said.trim().is_empty());
    let answered = away || !rest.lines().next().unwrap_or_default().trim().is_empty();
    // 后面没有别的标记时，这一行是输入区，或者菜单里选中的那一项。
    let input = !rest
        .lines()
        .any(|line| line.trim_start().starts_with(MARKS));
    if said && answered && !input {
        rest
    } else {
        screen
    }
}

/// 往上翻了一页，新的一屏是 `page`：把它多出来的内容接到正在看的 `shown` 上面。
///
/// 相邻两屏总是接得上：Claude Code 一次翻半屏，重叠一半；Codex 翻一屏少一行，只重叠一行，那一行是空行时就看不出来。
/// 所以对不上时整屏都算新的。
///
/// 重叠的地方要逐行相同。列表、JSON 这类内容一段段长得很像，只差编号，放宽了会把前一段当成重叠的丢掉；
/// 代价是重叠的地方正好有计时在变时，会重复一段。
pub fn joined(page: &str, shown: &str) -> String {
    let shown = [shown, without_pinned(shown, true)];
    let end = content_end(page);
    let mut body = written_lines(page);
    body.retain(|&(at, _)| at < end);
    // 认不出“还没到最新”那句提示(换了写法)时，它可能接在新的一屏最后一行后面。
    let unsure = more_below_line(page).is_none();
    let overlap = |shown: &str| {
        let shown = written_lines(shown);
        // 空行不比：Mac 端把连着的空行收短了，屏幕边上的空行有几行说不准。
        (0..body.len()).find(|&from| {
            let mut pairs = body[from..].iter().zip(&shown).peekable();
            pairs.peek().is_some()
                && pairs.all(|(new, old)| {
                    new.1 == old.1 || unsure && Some(new) == body.last() && new.1.starts_with(old.1)
                })
        })
    };
    let found = shown
        .iter()
        .find_map(|shown| Some((*shown, body[overlap(shown)?].0)));
    let (shown, above) = found.unwrap_or((shown[1], end));
    let blank = |line: &&str| line.trim().is_empty();
    let mut lines: Vec<&str> = page.lines().take(above).collect();
    let kept = lines.len() - lines.iter().rev().take_while(|line| blank(line)).count();
    // 接得上时，中间有没有空行看新的一屏；接不上时，两边有一边空着就算有。
    let gap = kept < lines.len()
        || found.is_none() && shown.lines().next().is_some_and(|line| blank(&line));
    lines.truncate(kept);
    lines.extend(gap.then_some(""));
    lines.extend(shown.lines().skip_while(blank));
    lines.join("\n")
}

/// 这一行的末尾是 Claude Code 的“Jump to bottom”“3 new messages”或“Waiting for your answer”，后面可能还写着怎么过去：
/// “ · fn+↓ to scroll”，或“ (click) ↓”，同一个版本里两种都有。
fn ends_with_jump(line: &str) -> bool {
    let label = line
        .strip_suffix(" (click) ↓")
        .or_else(|| Some(line.rsplit_once(" · ")?.0))
        .unwrap_or(line);
    let count = label
        .strip_suffix(" new messages")
        .or_else(|| label.strip_suffix(" new message"));
    label.ends_with("Jump to bottom")
        || label.ends_with("Waiting for your answer")
        || count.is_some_and(|before| before.ends_with(|c: char| c.is_ascii_digit()))
}

/// 正在看的内容里，末尾最多这么多行可能会变(提示符、成片的进度)，加载更早的行时对不上也算同一段。
const CHANGING_LINES: usize = 40;
/// 不管多短，开头至少要有这么多行对得上。
const ANCHOR_LINES: usize = 10;

/// 加载更早的行：在新读到的 `loaded` 里找到正在看的 `shown`，把更早的接到它上面，正在看的不动。
///
/// 输出里常有重复的段落，所以要整段对齐，只容许末尾几行不同。期间新的输出太多、`loaded` 里
/// 已经没有正在看的开头时返回空。
pub fn with_earlier(loaded: &str, shown: &str) -> Option<String> {
    if shown.is_empty() {
        return Some(loaded.to_owned());
    }
    let loaded: Vec<&str> = loaded.split('\n').collect();
    let shown: Vec<&str> = shown.split('\n').collect();
    // 从第几行对起，能连续对上多少行；一样多时取靠后的。
    let (at, same) = (0..loaded.len())
        .map(|at| {
            let pairs = loaded[at..].iter().zip(&shown);
            (at, pairs.take_while(|(new, old)| new == old).count())
        })
        .max_by_key(|&(_, same)| same)?;
    let enough = (shown.len().saturating_sub(CHANGING_LINES)).max(shown.len().min(ANCHOR_LINES));
    (same >= enough).then(|| [&loaded[..at], &shown[..]].concat().join("\n"))
}

/// 请 agent 翻页以后，画面是不是真的翻动了。翻到头时上半屏不变；底部的状态行一直在变，不能拿来比。
pub fn turned(before: &str, after: &str) -> bool {
    let half = before.lines().count().div_ceil(2);
    !before.lines().take(half).eq(after.lines().take(half))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 画面里用户发的那几段。
    fn said(screen: &str) -> Vec<String> {
        let passages = passages(screen);
        let whole: Vec<&str> = passages.iter().map(|p| p.text.as_str()).collect();
        assert_eq!(whole.join("\n"), screen, "分段不能丢内容");
        passages
            .into_iter()
            .filter(|passage| passage.mine)
            .map(|passage| passage.text)
            .collect()
    }

    #[test]
    fn what_the_user_said_stands_apart_on_the_agents_screen() {
        // Claude Code：折行和分段都缩进两格，命令的结果不算，输入区里还没发的也不算。
        assert_eq!(
            said(concat!(
                "⏺ 改好了。\n\n❯ 第一段很长，\n  折成两行\n\n  第二段\n\n⏺ 收到。\n\n  1. 先看代码\n\n",
                "❯ /compact\n  ⎿  Compacted\n\n────\n❯\u{a0}还没发的草稿\n────\n  状态栏"
            )),
            ["❯ 第一段很长，\n  折成两行\n\n  第二段", "❯ /compact"]
        );
        // Codex：最下面的输入区里是提示语，下面还有一行状态。
        assert_eq!(
            said(
                "\n› 把导出改成分页\n\n• 好的。\n\n› Ask Codex to do anything\n\n  模型 · 剩余额度"
            ),
            ["› 把导出改成分页"]
        );
    }

    #[test]
    fn a_pinned_prompt_does_not_take_in_the_answer_below_it() {
        // 往回翻时，屏幕第一行固定显示这段回答对应的那句话，下面接着就是回答的中间一段。
        assert_eq!(
            said(concat!(
                "› 可以\n   没有来源名称  29,053  待补名\n\n  ### 二、目前最大的问题\n\n",
                "  先不做全量迁移。\n\n\n› 接下来做什么，\n  要写脚本吗\n\n\n• 需要写脚本。\n\n› Ask Codex to do anything"
            )),
            ["› 可以", "› 接下来做什么，\n  要写脚本吗"]
        );
        assert_eq!(said("› 可以\n\n  回答的第二段\n\n›"), ["› 可以"]);
    }

    #[test]
    fn the_last_thing_said_counts_when_the_input_has_another_mark() {
        // Codex 的推理强度选到 Ultra 时，输入区的记号不一样，发过的内容还是原来的。
        assert_eq!(
            said("\n› 写好脚本\n\n• 好的。\n\n» 还没发的草稿\n\n  模型 · 剩余额度"),
            ["› 写好脚本"]
        );
    }

    #[test]
    fn a_menu_or_an_empty_prompt_is_not_what_the_user_said() {
        assert!(said("Do you want to proceed?\n❯ 1. Yes\n  2. No\n").is_empty());
        assert_eq!(
            said("❯ 推送吧\n\n⏺ Bash\n\n Do you want to proceed?\n ❯ 1. Yes\n   2. No"),
            ["❯ 推送吧"]
        );
        assert!(said("⏺ 好的\n❯\n❯\n").is_empty());
        assert!(said("").is_empty());
    }

    #[test]
    fn the_agents_screen_says_when_it_is_scrolled_back() {
        // Codex 在输入区上面单独写一行，有新输出或窗口窄时写法不同。
        for label in [
            "↓ Back to bottom · esc",
            "New activity · ↓ Back to bottom · esc",
            "New · ↓ Bottom",
            "↓ Bottom",
        ] {
            let screen =
                format!("更早的回答\n\n        {label}\n› Ask Codex to do anything\n\n  模型");
            assert!(says_more_below(&screen), "{label}");
        }
        // Claude Code 写在输入区那条横线的上一行，前面可能还有内容。
        for label in [
            "Jump to bottom · fn+↓ to scroll",
            "3 new messages · fn+↓ to scroll",
            "1 new message · fn+↓ to scroll",
            "Jump to bottom (click) ↓",
            "3 new messages (click) ↓",
            "Waiting for your answer (click) ↓",
        ] {
            let screen =
                format!("  编号 131\n  编号 132  {label}\n────────\n❯\u{a0}\n────────\n  状态栏");
            assert!(says_more_below(&screen), "{label}");
        }
        // 输入区里的草稿、横线上面的正文，提到这几个词也不算。
        for (above, draft) in [
            ("", "加一个 3 new messages 提示"),
            ("", "Jump to bottom"),
            ("There are no new messages", ""),
            ("点 Jump to bottom 就回去", ""),
        ] {
            let screen =
                format!("• 好的。\n\n{above}\n────────\n❯\u{a0}{draft}\n────────\n  状态栏");
            assert!(!says_more_below(&screen), "{above}{draft}");
        }
        assert!(!says_more_below(
            "  3 new messages\n────────\n  正文\n\n────────\n❯\u{a0}\n────────\n  状态栏"
        ));
        // 正文里提到这几个词不算。
        assert!(!says_more_below(
            "• 点 ↓ Back to bottom · esc 可以回去\n\n  Jump to bottom 是按钮\n\n› Ask Codex to do anything\n\n  模型"
        ));
    }

    #[test]
    fn a_page_up_goes_on_top_of_what_is_shown() {
        let rows = |from: usize, to: usize| {
            let rows: Vec<String> = (from..=to).map(|n| format!("第 {n} 行")).collect();
            rows.join("\n")
        };
        // Claude Code 一次翻半屏，“还没到最新”写在正文最后一行的末尾，状态栏一直在变。
        let input = "────\n❯\u{a0}\n────\n  用量 21%";
        for hint in ["Jump to bottom (click) ↓", "没见过的写法"] {
            let page = format!("{}  {hint}\n────\n❯\u{a0}\n────\n  用量 22%", rows(31, 70));
            let shown = format!("{}\n{input}", rows(51, 90));
            assert_eq!(
                joined(&page, &shown),
                format!("{}\n{input}", rows(31, 90)),
                "{hint}"
            );
        }
        // Codex 翻一屏少一行，只重叠一行；重叠的是空行时看不出来，整屏接上，空行留一行。
        let input = "\n› Ask Codex to do anything\n\n  状态";
        let page = |body: String| format!("{body}\n\n   ↓ Back to bottom · esc\n{input}");
        let shown = format!("{}\n{input}", rows(60, 90));
        let whole = format!("{}\n{input}", rows(31, 90));
        assert_eq!(joined(&page(rows(31, 60)), &shown), whole);
        let parted = format!("{}\n\n{}\n{input}", rows(31, 59), rows(60, 90));
        assert_eq!(joined(&page(rows(31, 59)), &format!("\n{shown}")), parted);
        assert_eq!(joined(&page(rows(31, 59)), &shown), parted);
        // 两边的行只是开头一样，不是同一行。
        let (above, below) = (rows(31, 59) + "\nfile10", format!("file1\n{shown}"));
        assert_eq!(
            joined(&page(above.clone()), &below),
            format!("{above}\n\n{below}")
        );
        // 快到顶时只多出几行，其余都是看过的；一行也没多出来时不变。
        assert_eq!(joined(&page(rows(31, 80)), &shown), whole);
        assert_eq!(joined(&page(rows(60, 80)), &shown), shown);
        // 一段段长得很像的内容，只有编号不同：不能当成重叠的，把前一段吞掉。
        let objects = |from: usize, to: usize| {
            let objects: Vec<String> = (from..=to)
                .map(|n| format!("  {{\n    \"id\": {n}\n  }},"))
                .collect();
            format!("{}\n  {{", objects.join("\n"))
        };
        let listed = |from: usize| format!("{}\n{input}", objects(from, 40));
        let earlier = joined(&page(objects(1, 20)), &listed(21));
        assert_eq!(earlier, listed(1));
        // 一段有十几行也一样。
        let long = |n: usize| format!("{{\n  \"id\": {n},\n{}\n}}", "  \"same\": 1,\n".repeat(12));
        let second = format!("{}\n{input}", long(2));
        let earlier = joined(&page(format!("{}\n{{", long(1))), &second);
        assert_eq!(earlier, format!("{}\n{second}", long(1)));
        // 重叠的地方有一行在变(计时)：认不出来，整屏都接上，会重复一段，但不丢内容。
        let ticking = |seconds: u32| rows(51, 90).replace("第 60 行", &format!("用时 {seconds}s"));
        let after = format!("{}\n{}", rows(31, 50), ticking(9));
        let before = format!("{}\n{input}", ticking(7));
        assert_eq!(
            joined(&page(after.clone()), &before),
            format!("{after}\n\n{before}")
        );
        // 接着翻，往已经接起来的上面接。
        let more = joined(&page(rows(1, 31)), &whole);
        assert_eq!(more, format!("{}\n{input}", rows(1, 90)));
        // 留着的第一行原来是固定的那句话：不夹在中间。是它自己的话，留在原处。
        let asked = format!("› 写好脚本\n\n{shown}");
        let joint = joined(&page(rows(31, 60)), &asked);
        assert_eq!(joint, whole);
        let joint = joined(&page(format!("{}\n\n› 写好脚本", rows(1, 9))), &asked);
        assert_eq!(joint, format!("{}\n\n{asked}", rows(1, 9)));
    }

    #[test]
    fn the_prompt_pinned_on_the_first_row_is_left_out() {
        let input = "\n\n› Ask Codex to do anything\n\n  状态";
        let pinned = format!("› 写好脚本\n  回答的中间一段{input}");
        let bare = format!("  回答的中间一段{input}");
        assert_eq!(without_pinned(&pinned, true), bare);
        // 最新的一屏里，回答太长时也会固定。
        assert_eq!(without_pinned(&pinned, false), bare);
        // 下面空着一行：没翻上去时是那句话自己，翻上去了就是固定的。
        let own = format!("❯ 写好脚本\n\n⏺ 好的{input}");
        assert_eq!(without_pinned(&own, false), own);
        assert_eq!(without_pinned(&own, true), format!("\n⏺ 好的{input}"));
        // 第一行就是输入区或菜单，或者根本没有标记。
        for screen in ["❯ 还没发的草稿\n────", "❯ 1. Yes\n  2. No", "›", &bare, ""]
        {
            assert_eq!(without_pinned(screen, true), screen);
        }
    }

    #[test]
    fn loading_earlier_lines_only_adds_above_what_is_being_read() {
        let lines = |range: std::ops::RangeInclusive<u32>| {
            range
                .map(|n| format!("第 {n} 行"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        // 期间又多了 20 行：不带进来。
        assert_eq!(
            with_earlier(&lines(1..=220), &lines(101..=200)),
            Some(lines(1..=200))
        );
        // 最后一行是会变的进度：只认开头，照样接得上。
        let shown = format!("{}\n下载 45%", lines(101..=200));
        assert_eq!(
            with_earlier(&format!("{}\n下载 98%", lines(1..=200)), &shown),
            Some(format!("{}\n下载 45%", lines(1..=200)))
        );
        // 末尾几行的进度一起在变，也接得上。
        let progress = |percent: u32| {
            (1..=8)
                .map(|n| format!("第 {n} 层 {percent}%"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        assert_eq!(
            with_earlier(
                &format!("{}\n{}", lines(1..=200), progress(98)),
                &format!("{}\n{}", lines(101..=200), progress(45)),
            ),
            Some(format!("{}\n{}", lines(1..=200), progress(45)))
        );
        // 新的输出太多，读到的已经不含正在看的开头。
        assert_eq!(with_earlier(&lines(150..=900), &lines(101..=200)), None);
        // 刚切过来，还没有画面。
        assert_eq!(with_earlier(&lines(1..=3), ""), Some(lines(1..=3)));
    }

    #[test]
    fn repeated_output_is_not_mistaken_for_what_is_being_read() {
        // 每一轮 20 行都相同，只有最后一行是这一轮的结果。
        let output: Vec<String> = (1..=43)
            .flat_map(|round| {
                (1..=20)
                    .map(|step| format!("步骤 {step}"))
                    .chain([format!("第 {round} 轮完成")])
            })
            .collect();
        let part = |range: std::ops::Range<usize>| output[range].join("\n");
        let shown = part(640..840);
        assert_eq!(with_earlier(&part(40..840), &shown), Some(part(40..840)));
        // 期间又多了一轮：不带进来，也不重复。
        assert_eq!(with_earlier(&part(61..861), &shown), Some(part(61..840)));
        // 开头已经读不到了，后面只有相似的段落：不能接。
        assert_eq!(with_earlier(&part(661..861), &shown), None);
    }

    #[test]
    fn a_page_has_turned_only_when_the_upper_half_changes() {
        let screen = |first: u32, status: &str| {
            let lines: Vec<String> = (first..first + 20).map(|n| format!("第 {n} 行")).collect();
            format!("{}\n{status}", lines.join("\n"))
        };
        // 翻一整屏、翻半屏都算。
        assert!(turned(&screen(40, "12s"), &screen(21, "13s")));
        assert!(turned(&screen(40, "12s"), &screen(30, "13s")));
        // 翻到头了，只有底部的状态行在变。
        assert!(!turned(&screen(1, "12s"), &screen(1, "13s")));
    }
}
