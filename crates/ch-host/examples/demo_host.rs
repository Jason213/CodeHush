//! 演示用的 Mac 端：会话是假的，内容是合成的，用来在不碰真实 cmux 的情况下走一遍手机界面。
//!
//! 用法：`cargo run -p ch-host --features testing --example demo_host -- --state <目录>`，手机经局域网地址连接。
//! 要试中继时再加 `--relay ws://127.0.0.1:38543`，访问码放在环境变量 `CH_RELAY_ACCESS_CODE` 里。
//! 要试网页版时再加 `--web apps/mac/web`(先运行 `scripts/build_web.sh`)，启动后打印网址，只能在本机打开；
//! 再加 `--tailscale` 就经 Tailscale 对外提供，可以用手机试(要先开启 HTTPS 证书；用完执行
//! `tailscale serve --https=8443 off` 取消)。
//!
//! 启动后打印两份配对文本(每份只能用一次)。在手机上向“演示控制”会话输入下面的词，可以改变假会话的状态：
//! “日志排查”里的终端一直有新的输出，用来看往上翻的时候画面会不会被拉走。
//!
//! - `wait`：“接口限流改造”里的 Claude Code 进入等待确认，收到回车就算答复了，再收到回车会显示出来；`wait-twice`：20 秒后等待，之后每隔 8 秒变一次，空闲、再等待
//! - `wait-later`、`exit-later`：“接口限流改造”里的 Claude Code 往上翻过一页，再过 8 秒，弹出一个比屏幕长的确认框、
//!   退出回到普通终端，用来看翻上去的时候手机怎么显示
//! - `idle`：回到空闲
//! - `ask`：“接口限流改造”里的 Codex 提一个问题，然后接着工作；向它发一句话就是回答
//! - `input-off`：关闭手机输入，5 秒后自动恢复
//! - `scroll-back`：在电脑上把“接口限流改造”里的 Codex 往上翻三页
//! - `claude`：“Claude Code”会话换成一段很长的回答，可以翻页，一次翻半屏
//! - `busy`：“接口限流改造”里的 Codex 又输出很多，翻上去时停在原处，离最新的一屏远了约八页
//! - `steps`：“接口限流改造”里的 Claude Code 换成另一份对话记录，中间有好几页全是工具调用
//! - `slow`：之后每次读对话记录都多花 1.5 秒；`slow-screen`：之后每次读终端画面、每次收按键都多花 1.8 秒，
//!   `quick-screen` 恢复；`slow-send`：之后每次收文字和按键都多花 9 秒(手机 10 秒收不到任何数据就算超时)；
//!   `no-submit`：之后发来的文字都只输入、不提交。这两个生效以后画面上会写出来
//! - `draw`：“接口限流改造”里的 Codex 生成一张图，大到要缩小以后才传得下
//! - `start-codex`：在“日志排查”的终端里启动 Codex；向它发第一句话以后才有对话记录，和真的一样
//! - `close`：20 秒后关闭“日志排查”里的终端
//! - `close-codex`：20 秒后关闭“接口限流改造”里的 Codex

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use ch_channel::PairingPayload;
use ch_cmux::testing::{FakeCmux, SentInput, idle_agent};
use ch_cmux::{
    AgentKind, InputState, Lifecycle, PromptState, SessionDirectory, TerminalKey, Transcript,
    TranscriptFormat,
};
use ch_host::testing::FakeMic;
use ch_host::{
    Courier, HostRuntime, HostStore, HttpCourier, Parcel, Tailscale, ThisMac, Tunnel, WebState,
};
use serde_json::json;

/// 真的发出锁屏提醒，并打印对方的答复，联调时据此看什么时候推送了。
struct Reported;

impl Courier for Reported {
    fn deliver(&self, parcel: Parcel) -> Option<u16> {
        let answer = HttpCourier.deliver(parcel);
        println!("推送 {answer:?}");
        answer
    }
}

/// 取命令行里某个选项后面的值。
fn option(name: &str) -> Option<String> {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == name {
            return args.next();
        }
    }
    None
}

fn plain_terminal() -> InputState {
    InputState {
        agent: false,
        lifecycle: Lifecycle::Unknown,
        prompt: PromptState::Empty,
        blocks_typing: false,
    }
}

fn running_agent() -> InputState {
    InputState {
        lifecycle: Lifecycle::Running,
        ..idle_agent()
    }
}

