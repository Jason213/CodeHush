//! 读取 agent 的对话记录文件，整理成可以在手机上显示的条目。认识 Claude Code 和 Codex 的记录。
//!
//! 记录文件每行一个 JSON，只会在末尾追加。读取时从后往前一段一段地取，只解析完整落在一段里的行。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_json::Value;

/// 一次读取的字节数。
const CHUNK_BYTES: u64 = 256 * 1024;
/// 一行比一段还长时，段长最多放大到多少倍(8 MiB)。带图片的行常常有几百 KB，Codex 生成的图实测到过 5 MB；
/// 再长的行跳过。
const MAX_GROWTH: u64 = 32;
/// Codex 生成图片这件事在记录里的种类。
const CODEX_PICTURE: &str = "image_gen.generation";
/// 为了找到可显示的内容，一次读取最多往回取多少段。
const MAX_CHUNKS: usize = 64;
/// 一页读够这么多条就不再往前读。真实记录里一段常常只有十来条。
const TARGET_ITEMS: usize = 100;
/// 一页最多多少条。
pub(crate) const MAX_ITEMS: usize = 200;
/// 一条内容最多多少个字符，超过的截断。
pub(crate) const MAX_ITEM_CHARS: usize = 4000;
/// 一页的文字最多多少字节，给通道上单条信息的上限留出余量。
pub(crate) const MAX_PAGE_BYTES: usize = 400 * 1024;
/// 工具摘要最多多少个字符。
const MAX_SUMMARY_CHARS: usize = 120;
/// 用户记录里由程序注入、不是用户自己写的内容的开头。
const INJECTED_PREFIXES: [&str; 8] = [
    "<system-reminder>",
    "<command-name>",
    "<command-message>",
    "<local-command-stdout>",
    "<local-command-stderr>",
    "<local-command-caveat>",
    "<task-notification>",
    "<user-prompt-submit-hook>",
];

/// 对话记录是哪种 agent 写的，决定每一行怎么解析。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranscriptFormat {
    /// Claude Code 的记录。
    ClaudeCode,
    /// Codex 的记录。
    Codex,
}

/// 一份对话记录：文件的位置和格式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transcript {
    /// 记录文件。
    pub path: PathBuf,
    /// 文件的格式。
    pub format: TranscriptFormat,
}

/// 一条内容是谁说的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Speaker {
    /// 用户。
    User,
    /// agent 的回复。
    Assistant,
    /// 一次工具调用的摘要。
    Tool,
}

/// 对话里的一条内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptItem {
    /// 在这份记录里不变的标识，同一条内容每次读到都相同。
    pub id: String,
    /// 谁说的。
    pub speaker: Speaker,
    /// 文字。agent 的回复是 Markdown。
    pub text: String,
    /// 随这一条显示的图片，用 [`read_image`] 读取内容。
    pub images: Vec<String>,
}

/// 对话里的一张图片。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptImage {
    /// 图片的类型，如 `image/png`。
    pub mime: String,
    /// Base64 编码的内容。
    pub data: String,
}

/// 一行记录里的条目，以及随第一条显示的图片有几张。
type ParsedLine = (Vec<(Speaker, String)>, usize);

/// 对话记录的一页，按时间先后排列。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TranscriptPage {
    /// 这一页的内容。
    pub items: Vec<TranscriptItem>,
    /// 再往前读时传回的位置；没有更早的内容时为空。
    pub next_before: Option<u64>,
}

/// 读取对话记录里最新的一页；给出 `before` 时读取它之前的一页。
///
/// # 错误
/// 文件不存在或无法读取时返回错误。
pub fn read_page(transcript: &Transcript, before: Option<u64>) -> io::Result<TranscriptPage> {
    read_page_with(transcript, before, CHUNK_BYTES, TARGET_ITEMS)
}

/// 读取对话里的一张图片，`id` 来自 [`TranscriptItem::images`]。记录里没有这张图时为空。
///
/// # 错误
/// 文件不存在或无法读取时返回错误。
pub fn read_image(transcript: &Transcript, id: &str) -> io::Result<Option<TranscriptImage>> {
    let place = id
        .split_once(':')
        .and_then(|(offset, index)| Some((offset.parse().ok()?, index.parse().ok()?)));
    let Some((offset, index)) = place else {
        return Ok(None);
    };
    let mut file = File::open(&transcript.path)?;
    file.seek(SeekFrom::Start(offset))?;
    let mut line = Vec::new();
    BufReader::new(file)
        .take(CHUNK_BYTES * MAX_GROWTH)
        .read_until(b'\n', &mut line)?;
    let Ok(record) = serde_json::from_slice::<Value>(&line) else {
        return Ok(None);
    };
    let found = match transcript.format {
        TranscriptFormat::ClaudeCode => claude_content(&record)
            .and_then(|(_, content)| claude_images(content).nth(index))
            .and_then(|source| Some((source["media_type"].as_str()?, source["data"].as_str()?))),
        // 一行只有一张。记录里不写类型，实测都是 PNG。
        TranscriptFormat::Codex => Some(&record["payload"]["item"])
            .filter(|item| item["kind"] == CODEX_PICTURE && index == 0)
            .and_then(|item| item["result"].as_str())
            .filter(|data| !data.is_empty())
            .map(|data| ("image/png", data)),
    };
    Ok(found.map(|(mime, data)| TranscriptImage {
        mime: mime.to_owned(),
        data: data.to_owned(),
    }))
}

fn read_page_with(
    transcript: &Transcript,
    before: Option<u64>,
    chunk: u64,
    target: usize,
) -> io::Result<TranscriptPage> {
    let parse: fn(&[u8]) -> ParsedLine = match transcript.format {
        TranscriptFormat::ClaudeCode => parse_claude_line,
        TranscriptFormat::Codex => parse_codex_line,
    };
    let mut file = File::open(&transcript.path)?;
    let len = file.metadata()?.len();
    let mut end = before.unwrap_or(len).min(len);
    // 已经读到的行，按文件里的先后；每行带它在文件里的位置。
    let mut lines: Vec<(u64, ParsedLine)> = Vec::new();
    // 最新的一页还要带上用户发了、agent 还没取走的话，它们排在最后。
    if before.is_none() && transcript.format == TranscriptFormat::ClaudeCode {
        lines = waiting_prompts(&mut file, len)?;
    }
    let mut count = lines.len();
    let mut size = chunk;
    for _ in 0..MAX_CHUNKS {
        if end == 0 || count >= target {
            break;
        }
        let start = end.saturating_sub(size);
        let mut buf = vec![0u8; (end - start) as usize];
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut buf)?;
        // 只取完整落在这一段里的行：开头半行属于更早的一段，末尾半行可能还没写完。
        let first = if start == 0 {
            Some(0)
        } else {
            buf.iter().position(|byte| *byte == b'\n').map(|at| at + 1)
        };
        // 这一段里只有一行的一部分，或唯一的换行在段尾：这一行比一段还长。放大再读，放大到头还不够就跳过它。
        let begin = match first {
            Some(begin) if start == 0 || begin < buf.len() => begin,
            _ => {
                if size < chunk * MAX_GROWTH {
                    size *= 2;
                } else {
                    end = start;
                    size = chunk;
                }
                continue;
            }
        };
        size = chunk;
        let stop = buf
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |at| at + 1);
        if begin >= stop {
            // 换行之前的那一行没有完整落在这一段里，以它的结尾为界重新取一段。
            end = if start == 0 { 0 } else { start + begin as u64 };
            continue;
        }
        let first_line = start + begin as u64;
        let mut earlier = Vec::new();
        let mut offset = first_line;
        for raw in buf[begin..stop].split(|byte| *byte == b'\n') {
            let parsed = parse(raw);
            if !parsed.0.is_empty() {
                count += parsed.0.len();
                earlier.push((offset, parsed));
            }
            offset += raw.len() as u64 + 1;
        }
        // 这一段比已经读到的更早，接在前面。
        earlier.append(&mut lines);
        lines = earlier;
        end = first_line;
    }
    // 条目太多或文字太长时只留最后一部分，整行整行地去掉，更早的留给下一页。
    let size =
        |items: &[(Speaker, String)]| items.iter().map(|(_, text)| text.len()).sum::<usize>();
    let mut bytes: usize = lines.iter().map(|(_, (items, _))| size(items)).sum();
    let mut kept = 0;
    while (count > MAX_ITEMS || bytes > MAX_PAGE_BYTES) && kept + 1 < lines.len() {
        count -= lines[kept].1.0.len();
        bytes -= size(&lines[kept].1.0);
        kept += 1;
    }
    let next = if kept == 0 { end } else { lines[kept].0 };
    let items = lines
        .into_iter()
        .skip(kept)
        .flat_map(|(offset, (parsed, images))| {
            parsed
                .into_iter()
                .enumerate()
                .map(move |(index, (speaker, text))| TranscriptItem {
                    id: format!("{offset}:{index}"),
                    speaker,
                    text,
                    images: (0..if index == 0 { images } else { 0 })
                        .map(|image| format!("{offset}:{image}"))
                        .collect(),
                })
        })
        .collect();
    Ok(TranscriptPage {
        items,
        next_before: (next > 0).then_some(next),
    })
}