fn waiting_for_user() -> InputState {
    InputState {
        agent: true,
        lifecycle: Lifecycle::NeedsInput,
        prompt: PromptState::Dialog,
        blocks_typing: true,
    }
}

/// 自己发的一句话里带着一长串没有空格的内容，用来看气泡会不会伸出屏幕。流程测试里有同样的一份。
fn long_words() -> String {
    format!(
        "用这个地址验证：https://demo.example/{}",
        "abcdefghij".repeat(30)
    )
}

/// 写一份合成的 Claude Code 对话记录：前面是一批早先的话，后面是一段完整的来回。
fn write_transcript(path: &Path) -> std::io::Result<()> {
    let user = |text: &str| json!({"type": "user", "message": {"role": "user", "content": text}});
    let assistant = |blocks: serde_json::Value| json!({"type": "assistant", "message": {"role": "assistant", "content": blocks}});
    let picture =
        base64::engine::general_purpose::STANDARD.encode(include_bytes!("demo-picture.png"));
    let mut lines = Vec::new();
    for n in 1..=300 {
        lines.push(user(&format!("第 {n} 条早先的话")));
    }
    lines.push(user(&long_words()));
    lines.extend([
        json!({"type": "user", "message": {"role": "user", "content": [
            {"type": "text", "text": "把限流阈值改成按账号配置"},
            {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": picture}},
        ]}}),
        assistant(json!([
            {"type": "thinking", "thinking": "先看现有实现"},
            {"type": "text", "text": "先看一下现有实现。"},
            {"type": "tool_use", "name": "Read", "input": {"file_path": "/src/app/rate_limit.php"}},
        ])),
        assistant(json!([
            {"type": "text", "text": "现在的阈值是写死的。我打算这样改：\n\n1. 新增 `account_limits` 配置项\n2. 读取时按账号查，查不到用默认值\n\n```php\n$limit = $limits[$account] ?? self::DEFAULT_LIMIT;\n```"},
            {"type": "tool_use", "name": "Edit", "input": {"file_path": "/src/app/rate_limit.php"}},
            {"type": "tool_use", "name": "Bash", "input": {"command": "php vendor/bin/phpunit --filter RateLimit"}},
        ])),
        assistant(json!([
            {"type": "text", "text": "**测试通过**，共 12 项。接下来推送到远程。"},
            {"type": "tool_use", "name": "Bash", "input": {"command": "git push origin feature/rate-limit"}},
        ])),
    ]);
    let content: String = lines.iter().map(|line| format!("{line}\n")).collect();
    std::fs::write(path, content)
}

/// 写一份中间有 900 次工具调用的 Claude Code 对话记录：前后都有话，中间好几页在手机上并成一行。
fn write_long_steps(path: &Path) -> std::io::Result<()> {
    let user = |text: String| json!({"type": "user", "message": {"role": "user", "content": text}});
    let step = |n: usize| {
        json!({"type": "assistant", "message": {"role": "assistant", "content": [
            {"type": "tool_use", "name": "Bash", "input": {"command": format!("make step-{n}")}},
        ]}})
    };
    let lines = (1..=30)
        .map(|n| user(format!("动手之前的第 {n} 句")))
        .chain((1..=900).map(step))
        .chain((1..=40).map(|n| user(format!("做完以后的第 {n} 句"))));
    let content: String = lines.map(|line| format!("{line}\n")).collect();
    std::fs::write(path, content)
}

/// 写一份合成的 Codex 对话记录。和真实的记录一样，同一段对话写了两份：给模型的一份和界面事件的一份。
///
/// 前面是一批早先的问题和一长串命令。命令在手机上并成一行，所以最新的一页显示出来不满一屏。
fn write_codex_rollout(path: &Path) -> std::io::Result<()> {
    let model_copy = |role: &str, kind: &str, text: &str| {
        json!({"type": "response_item", "payload": {
            "type": "message", "role": role, "content": [{"type": kind, "text": text}]
        }})
    };
    let item = |item: serde_json::Value| json!({"type": "event_msg", "payload": {"type": "item_completed", "item": item}});
    let text = |text: &str| json!([{"type": "text", "text": text}]);
    let ask = "把导出接口改成分页的，每页 200 条。";
    let answer = "**改好了**，每页 200 条；超过一万条走后台任务。\n\n测试：`cargo test -p export` 全部通过。";
    let run = |command: &str| {
        item(json!({
            "type": "CommandExecution", "command": ["/bin/zsh", "-lc", command],
            "status": "completed", "aggregated_output": "ok", "exit_code": 0,
        }))
    };
    let mut lines: Vec<_> = (1..=60)
        .map(|n| {
            item(json!({"type": "UserMessage", "content": text(&format!("第 {n} 个早先的问题"))}))
        })
        .collect();
    lines.extend((1..=220).map(|n| run(&format!("make step-{n}"))));
    lines.extend([
        json!({"type": "session_meta", "payload": {"id": "demo", "cwd": "/dev/export-service"}}),
        model_copy(
            "user",
            "input_text",
            "<environment_context>\n  <cwd>/dev/export-service</cwd>\n</environment_context>",
        ),
        model_copy("user", "input_text", ask),
        item(json!({"type": "UserMessage", "content": text(ask)})),
        item(json!({"type": "Reasoning", "summary_text": [], "raw_content": []})),
        item(
            json!({"type": "AgentMessage", "phase": "commentary", "content": text("先看导出接口现在怎么取数。")}),
        ),
        run("rg -n 'fn export' src"),
        item(json!({"type": "FileChange", "changes": {
            "/dev/export-service/src/export.rs": {"type": "update"},
            "/dev/export-service/src/page.rs": {"type": "add"},
        }})),
        run("cargo test -p export"),
        model_copy("assistant", "output_text", answer),
        item(json!({"type": "AgentMessage", "phase": "final_answer", "content": text(answer)})),
    ]);
    let content: String = lines.iter().map(|line| format!("{line}\n")).collect();
    std::fs::write(path, content)
}

/// 在 Codex 的对话记录末尾写入新完成的一项。
fn append_codex_item(path: &Path, item: serde_json::Value) -> std::io::Result<()> {
    let line = json!({"type": "event_msg", "payload": {"type": "item_completed", "item": item}});
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    writeln!(file, "{line}")
}

/// 一张几 MB 的图：彩色渐变上撒满杂点，四周透明。
fn large_picture() -> String {
    let mut seed = 1u32;
    let picture = image::RgbaImage::from_fn(1536, 1024, |x, y| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let noise = (seed >> 27) as u8;
        let inside = (100..1436).contains(&x) && (100..924).contains(&y);
        let alpha = if inside { 255 } else { 0 };
        image::Rgba([
            (x / 8) as u8 + noise,
            (y / 6) as u8 + noise,
            90 + noise,
            alpha,
        ])
    });
    let mut png = std::io::Cursor::new(Vec::new());
    picture
        .write_to(&mut png, image::ImageFormat::Png)
        .expect("写进内存不会失败");
    base64::engine::general_purpose::STANDARD.encode(png.into_inner())
}

/// 仿照 Codex 全屏界面的历史里，一开始有多少条更早的输出。
const EARLIER: usize = 150;

/// 仿照 Codex 全屏界面的一屏：历史在上面，输入框固定在最下面，中间全是空行；带底色的行用空格补到整行宽。
///
/// `earlier` 是历史里有多少条更早的输出，`pages_up` 是翻上去了几页。和真的一样，每次翻一屏少一行，翻到头就停住；
/// 翻上去以后第一行固定显示这段回答对应的那句话，不算在历史里，输入框上面多一行提示。
/// 返回这一屏的文字，以及实际翻到了第几页。
fn codex_screen(earlier: usize, pages_up: usize) -> (String, usize) {
    let padded = |text: &str| format!("{text:<100}");
    let mut latest = vec![
        "  >_ OpenAI Codex (v0.80.0)".to_owned(),
        "     ~/dev/export-service".to_owned(),
        "  permissions: full access".to_owned(),
        String::new(),
        String::new(),
        padded(
            "› 把导出接口改成分页的，每页 200 条，超过一万条时改成后台任务并在完成后通知，接口文档也一起更新。",
        ),
        String::new(),
        String::new(),
        padded("▸ Worked for 1m 12s • 10:42"),
        String::new(),
        "• 改好了，每页 200 条；超过一万条走后台任务。".to_owned(),
        "  测试：cargo test -p export 全部通过。".to_owned(),
    ];
    latest.extend(std::iter::repeat_n(String::new(), 54));
    let height = latest.len();
    let history: Vec<String> = (1..=earlier)
        .map(|n| format!("第 {n} 条更早的输出"))
        .chain(latest)
        .collect();
    let most = (history.len() - height).div_ceil(height - 1);
    let pages_up = pages_up.min(most);
    let start = (history.len() - height).saturating_sub(pages_up * (height - 1));
    let mut lines = history[start..start + height].to_vec();
    if pages_up > 0 {
        lines.insert(0, padded("› 先把以前的输出逐条列出来，每条单独一行"));
    }
    lines.push(if pages_up == 0 {
        String::new()
    } else {
        format!("{:>60}", "↓ Back to bottom · esc")
    });
    lines.push(padded("› Ask Codex to do anything"));
    lines.push(String::new());
    lines.push("  gpt-5 high · context 82% left · ~/dev/export-service".to_owned());
    lines.push("  ← for agents · ? for shortcuts".to_owned());
    (lines.join("\n"), pages_up)
}