/// 用户发了、agent 还没取走的话，按先后，连同所在行的位置。
///
/// agent 正在工作时，用户发的话先记成排队，几秒到几十秒后被取走才有自己的记录。只看文件末尾的一段：
/// 排得更早的极少见，漏了也只是晚一点显示。
fn waiting_prompts(file: &mut File, len: u64) -> io::Result<Vec<(u64, ParsedLine)>> {
    let start = len.saturating_sub(CHUNK_BYTES);
    let mut buf = vec![0u8; (len - start) as usize];
    file.seek(SeekFrom::Start(start))?;
    file.read_exact(&mut buf)?;
    let mut waiting: Vec<(u64, String)> = Vec::new();
    let mut offset = start;
    for raw in buf.split(|byte| *byte == b'\n') {
        // 开头半行、末尾没写完的半行都不是完整的 JSON，解析不出来。
        if let Ok(record) = serde_json::from_slice::<QueueRecord>(raw)
            && record.kind == "queue-operation"
        {
            match record.operation.as_str() {
                "enqueue" => waiting.push((offset, record.content)),
                "remove" => {
                    if let Some(at) = waiting.iter().position(|(_, text)| *text == record.content) {
                        waiting.remove(at);
                    }
                }
                // 全部收回去改，或 agent 停下来开始处理排队的内容。后一种记录不说是哪一条，宁可少显示一会儿。
                _ => waiting.clear(),
            }
        }
        offset += raw.len() as u64 + 1;
    }
    Ok(waiting
        .into_iter()
        .filter_map(|(offset, text)| Some((offset, (vec![text_item(Speaker::User, &text)?], 0))))
        .collect())
}

/// Claude Code 记录里排队的一步操作。其他种类的记录没有 `operation`，也按它解析，再看种类。
#[derive(Deserialize)]
struct QueueRecord {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    operation: String,
    #[serde(default)]
    content: String,
}

/// 最多保留 `limit` 个字符，截断时在末尾加省略号。
fn clip(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    }
}

/// 这一行是不是 Claude Code 在粘贴的长文字前后加的标签。标签总是单独成行，不是用户写的。
fn is_paste_tag(line: &str) -> bool {
    let line = line.trim();
    let opens =
        line.starts_with("<pasted_content id=\"") || line.starts_with("</pasted_content id=\"");
    opens && line.ends_with("\">")
}

/// 一段文字整理成一条内容。空白，或用户记录里由程序注入的内容不算。
fn text_item(speaker: Speaker, text: &str) -> Option<(Speaker, String)> {
    let by_user = speaker == Speaker::User;
    let lines: Vec<_> = text
        .lines()
        .filter(|line| !(by_user && is_paste_tag(line)))
        .collect();
    let text = lines.join("\n");
    let text = text.trim();
    let injected = by_user
        && INJECTED_PREFIXES
            .iter()
            .any(|prefix| text.starts_with(prefix));
    (!text.is_empty() && !injected).then(|| (speaker, clip(text, MAX_ITEM_CHARS)))
}

/// 路径里的文件名。
fn base_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// 一次工具调用的一行摘要：做了什么、对象是谁。
fn tool_summary(name: &str, input: &Value) -> String {
    let field = |key: &str| input[key].as_str().unwrap_or_default();
    let file_name = |key: &str| base_name(field(key));
    let summary = match name {
        "Bash" => format!(
            "运行 {}",
            field("command").lines().next().unwrap_or_default()
        ),
        "Read" => format!("读取 {}", file_name("file_path")),
        "Write" => format!("写入 {}", file_name("file_path")),
        "Edit" | "MultiEdit" => format!("编辑 {}", file_name("file_path")),
        "NotebookEdit" => format!("编辑 {}", file_name("notebook_path")),
        "Grep" | "Glob" => format!("搜索 {}", field("pattern")),
        _ => match field("description") {
            "" => name.to_owned(),
            description => format!("{name}：{description}"),
        },
    };
    clip(summary.trim(), MAX_SUMMARY_CHARS)
}

/// Claude Code 记录里的一行是谁说的、内容是什么。不属于用户看到的对话时为空。
fn claude_content(record: &Value) -> Option<(Speaker, &Value)> {
    let queued = &record["attachment"];
    let (speaker, content) = match record["type"].as_str() {
        Some("user") => (Speaker::User, &record["message"]["content"]),
        Some("assistant") => (Speaker::Assistant, &record["message"]["content"]),
        // agent 正在工作时用户发的话不记成 user，而是排队的附件；程序和别的 agent 也用它排队。
        Some("attachment")
            if queued["type"] == "queued_command"
                && queued["commandMode"] == "prompt"
                && queued["origin"]["kind"] == "human" =>
        {
            (Speaker::User, &queued["prompt"])
        }
        _ => return None,
    };
    // 子代理的对话、程序自己加的说明和自动压缩时生成的摘要，都不属于用户看到的对话。
    let hidden = record["isSidechain"] == true
        || record["isMeta"] == true
        || record["isCompactSummary"] == true;
    (!hidden).then_some((speaker, content))
}

/// 一段内容里的图片，按先后：用户贴的，和工具读到的(在工具结果里)。得到的是图片的来源字段。
fn claude_images(content: &Value) -> impl Iterator<Item = &Value> {
    content
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|block| match block["type"].as_str() {
            Some("tool_result") => block["content"].as_array().map_or(&[][..], Vec::as_slice),
            _ => std::slice::from_ref(block),
        })
        .filter(|block| block["type"] == "image" && block["source"]["type"] == "base64")
        .map(|block| &block["source"])
}