/// 仿照 Claude Code 全屏界面翻上去 `pages_up` 页的一屏，返回文字和实际翻到了第几页。
///
/// 和真的一样，每次翻半屏；回答比一屏长时，对应的那句话盖在第一行上；翻上去以后，正文最后一行的末尾写着怎么回去。
/// 正文有长有短，在手机上折成的行数不一样，每一屏的高度也就不一样。
fn claude_screen(pages_up: usize) -> (String, usize) {
    const HEIGHT: usize = 60;
    let mut history = vec!["✻ Claude Code".to_owned(), String::new()];
    for (asked, places) in [
        ("逐处列出要改的地方", 1..=120),
        ("再写清楚每处的原因", 121..=260),
    ] {
        history.extend([
            format!("❯ {asked}，"),
            "  不要省略".to_owned(),
            String::new(),
        ]);
        let mut first = true;
        for n in places {
            let reason = if n % 7 == 0 {
                "，这里读的是旧的配置项，改完以后要连同调用它的三个接口一起核对，再补上对应的测试，最后更新接口文档"
            } else {
                ""
            };
            // 回答的第一行顶格有标记，手机靠它认出你发的话到哪里为止。
            let mark = if first { '⏺' } else { ' ' };
            first = false;
            history.push(format!("{mark} 第 {n} 处{reason}"));
            if n % 10 == 0 {
                history.push(String::new());
            }
        }
    }
    let most = (history.len() - HEIGHT).div_ceil(HEIGHT / 2);
    let pages_up = pages_up.min(most);
    let start = (history.len() - HEIGHT).saturating_sub(pages_up * HEIGHT / 2);
    let mut lines = history[start..start + HEIGHT].to_vec();
    let asked = history[..start].iter().rfind(|line| line.starts_with('❯'));
    if let Some(asked) = asked.filter(|_| !lines[0].starts_with('❯')) {
        lines[0] = format!("{asked} 不要省略");
    }
    if pages_up > 0 {
        let last = lines.last_mut().expect("一屏有 60 行");
        *last = format!("{last:<90}Jump to bottom (click) ↓");
    }
    lines.extend(
        ["─".repeat(142), "❯\u{a0}".to_owned(), "─".repeat(142)]
            .into_iter()
            .chain(["  [Opus] │ demo-limit │ Context ████░░░░ 48%".to_owned()]),
    );
    (lines.join("\n"), pages_up)
}

/// 仿照 Claude Code 在 142 列的窗口里的一屏：长句、长命令、中文表格、带标题的横线和状态栏，用来看排版。
fn wide_screen() -> String {
    const COLUMNS: usize = 142;
    let cells = |text: &str| -> usize {
        text.chars()
            .map(|c| if c >= '\u{2e80}' { 2 } else { 1 })
            .sum()
    };
    let widths = [6, 18, 8, 28, 30];
    let border = |left: &str, middle: &str, right: &str| {
        let columns: Vec<String> = widths.iter().map(|width| "─".repeat(width + 2)).collect();
        format!("  {left}{}{right}", columns.join(middle))
    };
    let row = |texts: [&str; 5]| {
        let columns: Vec<String> = texts
            .iter()
            .zip(widths)
            .map(|(text, width)| format!(" {text}{} ", " ".repeat(width - cells(text))))
            .collect();
        format!("  │{}│", columns.join("│"))
    };
    let title = " 字幕需求 ──";
    [
        "❯ 核实三个环境现在能不能用，逐条写清楚依据，没有上线的按原来的流程安排",
        "",
        "⏺ 要逐条核实 5 项，而且只能查现有记录，不补测。我先查三个环境的当前状态，再对照它引用的代码位置，",
        "  最后把结论整理成表格。",
        "",
        "⏺ 查询开关、分支与执行器 · 7s",
        "  ⎿  $ S=scripts/config; echo '== 开关'; node $S/flags.js get subtitle --env testing --source active --json | tail -1",
        "",
        &border("┌", "┬", "┐"),
        &row(["环境", "分支", "开关", "执行器", "结论"]),
        &border("├", "┼", "┤"),
        &row(["测试", "develop", "已打开", "worker-test-01 (2 个进程)", "可以使用，字幕 8 秒内返回"]),
        &border("├", "┼", "┤"),
        &row(["正式", "main", "未打开", "没有部署", "等排期，按原流程上线"]),
        &border("└", "┴", "┘"),
        "",
        "⏺ 核对完了，正式环境还不能用。",
        "",
        &format!("{}{title}", "─".repeat(COLUMNS - cells(title))),
        "❯\u{a0}",
        &"─".repeat(COLUMNS),
        "  [Opus] │ demo-subtitle git:(feat/subtitle*) │ Context ████████░░░░░░ 48% │ Usage ██░░░░░░░░ 21%",
        "  ⏵⏵ bypass permissions on (shift+tab to cycle)",
    ]
    .join("\n")
}