/// 解析 Claude Code 对话记录的一行。不是对话内容的行得到空列表。
fn parse_claude_line(line: &[u8]) -> ParsedLine {
    let Ok(record) = serde_json::from_slice::<Value>(line) else {
        return ParsedLine::default();
    };
    let Some((speaker, content)) = claude_content(&record) else {
        return ParsedLine::default();
    };
    let images = claude_images(content).count();
    let mut items: Vec<_> = match content {
        Value::String(text) => text_item(speaker, text).into_iter().collect(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|block| match block["type"].as_str()? {
                "text" => text_item(speaker, block["text"].as_str()?),
                "tool_use" => Some((
                    Speaker::Tool,
                    tool_summary(block["name"].as_str().unwrap_or("工具"), &block["input"]),
                )),
                // 思考过程不显示，工具结果里只取图片。
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    if images > 0 && items.is_empty() {
        let pasted = content
            .as_array()
            .is_some_and(|blocks| blocks.iter().any(|block| block["type"] == "image"));
        let speaker = if pasted { speaker } else { Speaker::Tool };
        items.push((speaker, "图片".to_owned()));
    }
    (items, images)
}

/// Codex 记录里的一行，只取显示用得上的字段。其余字段(命令输出、文件内容等)解析时直接跳过。
#[derive(Deserialize)]
pub(crate) struct CodexRecord {
    pub(crate) payload: CodexPayload,
}

#[derive(Deserialize)]
pub(crate) struct CodexPayload {
    #[serde(rename = "type")]
    pub(crate) kind: String,
    pub(crate) item: Option<CodexItem>,
}

/// 一轮对话里完成的一项。各种项的字段不同，用到的都列成可以缺省的。
#[derive(Deserialize)]
pub(crate) struct CodexItem {
    #[serde(rename = "type")]
    pub(crate) kind: String,
    #[serde(default)]
    pub(crate) id: String,
    #[serde(default)]
    pub(crate) content: Vec<CodexText>,
    #[serde(default)]
    command: Vec<String>,
    #[serde(default)]
    changes: BTreeMap<String, IgnoredAny>,
    /// 扩展工具做的事，种类写在这里，如 [`CODEX_PICTURE`]。
    #[serde(default, rename = "kind")]
    extension: String,
    /// 生成的图片，Base64 编码。只看有没有，内容用 [`read_image`] 读取。
    result: Option<IgnoredAny>,
    /// 这条信息里向用户提的问题，文字和选项在 `content` 里也有一份。
    pub(crate) questions: Option<Vec<IgnoredAny>>,
}

#[derive(Deserialize)]
pub(crate) struct CodexText {
    #[serde(default)]
    pub(crate) text: String,
}

/// 用户在 Codex 的提问界面里给出的一个回答。
pub(crate) struct QuestionReply {
    answer: String,
    /// 答的是哪个问题：提问那条信息的标识，和它是其中第几个。
    pub(crate) question: (String, usize),
}

/// 用户的一条信息如果是在回答 Codex 的提问，取出其中的各个回答。
///
/// 这种信息是一对标签包着的 JSON，问题的标识又是写成文字的 JSON：`["工具名", "信息标识", 序号]`。
pub(crate) fn question_replies(text: &str) -> Option<Vec<QuestionReply>> {
    #[derive(Deserialize)]
    struct Raw {
        answer: String,
        #[serde(rename = "questionItemId")]
        question: String,
    }
    let body = text
        .trim()
        .strip_prefix("<send_user_message_question_reply>")?
        .strip_suffix("</send_user_message_question_reply>")?;
    let replies: Vec<Raw> = serde_json::from_str(body).ok()?;
    replies
        .into_iter()
        .map(|raw| {
            let (_, item, index) =
                serde_json::from_str::<(IgnoredAny, String, usize)>(&raw.question).ok()?;
            Some(QuestionReply {
                answer: raw.answer,
                question: (item, index),
            })
        })
        .collect()
}

/// 解析 Codex 对话记录的一行。不是对话内容的行得到空列表。
///
/// 同一段对话在记录里有两份：给模型的一份(`response_item`)和界面事件(`event_msg` 里的 `item_completed`)。
/// 只取后一份：它不含程序注入的环境说明，执行的命令和改动的文件也是现成的。
fn parse_codex_line(line: &[u8]) -> ParsedLine {
    let Ok(record) = serde_json::from_slice::<CodexRecord>(line) else {
        return ParsedLine::default();
    };
    let Some(item) = record
        .payload
        .item
        .filter(|_| record.payload.kind == "item_completed")
    else {
        return ParsedLine::default();
    };
    // 没有生成成功时 `result` 是空的。
    if item.extension == CODEX_PICTURE {
        let images = usize::from(item.result.is_some());
        return (vec![(Speaker::Tool, "生成图片".to_owned())], images);
    }
    let texts = |speaker| {
        item.content
            .iter()
            .filter_map(|block| text_item(speaker, &block.text))
            .collect()
    };
    let tool = |summary: String| vec![(Speaker::Tool, clip(summary.trim(), MAX_SUMMARY_CHARS))];
    let items = match item.kind.as_str() {
        "UserMessage" => match item
            .content
            .first()
            .and_then(|block| question_replies(&block.text))
        {
            Some(replies) => replies
                .iter()
                .filter_map(|reply| text_item(Speaker::User, &reply.answer))
                .collect(),
            None => texts(Speaker::User),
        },
        "AgentMessage" => texts(Speaker::Assistant),
        // 命令是“外壳、参数、脚本”几段，脚本在最后。
        "CommandExecution" => item.command.last().map_or_else(Vec::new, |script| {
            tool(format!(
                "运行 {}",
                script.lines().next().unwrap_or_default()
            ))
        }),
        "FileChange" => match item.changes.keys().next() {
            Some(first) if item.changes.len() == 1 => tool(format!("编辑 {}", base_name(first))),
            Some(first) => tool(format!(
                "编辑 {} 等 {} 个文件",
                base_name(first),
                item.changes.len()
            )),
            None => Vec::new(),
        },
        // 思考过程、压缩上下文等不显示。
        _ => Vec::new(),
    };
    (items, 0)
}

/// 一条登记的记录是不是属于这个会话。
fn on_surface(session: &Value, surface_id: &str) -> bool {
    session["surface_id"]
        .as_str()
        .is_some_and(|id| id.eq_ignore_ascii_case(surface_id))
}

/// 从 `cmux sessions list --json` 的输出里找出一个会话里还在运行的 Codex 进程。
///
/// cmux 不把 Codex 的记录标成当前的，它登记的记录文件在 Codex 里另开对话之后也不再更新，
/// 所以这里只取进程号，记录文件要看这个进程实际打开着哪一个(见 [`open_files`])。
pub(crate) fn live_codex_pid(list: &Value, surface_id: &str) -> Option<u32> {
    let updated = |session: &Value| session["updated_at_unix"].as_f64().unwrap_or_default();
    list["sessions"]
        .as_array()?
        .iter()
        .filter(|session| {
            on_surface(session, surface_id)
                && session["agent"] == "codex"
                && session["stored_pid_exists"] == true
        })
        .max_by(|a, b| updated(a).total_cmp(&updated(b)))
        .and_then(|session| u32::try_from(session["pid"].as_u64()?).ok())
}

/// 一个 Codex 进程打开着的记录文件，以及它和别的进程之间的套接字。
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct OpenFiles {
    /// 记录文件。对话期间一直开着主对话的；派出子代理后，子代理的也同时开着(见 [`main_rollouts`])。
    pub(crate) rollouts: Vec<PathBuf>,
    /// 等别的进程连进来的套接字在这一端的编号。只有几个终端共用的后台进程才有。
    served: Vec<String>,
    /// 连着的套接字在对面那一端的编号。
    peers: Vec<String>,
}

impl OpenFiles {
    /// 是不是几个终端共用的后台进程。
    ///
    /// Codex 默认这样运行：记录都由后台打开，终端里的进程一份也不开，只连着后台。
    pub(crate) fn is_shared(&self) -> bool {
        !self.served.is_empty()
    }

    /// 是不是连着 `server` 这个后台进程。
    pub(crate) fn is_attached_to(&self, server: &Self) -> bool {
        self.peers.iter().any(|peer| server.served.contains(peer))
    }
}

/// 从 `lsof -Ftdn` 的输出里取出各个进程打开着的东西，按进程号。没有记录也没有套接字的不在里面。
pub(crate) fn open_files(lsof_output: &str) -> HashMap<u32, OpenFiles> {
    let mut found: HashMap<u32, OpenFiles> = HashMap::new();
    let (mut process, mut is_socket, mut device) = (None, false, "");
    for line in lsof_output.lines() {
        let Some((field, value)) = line.split_at_checked(1) else {
            continue;
        };
        match (field, process) {
            ("p", _) => process = value.parse().ok(),
            ("f", _) => (is_socket, device) = (false, ""),
            ("t", _) => is_socket = value == "unix",
            ("d", _) => device = value,
            ("n", Some(pid)) if is_socket => {
                if let Some(peer) = value.strip_prefix("->") {
                    found.entry(pid).or_default().peers.push(peer.to_owned());
                } else if value.starts_with('/') {
                    found.entry(pid).or_default().served.push(device.to_owned());
                }
            }
            ("n", Some(pid)) => {
                let name = Path::new(value).file_name().and_then(|name| name.to_str());
                if name.is_some_and(|name| name.starts_with("rollout-") && name.ends_with(".jsonl"))
                {
                    found.entry(pid).or_default().rollouts.push(value.into());
                }
            }
            _ => {}
        }
    }
    found
}

/// 一个 Codex 进程打开着的几份记录里，哪些是用户谈的主对话，最近写过的在前。
///
/// 子代理的记录在第一行写明了出处，除此以外和主对话的一样。
pub(crate) fn main_rollouts(paths: &[PathBuf]) -> Vec<PathBuf> {
    let is_main = |path: &&PathBuf| {
        let mut meta = String::new();
        let read = File::open(path).and_then(|file| BufReader::new(file).read_line(&mut meta));
        read.is_ok()
            && serde_json::from_str::<Value>(&meta)
                .is_ok_and(|meta| meta["payload"]["source"]["subagent"].is_null())
    };
    let mut mains: Vec<PathBuf> = paths.iter().filter(is_main).cloned().collect();
    let written = |path: &PathBuf| path.metadata().and_then(|file| file.modified()).ok();
    mains.sort_by_cached_key(|path| std::cmp::Reverse(written(path)));
    mains
}

/// 一段对话最近说过的话，用来和终端画面比。
#[derive(Debug)]
pub(crate) struct Said {
    path: PathBuf,
    /// 每一条只留文字，去掉标点和空白。
    texts: Vec<String>,
}

/// 只留文字：画面上有折行、标记和边框，记录里有 Markdown 的符号。
fn plain(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).collect()
}

/// 读出几份 Codex 记录里最近说过的话。读不了的当作什么也没说。
pub(crate) fn said_in(rollouts: Vec<PathBuf>) -> Vec<Said> {
    let read = |path: PathBuf| {
        let transcript = Transcript {
            path,
            format: TranscriptFormat::Codex,
        };
        let page = read_page(&transcript, None).unwrap_or_default();
        let texts = page
            .items
            .iter()
            .filter(|item| item.speaker != Speaker::Tool)
            .map(|item| plain(&item.text))
            .collect();
        Said {
            path: transcript.path,
            texts,
        }
    };
    rollouts.into_iter().map(read).collect()
}

/// 几段对话里，终端画面上正显示着的是哪一段。看不出来时为空。
///
/// 共用后台时，Codex 不说哪个终端在谈哪一段，只能拿画面和记录比：两边都只留文字，
/// 画面上的一行出现在某一条里就算对上。只看仅有一段里才有的行，这样的字最多的那段就是；
/// 几段里都有的分不出是哪一段，太短的可能是命令的输出，都不作数。
/// 最后一个 `›`(推理强度选到 Ultra 时是 `»`)是输入区或菜单，从那里往下不是说过的话，也不看。
pub(crate) fn shown_on_screen(screen: &str, conversations: &[Said]) -> Option<PathBuf> {
    /// 一行至少这么长，才能凭它是某一条里的一段来认；再短的要和整条一样。合计也要有这么多字才算数。
    const TELLING: usize = 8;
    let screen: Vec<&str> = screen.lines().collect();
    let input = screen.iter().rposition(|line| line.starts_with(['›', '»']));
    let lines: HashSet<String> = screen[..input.unwrap_or(screen.len())]
        .iter()
        // 单独一行的目录在欢迎画面上也有，很多对话里都会提到。
        .filter(|line| !line.trim_start().starts_with(['/', '~']))
        .map(|line| plain(line))
        .filter(|line| !line.is_empty())
        .collect();
    let mut matched = vec![0; conversations.len()];
    for line in &lines {
        let length = line.chars().count();
        let mut owners = (0..conversations.len()).filter(|index| {
            conversations[*index]
                .texts
                .iter()
                .any(|text| text == line || length >= TELLING && text.contains(line.as_str()))
        });
        if let (Some(only), None) = (owners.next(), owners.next()) {
            matched[only] += length;
        }
    }
    let most = matched.iter().copied().max()?;
    let mut leading = (0..conversations.len()).filter(|index| matched[*index] == most);
    match (leading.next(), leading.next()) {
        (Some(only), None) if most >= TELLING => Some(conversations[only].path.clone()),
        _ => None,
    }
}

/// 一个 Claude Code 进程正在谈的是哪一段对话，读它自己在 `claude`(即 `~/.claude`)下按进程号写的文件。
///
/// 这个文件没有公开说明。读不到，或格式变了时为空，调用方改用 cmux 的登记
/// (见 [`active_claude_transcript`])。
pub(crate) fn claude_session(claude: &Path, pid: u32) -> Option<String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Process {
        session_id: String,
    }
    let file = File::open(claude.join(format!("sessions/{pid}.json"))).ok()?;
    let process: Process = serde_json::from_reader(BufReader::new(file)).ok()?;
    Some(process.session_id)
}

/// 一段 Claude Code 对话的记录文件，还没有发过话时没有。
///
/// 记录按开始对话时所在的目录分开放，在别的目录下恢复时也不挪，所以各个目录都要找。
pub(crate) fn claude_transcript(claude: &Path, session_id: &str) -> Option<PathBuf> {
    let name = format!("{session_id}.jsonl");
    let projects = claude.join("projects").read_dir().ok()?;
    projects
        .flatten()
        .map(|project| project.path().join(&name))
        .find(|path| path.is_file())
}

/// 从 `cmux sessions list --json` 的输出里找出一个会话当前的 Claude Code 对话记录。
///
/// 在 Claude Code 里换到另一段对话以后，cmux 的登记可能还停在原来那段，所以只在看不到进程，
/// 或读不到它的会话(见 [`claude_session`])时用。
pub(crate) fn active_claude_transcript(list: &Value, surface_id: &str) -> Option<PathBuf> {
    list["sessions"]
        .as_array()?
        .iter()
        .find(|session| {
            on_surface(session, surface_id)
                && session["agent"] == "claude"
                && session["active_for_surface"] == true
                // 退出以后仍标为当前。没有登记进程的看不出退没退出，当作还在。
                && session["stored_pid_exists"] != false
                && session["transcript_backed"] == true
        })
        .and_then(|session| session["transcript_path"].as_str())
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use serde_json::json;

    use super::*;

    fn line(value: serde_json::Value) -> String {
        format!("{value}\n")
    }

    fn user(text: &str) -> String {
        line(
            json!({"type": "user", "isSidechain": false, "message": {"role": "user", "content": text}}),
        )
    }

    fn assistant(blocks: serde_json::Value) -> String {
        line(
            json!({"type": "assistant", "isSidechain": false, "message": {"role": "assistant", "content": blocks}}),
        )
    }

    fn claude(path: &Path) -> Transcript {
        Transcript {
            path: path.to_owned(),
            format: TranscriptFormat::ClaudeCode,
        }
    }

    /// Codex 记录里界面事件的一行：一轮对话中完成的一项。
    fn codex_item(item: serde_json::Value) -> String {
        line(json!({
            "timestamp": "2026-12-28T01:00:00.000Z",
            "ordinal": 7,
            "type": "event_msg",
            "payload": {"type": "item_completed", "thread_id": "t1", "turn_id": "u1", "item": item},
        }))
    }

    fn read_codex(content: &str) -> TranscriptPage {
        let file = file_with(content);
        let transcript = Transcript {
            path: file.path().to_owned(),
            format: TranscriptFormat::Codex,
        };
        read_page(&transcript, None).unwrap()
    }

    fn file_with(content: &str) -> tempfile::NamedTempFile {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(content.as_bytes()).unwrap();
        file
    }

    fn texts(page: &TranscriptPage) -> Vec<(Speaker, &str)> {
        page.items
            .iter()
            .map(|item| (item.speaker, item.text.as_str()))
            .collect()
    }

    #[test]
    fn user_assistant_and_tool_calls_become_items() {
        let content = [
            user("把限流阈值改成按账号配置"),
            assistant(json!([
                {"type": "thinking", "thinking": "先看现有实现"},
                {"type": "text", "text": "先看一下现有实现。"},
                {"type": "tool_use", "id": "t1", "name": "Read", "input": {"file_path": "/src/app/rate_limit.php"}},
            ])),
            line(json!({"type": "user", "message": {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "t1", "content": "<?php // 很长的文件内容"}
            ]}})),
            assistant(json!([
                {"type": "tool_use", "id": "t2", "name": "Bash", "input": {"command": "php vendor/bin/phpunit\necho done", "description": "运行单元测试"}},
            ])),
        ]
        .concat();
        let file = file_with(&content);

        let page = read_page(&claude(file.path()), None).unwrap();

        assert_eq!(
            texts(&page),
            vec![
                (Speaker::User, "把限流阈值改成按账号配置"),
                (Speaker::Assistant, "先看一下现有实现。"),
                (Speaker::Tool, "读取 rate_limit.php"),
                (Speaker::Tool, "运行 php vendor/bin/phpunit"),
            ]
        );
        assert_eq!(page.next_before, None);
    }

    #[test]
    fn other_records_sidechains_and_injected_text_are_skipped() {
        let content = [
            line(json!({"type": "attachment", "attachment": {"type": "file"}})),
            line(json!({"type": "user", "isMeta": true, "message": {"role": "user", "content": "内部说明"}})),
            line(json!({"type": "assistant", "isSidechain": true, "message": {"role": "assistant", "content": [{"type": "text", "text": "子代理的话"}]}})),
            line(json!({"type": "user", "isCompactSummary": true, "message": {"role": "user", "content": "This session is being continued…"}})),
            user("<system-reminder>提醒</system-reminder>"),
            user("<command-name>/clear</command-name>"),
            user("   "),
            "不是 JSON 的一行\n".to_owned(),
            user("真正的问题"),
        ]
        .concat();
        let file = file_with(&content);

        let page = read_page(&claude(file.path()), None).unwrap();

        assert_eq!(texts(&page), vec![(Speaker::User, "真正的问题")]);
    }

    #[test]
    fn the_tags_around_pasted_text_are_not_shown() {
        let content = [
            user("\n\n<pasted_content id=\"c1fc\">\n第一行\n第二行\n</pasted_content id=\"c1fc\">\n"),
            user("先看这段：\n<pasted_content id=\"07ab\">\n日志\n</pasted_content id=\"07ab\">\n是什么原因"),
            user("标签 <pasted_content id=\"07ab\"> 是什么意思"),
        ]
        .concat();
        let file = file_with(&content);

        let page = read_page(&claude(file.path()), None).unwrap();

        assert_eq!(
            texts(&page),
            vec![
                (Speaker::User, "第一行\n第二行"),
                (Speaker::User, "先看这段：\n日志\n是什么原因"),
                (
                    Speaker::User,
                    "标签 <pasted_content id=\"07ab\"> 是什么意思"
                ),
            ]
        );
    }

    #[test]
    fn what_the_user_sends_while_the_agent_is_working_becomes_an_item() {
        let queued = |mode: &str, origin: &str, prompt: serde_json::Value| {
            line(
                json!({"type": "attachment", "isSidechain": false, "attachment": {
                    "type": "queued_command", "commandMode": mode, "origin": {"kind": origin}, "prompt": prompt,
                }}),
            )
        };
        let content = [
            user("先跑一遍测试"),
            assistant(json!([{"type": "text", "text": "正在跑。"}])),
            queued("prompt", "human", json!("顺便看一下日志")),
            queued(
                "prompt",
                "human",
                json!([
                    {"type": "text", "text": "是这张图里的问题"},
                    {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AAAA"}},
                ]),
            ),
            // 程序和别的 agent 排进来的不是用户说的。
            queued("task-notification", "human", json!("后台任务结束")),
            queued("prompt", "auto-continuation", json!("继续")),
            queued("prompt", "peer", json!("另一个 agent 的话")),
        ]
        .concat();
        let file = file_with(&content);

        let page = read_page(&claude(file.path()), None).unwrap();

        assert_eq!(
            texts(&page),
            vec![
                (Speaker::User, "先跑一遍测试"),
                (Speaker::Assistant, "正在跑。"),
                (Speaker::User, "顺便看一下日志"),
                (Speaker::User, "是这张图里的问题"),
            ]
        );
    }

    /// 排队记录里的一步操作。
    fn queue(operation: &str, content: Option<&str>) -> String {
        let mut record = json!({"type": "queue-operation", "operation": operation});
        if let Some(content) = content {
            record["content"] = json!(content);
        }
        line(record)
    }

    #[test]
    fn what_the_user_sent_is_shown_while_it_still_waits_for_the_agent() {
        let running = user("先跑一遍测试");
        let waiting = [
            running.clone(),
            queue("enqueue", Some("<task-notification>后台任务结束")),
            queue("enqueue", Some("顺便看一下日志")),
            queue("enqueue", Some("还有配置")),
        ]
        .concat();
        let shown = |content: &str| {
            let file = file_with(content);
            let page = read_page(&claude(file.path()), None).unwrap();
            page.items
                .into_iter()
                .map(|item| (item.speaker, item.text))
                .collect::<Vec<_>>()
        };
        let said = |texts: &[&str]| {
            texts
                .iter()
                .map(|text| (Speaker::User, (*text).to_owned()))
                .collect::<Vec<_>>()
        };

        assert_eq!(
            shown(&waiting),
            said(&["先跑一遍测试", "顺便看一下日志", "还有配置"])
        );
        // agent 取走了一条：它从此有自己的记录，不能显示两遍。
        let taken = [
            waiting.clone(),
            queue("remove", Some("顺便看一下日志")),
            line(json!({"type": "attachment", "attachment": {
                "type": "queued_command", "commandMode": "prompt", "origin": {"kind": "human"},
                "prompt": "顺便看一下日志",
            }})),
        ]
        .concat();
        assert_eq!(
            shown(&taken),
            said(&["先跑一遍测试", "顺便看一下日志", "还有配置"])
        );
        // 用户收回去改了，或者 agent 停下来开始处理排队的内容。
        for operation in ["popAll", "dequeue"] {
            let content = [waiting.clone(), queue(operation, None)].concat();
            assert_eq!(shown(&content), said(&["先跑一遍测试"]), "{operation}");
        }
    }

    #[test]
    fn images_are_listed_with_their_item_and_read_on_demand() {
        let picture = |data: &str| json!({"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": data}});
        let content = [
            line(
                json!({"type": "user", "message": {"role": "user", "content": [
                    {"type": "text", "text": "比较这两张"}, picture("AAAA"), picture("BBBB"),
                ]}}),
            ),
            line(
                json!({"type": "user", "message": {"role": "user", "content": [picture("CCCC")]}}),
            ),
            line(
                json!({"type": "user", "message": {"role": "user", "content": [
                    {"type": "tool_result", "tool_use_id": "t1", "content": [picture("DDDD")]},
                ]}}),
            ),
        ]
        .concat();
        let file = file_with(&content);
        let transcript = claude(file.path());

        let page = read_page(&transcript, None).unwrap();

        assert_eq!(
            texts(&page),
            vec![
                (Speaker::User, "比较这两张"),
                (Speaker::User, "图片"),
                (Speaker::Tool, "图片"),
            ]
        );
        let read = |id: &str| read_image(&transcript, id).unwrap().map(|image| image.data);
        let data: Vec<Vec<_>> = page
            .items
            .iter()
            .map(|item| item.images.iter().filter_map(|id| read(id)).collect())
            .collect();
        assert_eq!(data, vec![vec!["AAAA", "BBBB"], vec!["CCCC"], vec!["DDDD"]]);
        // 不存在的位置、第几张和不合格式的标识都读不到，也不出错。
        for id in ["0:2", "3:0", "99999:0", "x"] {
            assert_eq!(read(id), None, "{id}");
        }
    }

    #[test]
    fn a_line_made_long_by_an_image_is_still_shown() {
        let picture = "A".repeat(3000);
        let content = [
            user("更早的话"),
            line(json!({"type": "user", "message": {"role": "user", "content": [
                {"type": "text", "text": "看这张图"},
                {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": picture}},
            ]}})),
            user("后面的话"),
        ]
        .concat();
        let file = file_with(&content);

        let page = read_page_with(&claude(file.path()), None, 512, 100).unwrap();

        assert_eq!(
            texts(&page),
            vec![
                (Speaker::User, "更早的话"),
                (Speaker::User, "看这张图"),
                (Speaker::User, "后面的话"),
            ]
        );
    }

    #[test]
    fn tool_summaries_name_the_target() {
        let summary = |name: &str, input: serde_json::Value| tool_summary(name, &input);

        assert_eq!(
            summary("Write", json!({"file_path": "/a/b/新文件.md"})),
            "写入 新文件.md"
        );
        assert_eq!(
            summary("Edit", json!({"file_path": "/a/lib.rs"})),
            "编辑 lib.rs"
        );
        assert_eq!(
            summary("Grep", json!({"pattern": "fn main"})),
            "搜索 fn main"
        );
        assert_eq!(
            summary(
                "Agent",
                json!({"description": "调查构建失败", "prompt": "…"})
            ),
            "Agent：调查构建失败"
        );
        assert_eq!(summary("TaskList", json!({})), "TaskList");
        let long = summary("Bash", json!({"command": "x".repeat(500)}));
        assert_eq!(long.chars().count(), 121);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn pages_go_backwards_from_the_end_on_line_boundaries() {
        let lines: Vec<String> = (1..=6).map(|n| user(&format!("第 {n} 条"))).collect();
        let file = file_with(&lines.concat());
        // 每段只够放下两行多一点。
        let chunk = (lines[0].len() * 2 + 10) as u64;

        let latest = read_page_with(&claude(file.path()), None, chunk, 1).unwrap();
        let older = read_page_with(&claude(file.path()), latest.next_before, chunk, 1).unwrap();
        let oldest = read_page_with(&claude(file.path()), older.next_before, chunk, 1).unwrap();

        assert_eq!(
            texts(&latest),
            vec![(Speaker::User, "第 5 条"), (Speaker::User, "第 6 条")]
        );
        assert_eq!(
            texts(&older),
            vec![(Speaker::User, "第 3 条"), (Speaker::User, "第 4 条")]
        );
        assert_eq!(
            texts(&oldest),
            vec![(Speaker::User, "第 1 条"), (Speaker::User, "第 2 条")]
        );
        assert_eq!(oldest.next_before, None);
        // 同一条内容在不同次读取里标识不变，界面靠它避免重复。
        let again = read_page_with(&claude(file.path()), None, chunk, 1).unwrap();
        assert_eq!(again.items[0].id, latest.items[0].id);
    }

    #[test]
    fn a_page_keeps_reading_earlier_chunks_until_it_has_enough_items() {
        let lines: Vec<String> = (1..=10).map(|n| user(&format!("第 {n:02} 条"))).collect();
        let file = file_with(&lines.concat());
        // 每段只够放下两行多一点，要读三段才凑够 5 条。
        let chunk = (lines[0].len() * 2 + 10) as u64;

        let latest = read_page_with(&claude(file.path()), None, chunk, 5).unwrap();
        let older = read_page_with(&claude(file.path()), latest.next_before, chunk, 5).unwrap();

        let numbers = |page: &TranscriptPage| -> Vec<String> {
            page.items.iter().map(|item| item.text.clone()).collect()
        };
        assert_eq!(
            numbers(&latest),
            [
                "第 05 条",
                "第 06 条",
                "第 07 条",
                "第 08 条",
                "第 09 条",
                "第 10 条"
            ]
        );
        assert_eq!(
            numbers(&older),
            ["第 01 条", "第 02 条", "第 03 条", "第 04 条"]
        );
        assert_eq!(older.next_before, None);
    }

    #[test]
    fn a_line_longer_than_a_chunk_is_skipped_without_getting_stuck() {
        let huge = line(
            json!({"type": "user", "message": {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "t1", "content": "数".repeat(4000)}
            ]}}),
        );
        let content = [user("之前的话"), huge, user("之后的话")].concat();
        let file = file_with(&content);

        let latest = read_page_with(&claude(file.path()), None, 600, 1).unwrap();
        let older = read_page_with(&claude(file.path()), latest.next_before, 600, 1).unwrap();

        assert_eq!(texts(&latest), vec![(Speaker::User, "之后的话")]);
        assert_eq!(texts(&older), vec![(Speaker::User, "之前的话")]);
        assert_eq!(older.next_before, None);
    }

    #[test]
    fn a_line_still_being_written_is_left_for_the_next_read() {
        let mut content = user("写完的一行");
        content.push_str(r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"还没写"#);
        let file = file_with(&content);

        let page = read_page(&claude(file.path()), None).unwrap();

        assert_eq!(texts(&page), vec![(Speaker::User, "写完的一行")]);
    }

    #[test]
    fn long_text_is_cut_and_a_page_keeps_only_the_latest_items() {
        let mut content = user(&"长".repeat(MAX_ITEM_CHARS + 50));
        for n in 0..MAX_ITEMS + 5 {
            content.push_str(&user(&format!("第 {n} 条")));
        }
        let file = file_with(&content);

        let page = read_page(&claude(file.path()), None).unwrap();

        assert_eq!(page.items.len(), MAX_ITEMS);
        assert_eq!(
            page.items.last().unwrap().text,
            format!("第 {} 条", MAX_ITEMS + 4)
        );
        let older = read_page(&claude(file.path()), page.next_before).unwrap();
        assert_eq!(older.items.len(), 6);
        assert_eq!(older.items[0].text.chars().count(), MAX_ITEM_CHARS + 1);
        assert!(older.items[0].text.ends_with('…'));
    }

    #[test]
    fn a_page_stays_within_the_byte_budget_and_nothing_is_lost_across_pages() {
        let mut content = String::new();
        for n in 0..60 {
            content.push_str(&user(&format!("{n:02}{}", "长".repeat(MAX_ITEM_CHARS - 2))));
        }
        let file = file_with(&content);

        let mut seen = Vec::new();
        let mut before = None;
        loop {
            let page =
                read_page_with(&claude(file.path()), before, 4 * 1024 * 1024, usize::MAX).unwrap();
            let bytes: usize = page.items.iter().map(|item| item.text.len()).sum();
            assert!(bytes <= MAX_PAGE_BYTES, "一页有 {bytes} 字节");
            let mut numbers: Vec<String> = page
                .items
                .iter()
                .map(|item| item.text[..2].to_owned())
                .collect();
            numbers.extend(seen);
            seen = numbers;
            before = page.next_before;
            if before.is_none() {
                break;
            }
        }

        let expected: Vec<String> = (0..60).map(|n| format!("{n:02}")).collect();
        assert_eq!(seen, expected);
    }

    #[test]
    fn missing_file_is_an_error() {
        assert!(read_page(&claude(Path::new("/不存在/的/文件.jsonl")), None).is_err());
    }

    #[test]
    fn sessions_list_picks_the_active_claude_transcript_of_the_surface() {
        let list = json!({"sessions": [
            {"surface_id": "AAAA", "agent": "claude", "active_for_surface": false, "transcript_backed": true, "transcript_path": "/t/old.jsonl"},
            {"surface_id": "AAAA", "agent": "claude", "active_for_surface": true, "transcript_backed": true, "transcript_path": "/t/now.jsonl"},
            {"surface_id": "BBBB", "agent": "codex", "active_for_surface": true, "transcript_backed": true, "transcript_path": "/t/codex.jsonl"},
            {"surface_id": "CCCC", "agent": "claude", "active_for_surface": true, "transcript_backed": false, "transcript_path": ""},
        ]});

        assert_eq!(
            active_claude_transcript(&list, "aaaa"),
            Some("/t/now.jsonl".into())
        );
        assert_eq!(active_claude_transcript(&list, "BBBB"), None);
        assert_eq!(active_claude_transcript(&list, "CCCC"), None);
        assert_eq!(active_claude_transcript(&list, "DDDD"), None);
    }

    #[test]
    fn a_claude_process_without_a_readable_session_file_is_unknown() {
        let claude = tempfile::tempdir().unwrap();
        std::fs::create_dir(claude.path().join("sessions")).unwrap();
        std::fs::write(claude.path().join("sessions/21.json"), r#"{"pid": 21}"#).unwrap();

        assert_eq!(claude_session(claude.path(), 21), None);
        assert_eq!(claude_session(claude.path(), 22), None);
    }

    #[test]
    fn codex_messages_commands_and_file_changes_become_items() {
        let content = [
            line(json!({"type": "session_meta", "payload": {"id": "s1", "cwd": "/w"}})),
            codex_item(json!({"type": "UserMessage", "id": "1", "content": [
                {"type": "text", "text": "把导出改成分页", "text_elements": []}
            ]})),
            codex_item(json!({"type": "Reasoning", "id": "2", "summary_text": [], "raw_content": []})),
            codex_item(json!({"type": "AgentMessage", "id": "3", "phase": "commentary", "content": [
                {"type": "text", "text": "先看导出接口现在怎么取数。"}
            ]})),
            codex_item(json!({
                "type": "CommandExecution", "id": "4",
                "command": ["/bin/zsh", "-lc", "rg -n export src\necho done"],
                "cwd": "/w", "status": "completed", "aggregated_output": "很长的输出", "exit_code": 0,
            })),
            codex_item(json!({"type": "FileChange", "id": "5", "changes": {
                "/w/src/page.rs": {"type": "add", "content": "整个文件的内容"},
                "/w/src/export.rs": {"type": "update", "unified_diff": "@@ -1 +1 @@", "move_path": null},
            }})),
            codex_item(json!({"type": "FileChange", "id": "6", "changes": {
                "/w/docs/导出.md": {"type": "update", "unified_diff": "@@"},
            }})),
            codex_item(json!({"type": "ContextCompaction", "id": "7"})),
            line(json!({"type": "event_msg", "payload": {"type": "token_count", "info": {}}})),
            "不是 JSON 的一行\n".to_owned(),
            codex_item(json!({"type": "AgentMessage", "id": "8", "phase": "final_answer", "content": [
                {"type": "text", "text": "**改好了**，每页 200 条。"}
            ]})),
        ]
        .concat();

        let page = read_codex(&content);

        assert_eq!(
            texts(&page),
            vec![
                (Speaker::User, "把导出改成分页"),
                (Speaker::Assistant, "先看导出接口现在怎么取数。"),
                (Speaker::Tool, "运行 rg -n export src"),
                (Speaker::Tool, "编辑 export.rs 等 2 个文件"),
                (Speaker::Tool, "编辑 导出.md"),
                (Speaker::Assistant, "**改好了**，每页 200 条。"),
            ]
        );
        assert_eq!(page.next_before, None);
    }

    #[test]
    fn a_picture_codex_made_is_listed_and_read_on_demand() {
        // 实测一张图连同其他字段有 5 MB，也要读得到。
        let picture = "A".repeat(5_200_000);
        let made = |result: serde_json::Value| {
            codex_item(json!({
                "type": "Extension", "kind": "image_gen.generation", "id": "i1",
                "status": "completed", "result": result, "savedPath": "/tmp/a.png",
            }))
        };
        let file = tempfile::NamedTempFile::new().unwrap();
        let content = [
            made(json!(picture)),
            made(json!(null)),
            codex_item(
                json!({"type": "Extension", "kind": "web.search", "id": "w1", "results": []}),
            ),
        ];
        std::fs::write(file.path(), content.join("\n") + "\n").unwrap();
        let transcript = Transcript {
            path: file.path().to_owned(),
            format: TranscriptFormat::Codex,
        };

        let items = read_page(&transcript, None).unwrap().items;

        let listed: Vec<_> = items
            .iter()
            .map(|item| (item.speaker, item.text.as_str(), item.images.len()))
            .collect();
        assert_eq!(
            listed,
            [
                (Speaker::Tool, "生成图片", 1),
                (Speaker::Tool, "生成图片", 0)
            ]
        );
        let image = read_image(&transcript, &items[0].images[0]).unwrap();
        assert_eq!(
            image,
            Some(TranscriptImage {
                mime: "image/png".to_owned(),
                data: picture,
            })
        );
    }

    #[test]
    fn an_answer_to_a_codex_question_reads_as_what_the_user_chose() {
        let reply = r#"<send_user_message_question_reply>
[{"answer":"先改接口","question":"先改哪一边？","questionItemId":"[\"request_user_input_async\",\"call_1\",0]"}]
</send_user_message_question_reply>"#;
        let content = [
            codex_item(json!({"type": "AgentMessage", "id": "call_1", "phase": "final_answer", "delivery": "async",
                "content": [{"type": "text", "text": "先改哪一边？\n\n- 先改接口\n- 先改页面"}],
                "questions": [{"title": "先改哪一边？", "options": ["先改接口", "先改页面"]}],
            })),
            codex_item(json!({"type": "UserMessage", "id": "2", "content": [{"type": "text", "text": reply}]})),
        ]
        .concat();

        assert_eq!(
            texts(&read_codex(&content)),
            vec![
                (Speaker::Assistant, "先改哪一边？\n\n- 先改接口\n- 先改页面"),
                (Speaker::User, "先改接口"),
            ]
        );
    }

    #[test]
    fn the_copy_of_a_codex_conversation_kept_for_the_model_is_not_shown_again() {
        let model_copy = |role: &str, kind: &str, text: &str| {
            line(json!({"type": "response_item", "payload": {
                "type": "message", "role": role, "content": [{"type": kind, "text": text}]
            }}))
        };
        let content = [
            model_copy("developer", "input_text", "内部指令"),
            model_copy("user", "input_text", "<environment_context>\n  <cwd>/w</cwd>\n</environment_context>"),
            model_copy("user", "input_text", "把导出改成分页"),
            codex_item(json!({"type": "UserMessage", "id": "1", "content": [{"type": "text", "text": "把导出改成分页"}]})),
            line(json!({"type": "response_item", "payload": {
                "type": "custom_tool_call", "name": "exec", "input": "text(await tools.exec_command({cmd: `ls`}))"
            }})),
            model_copy("assistant", "output_text", "改好了。"),
            codex_item(json!({"type": "AgentMessage", "id": "2", "phase": "final_answer", "content": [{"type": "text", "text": "改好了。"}]})),
        ]
        .concat();

        let page = read_codex(&content);

        assert_eq!(
            texts(&page),
            vec![
                (Speaker::User, "把导出改成分页"),
                (Speaker::Assistant, "改好了。"),
            ]
        );
    }

    #[test]
    fn sessions_list_gives_the_running_codex_process_of_the_surface() {
        // cmux 不把 Codex 的记录标成当前，只能看登记的进程还在不在。
        let list = json!({"sessions": [
            {"surface_id": "AAAA", "agent": "codex", "active_for_surface": false, "pid": 100, "stored_pid_exists": false, "updated_at_unix": 30.0},
            {"surface_id": "AAAA", "agent": "codex", "active_for_surface": false, "pid": 200, "stored_pid_exists": true, "updated_at_unix": 10.0},
            {"surface_id": "AAAA", "agent": "codex", "active_for_surface": false, "pid": 300, "stored_pid_exists": true, "updated_at_unix": 20.0},
            {"surface_id": "BBBB", "agent": "claude", "active_for_surface": true, "pid": null, "stored_pid_exists": null},
            {"surface_id": "CCCC", "agent": "grok", "active_for_surface": false, "pid": 400, "stored_pid_exists": true},
        ]});

        assert_eq!(live_codex_pid(&list, "aaaa"), Some(300));
        assert_eq!(live_codex_pid(&list, "BBBB"), None);
        assert_eq!(live_codex_pid(&list, "CCCC"), None);
        assert_eq!(live_codex_pid(&list, "DDDD"), None);
    }

    #[test]
    fn the_rollouts_each_codex_process_holds_open_are_found_in_lsof_output() {
        let output = "p4242\nf0\ntCHR\nn/dev/ttys010\nf12\ntREG\nn/Users/me/.codex/logs_2.sqlite\nf27\ntREG\nn/s/rollout-2026-12-26T09-51-14-0199aaaa.jsonl\nf30\ntREG\nn/Users/me/notes/rollout-plan.md\nf31\ntREG\nn/s/rollout-2026-12-26T10-02-40-0199cccc.jsonl\np4243\nf0\ntCHR\nn/dev/ttys011\np4244\nf27\ntREG\nn/s/rollout-2026-12-28T11-42-28-0199bbbb.jsonl\n";

        let files = open_files(output);

        assert_eq!(files.len(), 2);
        assert_eq!(
            files[&4242].rollouts,
            [
                PathBuf::from("/s/rollout-2026-12-26T09-51-14-0199aaaa.jsonl"),
                PathBuf::from("/s/rollout-2026-12-26T10-02-40-0199cccc.jsonl"),
            ]
        );
        assert_eq!(
            files[&4244].rollouts,
            [PathBuf::from(
                "/s/rollout-2026-12-28T11-42-28-0199bbbb.jsonl"
            )]
        );
        assert!(!files[&4242].is_shared());
        assert_eq!(open_files(""), HashMap::new());
    }

    /// 真实的 Codex 0.180.0：两个终端共用一个后台，记录都在后台名下。编号换成了编造的。
    #[test]
    fn a_terminal_is_traced_to_the_background_process_holding_its_rollouts() {
        let terminal = "p10\nf7\ntunix\nd0xa1\nn->0xa2\nf11\ntunix\nd0xb1\nn->0xc1\n";
        let server = "p20\nf7\ntunix\nd0xd1\nn->0xd2\nf11\ntunix\nd0xc0\nn/tmp/codex-daemon-501/ab\nf33\ntREG\nn/s/rollout-a.jsonl\nf43\ntunix\nd0xc1\nn/tmp/codex-daemon-501/ab\nf55\ntREG\nn/s/rollout-b.jsonl\n";
        let other = "p30\nf11\ntunix\nd0xe1\nn->0xe2\n";

        let files = open_files(&format!("{terminal}{server}{other}"));

        assert!(files[&20].is_shared());
        assert!(!files[&10].is_shared());
        assert!(files[&10].is_attached_to(&files[&20]));
        assert!(!files[&30].is_attached_to(&files[&20]));
        assert_eq!(files[&20].rollouts.len(), 2);
    }

    #[test]
    fn the_conversation_on_the_screen_is_found_among_those_of_a_shared_process() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, said: &[(&str, &str)]| {
            let path = dir.path().join(name);
            let lines = said.iter().map(|(kind, text)| {
                let content = json!([{"type": "text", "text": text}]);
                codex_item(json!({"type": kind, "content": content}))
            });
            std::fs::write(&path, lines.collect::<String>()).unwrap();
            path
        };
        let export = write(
            "export",
            &[
                ("UserMessage", "修复导出接口的超时问题"),
                (
                    "AgentMessage",
                    "已经改成**分批读取**，每页 `200` 条，超时的那一页会自动重试。",
                ),
                ("UserMessage", "可以"),
                ("AgentMessage", "推送好了。"),
                ("AgentMessage", "测试都通过了，没有改动其他文件。"),
            ],
        );
        let notes = write(
            "notes",
            &[
                ("UserMessage", "整理本周的发布说明"),
                ("AgentMessage", "目录在 ~/dev/export-service，一共 6 条。"),
                ("AgentMessage", "测试都通过了，没有改动其他文件。"),
                ("UserMessage", "可以"),
            ],
        );
        let find = |spoken: &str| {
            // 输入区一直在画面下面，正在处理时也在。
            let screen = &format!("{spoken}────\n› Ask Codex to do anything\n────\n  mock\n");
            let found = shown_on_screen(screen, &said_in(vec![notes.clone(), export.clone()]));
            // 结果不能取决于哪一份最近写过。
            let reversed = said_in(vec![export.clone(), notes.clone()]);
            assert_eq!(found, shown_on_screen(screen, &reversed), "{screen}");
            found
        };

        // 画面按列数折行，还有标记、边框和状态行。
        let screen = "› 修复导出接口的超时问题\n\n• 已经改成分批读取，每页 200 条，超时\n  的那一页会自动重试。\n\n› 可以\n\n• 推送好了。\n";
        assert_eq!(find(screen), Some(export.clone()));
        let screen = "› 整理本周的发布说明\n\n• Working (3s • esc to interrupt)\n";
        assert_eq!(find(screen), Some(notes.clone()));
        // 刚打开、还没发过话的，不能拿别人的来充数。
        let welcome = "  ~/dev/export-service\n";
        assert_eq!(find(welcome), None);
        // 两段里都说过的，长短都分不出是哪一段。
        assert_eq!(find("› 可以\n\n• Working (3s)\n"), None);
        assert_eq!(find("• 测试都通过了，没有改动其他文件。\n"), None);
        // 只有一段里有，但只是一个短词：可能是命令的输出，也可能是另一段更早说过的。
        assert_eq!(find("  推送好了\n"), None);
        // 粘贴到输入区、还没发出去的，不是这个终端里说过的话。
        let draft = "› 整理本周的发布说明\n  目录在 ~/dev/export-service，一共 6 条。\n";
        let all = said_in(vec![notes.clone(), export.clone()]);
        for draft in [draft.to_owned(), draft.replace('›', "»")] {
            assert_eq!(shown_on_screen(&draft, &all), None, "{draft}");
            let screen = format!("› 修复导出接口的超时问题\n\n• Working (3s)\n────\n{draft}");
            assert_eq!(shown_on_screen(&screen, &all), Some(export.clone()));
        }
        // 有一句能分清的就够了，两段都有的不影响。
        let screen = "• 测试都通过了，没有改动其他文件。\n\n› 整理本周的发布说明\n";
        assert_eq!(find(screen), Some(notes.clone()));
    }

    /// 派出子代理后，它们的记录和主对话的同时开着，先列出来的不一定是主对话。
    #[test]
    fn the_main_conversation_is_told_apart_from_its_subagents() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, source: Value| {
            let path = dir.path().join(name);
            let meta = json!({"type": "session_meta", "payload": {"id": name, "source": source}});
            std::fs::write(&path, format!("{meta}\n{{\"type\": \"event_msg\"}}\n")).unwrap();
            path
        };
        let main = write("main", json!("cli"));
        let subagent = write(
            "sub",
            json!({"subagent": {"thread_spawn": {"parent_thread_id": "main", "depth": 1}}}),
        );

        let both = [subagent.clone(), main.clone()];
        assert_eq!(main_rollouts(&both), [main]);
        assert!(main_rollouts(&[subagent]).is_empty());
        let review = write("review", json!({"subagent": "review"}));
        assert!(main_rollouts(&[review]).is_empty());
        // 刚建好、第一行还没写出来的，看不出是不是子代理，先不用。
        let unwritten = dir.path().join("unwritten");
        std::fs::write(&unwritten, "").unwrap();
        assert!(main_rollouts(&[unwritten]).is_empty());
        assert!(main_rollouts(&[]).is_empty());
    }
}