/// 带编号的若干行，每行写着 `label` 和第几行。
fn numbered(label: &str, count: usize) -> String {
    (1..=count).map(|n| format!("{label} {n} 行\n")).collect()
}

const DIALOG: &str = "Bash command\n\n  git push origin feature/rate-limit\n\nDo you want to proceed?\n❯ 1. Yes\n  2. Yes, and don't ask again\n  3. No\n";

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let relay = option("--relay").unwrap_or_default();
    let state = PathBuf::from(option("--state").ok_or("缺少 --state")?);
    let code = std::env::var("CH_RELAY_ACCESS_CODE").unwrap_or_default();
    std::fs::create_dir_all(&state)?;
    let transcript = state.join("demo-transcript.jsonl");
    write_transcript(&transcript)?;
    let long_steps = state.join("demo-long-steps.jsonl");
    write_long_steps(&long_steps)?;

    let fake = Arc::new(FakeCmux::new());
    fake.add_workspace("W1", "接口限流改造");
    fake.add_session("W1", "S1", "Claude Code", idle_agent());
    // agent 会把标题改成一整句话，用来看各处放不放得下。
    fake.add_session(
        "W1",
        "S2",
        "把导出接口改成分批读取，并给每一批加上进度提示和失败重试",
        idle_agent(),
    );
    fake.add_workspace("W2", "日志排查");
    fake.add_session("W2", "S3", "终端", plain_terminal());
    fake.add_session("W2", "S4", "整理发布说明", running_agent());
    // 新建工作区要选目录，Mac 端会核对目录存在，所以用状态目录下真实建出来的两个。
    for (workspace, name) in [("W1", "rate-limit"), ("W2", "log-tools")] {
        let directory = state.join("projects").join(name);
        std::fs::create_dir_all(&directory)?;
        fake.set_directory(workspace, &directory.to_string_lossy());
    }
    // 旁边的其他文件夹：比新建页一次列得下的多，还有不该出现的隐藏文件夹和文件。
    for name in [
        "billing",
        "catalog",
        "export",
        "invoice",
        "login/src",
        "login/tests",
        "release-notes",
        "report-web",
        "search",
        "thumbnail",
        "video-subtitle",
        ".cache",
    ] {
        std::fs::create_dir_all(state.join("projects").join(name))?;
    }
    std::fs::write(state.join("projects/notes.txt"), "")?;
    // 只有一个会话，工作区就用它的标题命名，真实的 cmux 里大多是这样。
    fake.add_workspace("W4", "修复导出超时并补上失败重试");
    fake.add_session("W4", "S5", "修复导出超时并补上失败重试", running_agent());
    for (surface, agent) in [
        ("S1", AgentKind::ClaudeCode),
        ("S2", AgentKind::Codex),
        ("S4", AgentKind::Other),
        ("S5", AgentKind::ClaudeCode),
    ] {
        fake.set_agent(surface, agent);
    }
    fake.add_workspace("W3", "演示");
    fake.add_session("W3", "CTL", "演示控制", plain_terminal());
    let rollout = state.join("rollout-demo.jsonl");
    write_codex_rollout(&rollout)?;
    fake.set_transcript(
        "S1",
        Transcript {
            path: transcript,
            format: TranscriptFormat::ClaudeCode,
        },
    );
    fake.set_transcript(
        "S2",
        Transcript {
            path: rollout.clone(),
            format: TranscriptFormat::Codex,
        },
    );
    fake.set_text(
        "S1",
        "❯ 把限流阈值改成按账号配置\n\n⏺ 测试通过，接下来推送到远程。\n\n────\n❯\u{a0}\n────\n",
    );
    fake.set_text("S2", &codex_screen(EARLIER, 0).0);
    let mut log = String::from("$ tail -f app.log");
    let mut logged = 0;
    let mut write_log = |fake: &FakeCmux, lines: u32| {
        for _ in 0..lines {
            logged += 1;
            log.push_str(&format!("\n10:42:07 INFO 第 {logged} 行"));
        }
        fake.set_text("S3", &log);
    };
    write_log(&fake, 500);
    fake.set_text(
        "CTL",
        "可用的词：wait、wait-twice、idle、wide、ask、hidden、input-off、refuse、slow、close、close-codex\n",
    );

    let directory = Arc::new(SessionDirectory::new(fake.clone()));
    directory.refresh_all().await;
    // 麦克风用替身：不碰真实的音频设备，也不向屏幕发键，只记数。
    let mic = FakeMic::new();
    let host = HostRuntime::start(
        HostStore::new(&state),
        fake.clone(),
        directory.clone(),
        Some(mic.clone()),
    )?;
    host.save_settings("演示 Mac", &relay, &code)?;
    if let Some(site) = option("--web") {
        let tunnel: Arc<dyn Tunnel> = if std::env::args().any(|argument| argument == "--tailscale")
        {
            Arc::new(Tailscale)
        } else {
            Arc::new(ThisMac)
        };
        host.offer_web(PathBuf::from(site), tunnel, Arc::new(Reported))?;
        host.set_web_enabled(true)?;
    }
    // 等本机的局域网地址探测出来(最多 2 秒)，配对文本里才带得上。
    let mut ready = host.state();
    let _ = tokio::time::timeout(
        Duration::from_secs(2),
        ready.wait_for(|state| !state.lan.is_empty()),
    )
    .await;
    // 打印两份配对文本：第二份用来更换 Mac。它换了个名称，并且只给一个接上以后 2 秒才转到 Mac 端的地址，
    // 流程里才来得及在配对途中返回。
    let issue = || host.issue_pairing().ok_or("没有可以连接的地址");
    println!("{}", issue()?);
    let gate = tokio::net::TcpListener::bind(("0.0.0.0", 0)).await?;
    let mut slow = PairingPayload::decode(&issue()?)?;
    let real = slow.lan.first().cloned().ok_or("没有局域网地址")?;
    let (address, _) = real.rsplit_once(':').ok_or("没有局域网地址")?;
    slow.lan = vec![format!("{address}:{}", gate.local_addr()?.port())];
    tokio::spawn(async move {
        while let Ok((mut phone, _)) = gate.accept().await {
            let real = real.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(2)).await;
                if let Ok(mut mac) = tokio::net::TcpStream::connect(real).await {
                    let _ = tokio::io::copy_bidirectional(&mut phone, &mut mac).await;
                }
            });
        }
    });
    slow.mac_name = "书房的 Mac".to_owned();
    println!("{}", slow.encode());

    // 手机上线、离线时各打印一行，联调时据此看连接是否还在。
    let mut states = host.state();
    tokio::spawn(async move {
        let mut online = usize::MAX;
        let mut site = None;
        loop {
            let state = states.borrow_and_update().clone();
            if let Some(WebState::On(address)) = &state.web
                && site.as_ref() != Some(address)
            {
                println!("网页 {address}");
                site = Some(address.clone());
            }
            let now = state.devices.iter().filter(|device| device.online).count();
            if now != online {
                online = now;
                println!("在线手机 {online}");
            }
            if states.changed().await.is_err() {
                return;
            }
        }
    });

    // 假 cmux 没有事件流，定时刷新目录；同时看“演示控制”会话收到了什么词。
    let mut handled = 0;
    let mut pages_up = 0usize;
    let mut earlier = EARLIER;
    // 收到 claude 之后，“Claude Code”会话也能翻页，这是它翻上去了几页。
    let mut claude_pages = None;
    let mut after_page_up: Option<(InputState, String)> = None;
    // 在“日志排查”里启动的 Codex 要写的记录，启动过才有。
    let mut fresh: Option<PathBuf> = None;
    // `wait`、`wait-later` 弹出的确认框答复了没有；没有弹出过时为空。
    let mut answered = None;
    let mut keys = String::from("按键：");
    let mut heard = (0, 0);
    // 收到 hidden 之后不再定时刷新目录，直到收到别的词：多出来的会话只有手机主动要清单时才看得到。
    let mut frozen = false;
    for round in 1u32.. {
        tokio::time::sleep(Duration::from_millis(300)).await;
        if round % 7 == 0 {
            write_log(&fake, 1);
        }
        // 麦克风模式送到的音频帧和按键显示在“演示控制”的画面上，界面流程测试靠它确认声音确实到了 Mac 端。
        let now = (mic.played().len(), mic.keys().len());
        if now != heard {
            heard = now;
            fake.set_text(
                "CTL",
                &format!("{keys}\n麦克风：播放了 {} 帧，发键 {} 次", now.0, now.1),
            );
        }
        let sent = fake.sent();
        for (surface, input) in &sent[handled..] {
            // Codex 的全屏界面自己翻页。
            if surface == "S2" {
                let wanted = match input {
                    SentInput::Key(TerminalKey::PageUp) => pages_up + 1,
                    SentInput::Key(TerminalKey::PageDown) => pages_up.saturating_sub(1),
                    // 提交文字、回车和 Esc 会回到最新的一屏，别的键不会，和真的一样。
                    SentInput::Key(TerminalKey::Enter | TerminalKey::Escape)
                    | SentInput::Paste { submit: true, .. } => 0,
                    _ => pages_up,
                };
                let (screen, shown) = codex_screen(earlier, wanted);
                pages_up = shown;
                fake.set_text("S2", &screen);
            }
            if surface == "S1"
                && let Some(pages) = claude_pages
            {
                let wanted = match input {
                    SentInput::Key(TerminalKey::PageUp) => pages + 1,
                    SentInput::Key(TerminalKey::PageDown) => usize::saturating_sub(pages, 1),
                    _ => pages,
                };
                let (screen, shown) = claude_screen(wanted);
                claude_pages = Some(shown);
                fake.set_text("S1", &screen);
                if matches!(input, SentInput::Key(TerminalKey::PageUp))
                    && let Some((state, text)) = after_page_up.take()
                {
                    let fake = fake.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(8)).await;
                        if !state.agent {
                            fake.remove_agent("S1");
                        }
                        fake.set_input_state("S1", state);
                        fake.set_text("S1", &text);
                    });
                }
            }
            if surface == "S1"
                && matches!(input, SentInput::Key(TerminalKey::Enter))
                && let Some(again) = answered
            {
                answered = Some(true);
                let more = if again {
                    "又收到一次回车。\n"
                } else {
                    ""
                };
                fake.set_input_state("S1", idle_agent());
                fake.set_text("S1", &format!("⏺ 已经推送到远程。\n{more}"));
            }
            // 发给 Codex 的话写进它的记录，和真实的一样。
            if surface == "S2"
                && let SentInput::Paste { text, submit: true } = input
            {
                append_codex_item(
                    &rollout,
                    json!({"type": "UserMessage", "content": [{"type": "text", "text": text}]}),
                )?;
            }
            if surface == "S3"
                && let Some(record) = &fresh
                && let SentInput::Paste { text, submit: true } = input
            {
                append_codex_item(
                    record,
                    json!({"type": "UserMessage", "content": [{"type": "text", "text": text}]}),
                )?;
                fake.set_transcript(
                    "S3",
                    Transcript {
                        path: record.clone(),
                        format: TranscriptFormat::Codex,
                    },
                );
            }
            if surface != "CTL" {
                continue;
            }
            let word = match input {
                SentInput::Text(word) | SentInput::Paste { text: word, .. } => word,
                // 收到的按键显示在画面上，界面流程测试靠它确认按键送到了。
                SentInput::Key(key) => {
                    keys.push_str(key.cmux_name());
                    keys.push(' ');
                    fake.set_text("CTL", &keys);
                    continue;
                }
            };
            frozen = word.trim() == "hidden";
            match word.trim() {
                "hidden" => fake.add_session("W2", "S9", "刚打开的终端", idle_agent()),
                "steps" => fake.set_transcript(
                    "S1",
                    Transcript {
                        path: long_steps.clone(),
                        format: TranscriptFormat::ClaudeCode,
                    },
                ),
                "slow" => fake.delay_transcripts(Duration::from_millis(1500)),
                "slow-screen" => fake.delay_terminals(Duration::from_millis(1800)),
                "quick-screen" => fake.delay_terminals(Duration::ZERO),
                "slow-send" => {
                    fake.delay_input(Duration::from_secs(9));
                    fake.set_text("CTL", "收输入多花 9 秒\n");
                }
                "no-submit" => {
                    fake.break_submit();
                    fake.set_text("CTL", "收文字不提交\n");
                }
                "start-codex" => {
                    fake.set_agent("S3", AgentKind::Codex);
                    fake.set_input_state("S3", idle_agent());
                    fresh = Some(state.join("rollout-fresh.jsonl"));
                }
                "scroll-back" => {
                    let (screen, shown) = codex_screen(earlier, pages_up + 3);
                    pages_up = shown;
                    fake.set_text("S2", &screen);
                }
                "busy" => {
                    earlier += 500;
                    let away = if pages_up == 0 { 0 } else { pages_up + 8 };
                    let (screen, shown) = codex_screen(earlier, away);
                    pages_up = shown;
                    fake.set_text("S2", &screen);
                }
                "wait" => {
                    answered = Some(false);
                    fake.set_input_state("S1", waiting_for_user());
                    fake.set_text("S1", DIALOG);
                }
                "wait-later" => {
                    let dialog = format!("{}{DIALOG}", numbered("改动的第", 60));
                    after_page_up = Some((waiting_for_user(), dialog));
                    answered = Some(false);
                }
                "exit-later" => {
                    answered = None;
                    after_page_up = Some((plain_terminal(), numbered("命令输出的第", 300)));
                }
                "wait-twice" => {
                    let fake = fake.clone();
                    tokio::spawn(async move {
                        // 第一次多等一会儿：模拟器上走回列表、再点开那个会话要十几秒。
                        for (seconds, waiting) in [(20, true), (8, false), (8, true)] {
                            tokio::time::sleep(Duration::from_secs(seconds)).await;
                            let state = if waiting {
                                waiting_for_user()
                            } else {
                                idle_agent()
                            };
                            fake.set_input_state("S1", state);
                        }
                    });
                }
                "idle" => fake.set_input_state("S1", idle_agent()),
                "wide" => fake.set_text("S1", &wide_screen()),
                "claude" => {
                    claude_pages = Some(0);
                    fake.set_input_state("S1", idle_agent());
                    fake.set_text("S1", &claude_screen(0).0);
                }
                "ask" => {
                    // 提问以后接着工作，cmux 看不出它在等人。
                    let working = InputState {
                        lifecycle: Lifecycle::Running,
                        ..idle_agent()
                    };
                    fake.set_input_state("S2", working);
                    append_codex_item(
                        &rollout,
                        json!({
                            "type": "AgentMessage", "id": "call_demo", "delivery": "async",
                            "content": [{"type": "text", "text": "导出失败的那几页怎么处理？\n\n1. 自动重试三次\n2. 跳过并记下来"}],
                            "questions": [{
                                "title": "导出失败的那几页怎么处理？",
                                "options": ["自动重试三次", "跳过并记下来"],
                            }],
                        }),
                    )?;
                }
                "draw" => append_codex_item(
                    &rollout,
                    json!({
                        "type": "Extension", "kind": "image_gen.generation", "id": "draw_demo",
                        "status": "completed", "result": large_picture(),
                    }),
                )?,
                "input-off" => {
                    host.set_input_allowed(false)?;
                    let host = host.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(5)).await;
                        let _ = host.set_input_allowed(true);
                    });
                }
                "refuse" => {
                    fake.set_refusing(true);
                    let (fake, directory) = (fake.clone(), directory.clone());
                    tokio::spawn(async move {
                        // 在 iOS 模拟器上从会话走回列表要七八秒，留够时间。
                        tokio::time::sleep(Duration::from_secs(15)).await;
                        fake.set_refusing(false);
                        directory.refresh_all().await;
                    });
                }
                word @ ("close" | "close-codex") => {
                    let surface = if word == "close" { "S3" } else { "S2" };
                    let fake = fake.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(20)).await;
                        fake.remove_session(surface);
                    });
                }
                _ => {}
            }
        }
        handled = sent.len();
        if !frozen {
            directory.refresh_all().await;
        }
    }
    Ok(())
}
