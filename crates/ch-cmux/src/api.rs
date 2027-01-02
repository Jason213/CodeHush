use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::error::CmuxError;
use crate::model::{
    AgentKind, Agents, CreatedTerminal, InputState, Lifecycle, PromptState, SurfaceInfo,
    TerminalKey, WorkspaceInfo,
};
use crate::rpc::RpcClient;
use crate::transcript::{
    OpenFiles, Said, Transcript, TranscriptFormat, active_claude_transcript, claude_session,
    claude_transcript, live_codex_pid, main_rollouts, open_files, said_in, shown_on_screen,
};

/// 等 cmux 命令行多久。
const CLI_TIMEOUT: Duration = Duration::from_secs(10);
/// 从画面上认出来的对话隔多久再认一遍：用户可能在同一个终端里换了一段。
const SHOWN_TTL: Duration = Duration::from_secs(5);
/// 认对话时读画面的多少行。
const SCREEN_LINES: u32 = 80;
/// 查过一次全部 agent 后，这段时间内不再重查：结构变化的事件常常一来就是几十条。
/// 比事件之后的那次补读短，补读时才看得到 cmux 刚登记的 agent。
const AGENTS_TTL: Duration = Duration::from_millis(400);

/// 本项目用到的 cmux 能力。真实实现走 Unix socket，测试用内存实现替换。
pub trait CmuxApi: Send + Sync + 'static {
    /// 列出所有窗口里的工作区，按显示顺序。
    fn workspaces(&self) -> impl Future<Output = Result<Vec<WorkspaceInfo>, CmuxError>> + Send;

    /// 声明会话清单可能变了，之后的 [`Self::surfaces`] 不能再用 cmux 缓存的结果。
    fn expire_surfaces(&self);

    /// 列出一个工作区里的全部 surface。结果可能是 cmux 缓存的，见 [`Self::expire_surfaces`]。
    fn surfaces(
        &self,
        workspace_id: &str,
    ) -> impl Future<Output = Result<Vec<SurfaceInfo>, CmuxError>> + Send;

    /// 读取一个终端的输入状态。
    fn input_state(
        &self,
        surface_id: &str,
    ) -> impl Future<Output = Result<InputState, CmuxError>> + Send;

    /// 读取终端最近 `lines` 行的屏幕文字。
    fn read_text(
        &self,
        surface_id: &str,
        lines: u32,
    ) -> impl Future<Output = Result<String, CmuxError>> + Send;

    /// 把文字当成按键逐字送进终端，文字里的换行会变成回车。用户写的内容用 [`Self::paste_text`]。
    ///
    /// 不做“是否打扰”的检查，由调用方决定。
    fn send_text(
        &self,
        surface_id: &str,
        text: &str,
    ) -> impl Future<Output = Result<(), CmuxError>> + Send;

    /// 把一段文字整段送进终端，换行保持原样；`submit` 时再替用户提交。同样不做“是否打扰”的检查。
    ///
    /// 返回提交有没有完成：要求提交而得到 `false`，说明文字已经在输入区里，只差提交。
    fn paste_text(
        &self,
        surface_id: &str,
        text: &str,
        submit: bool,
    ) -> impl Future<Output = Result<bool, CmuxError>> + Send;

    /// 向终端发送一个按键。
    fn send_key(
        &self,
        surface_id: &str,
        key: TerminalKey,
    ) -> impl Future<Output = Result<(), CmuxError>> + Send;

    /// 新建一个工作区，里面带一个终端，不切换焦点。
    ///
    /// `title` 为空时不起名；`initial_input` 是终端打开后替用户输入的文字(回车要自己带)，为空时只开终端。
    fn create_workspace(
        &self,
        directory: &str,
        title: &str,
        initial_input: &str,
    ) -> impl Future<Output = Result<CreatedTerminal, CmuxError>> + Send;

    /// 在已有的工作区里新建一个终端(一个新标签页)，目录沿用工作区的，不切换焦点。
    fn create_terminal(
        &self,
        workspace_id: &str,
        initial_input: &str,
    ) -> impl Future<Output = Result<CreatedTerminal, CmuxError>> + Send;

    /// 关闭一个会话，里面正在运行的程序随之结束。工作区里只有它时，工作区一起关闭。
    fn close_session(
        &self,
        workspace_id: &str,
        surface_id: &str,
    ) -> impl Future<Output = Result<(), CmuxError>> + Send;

    /// 给会话改名；`title` 为空时恢复成 cmux 自动取的标题。
    fn rename_session(
        &self,
        workspace_id: &str,
        surface_id: &str,
        title: &str,
    ) -> impl Future<Output = Result<(), CmuxError>> + Send;

    /// 给工作区改名；`title` 为空时恢复成 cmux 自动取的标题。
    fn rename_workspace(
        &self,
        workspace_id: &str,
        title: &str,
    ) -> impl Future<Output = Result<(), CmuxError>> + Send;

    /// 找到一个会话当前的对话记录。会话里没有 agent、agent 的记录格式不受支持，或还没有记录时为空。
    fn transcript(
        &self,
        surface_id: &str,
    ) -> impl Future<Output = Result<Option<Transcript>, CmuxError>> + Send;

    /// 所有会话里正在运行的 agent：各是哪一种，Codex 各自在写哪个记录文件。
    fn agents(&self) -> impl Future<Output = Result<Agents, CmuxError>> + Send;
}

/// cmux 命令行的位置。应用从访达启动时 PATH 里没有它，所以先看应用包里的固定位置。
fn cli_path() -> &'static str {
    const BUNDLED: &str = "/Applications/cmux.app/Contents/Resources/bin/cmux";
    if Path::new(BUNDLED).exists() {
        BUNDLED
    } else {
        "cmux"
    }
}

/// 通过 cmux 的 Unix socket 实现 [`CmuxApi`]。
pub struct SocketCmux {
    rpc: RpcClient,
    /// cmux 命令行，有的事只能交给它做，见 [`SocketCmux::command`]。
    cli: PathBuf,
    /// Claude Code 存放会话和对话记录的目录。
    claude: PathBuf,
    /// 随会话清单的请求带上的序号，换一个就能绕开 cmux 的缓存。
    listing: AtomicU64,
    /// 几个 Codex 共用后台时，各个终端的画面上认出来的是哪一段对话：Codex 的进程号、认出来的时间和记录文件。
    shown: Mutex<HashMap<String, (u32, Instant, PathBuf)>>,
    /// 最近一次查全部 agent 的时间和结果。
    agents: Mutex<Option<(Instant, Agents)>>,
}

/// 改名时给命令行的参数；名称为空时是恢复自动的标题。
fn renaming(title: &str) -> Vec<&str> {
    if title.is_empty() {
        vec!["--action", "clear-name"]
    } else {
        vec!["--action", "rename", "--title", title]
    }
}

/// 命令行失败时写的是 `Error: 错误代码: 说明`，换成和接口一样的错误。
fn command_failure(said: &str) -> CmuxError {
    let said = said.trim();
    let said = said.strip_prefix("Error: ").unwrap_or(said);
    let (code, message) = said.split_once(": ").unwrap_or(("", said));
    CmuxError::Rpc {
        code: code.to_owned(),
        message: message.to_owned(),
    }
}

/// cmux 登记的 agent 会话，只看一个终端或全部。只有命令行给得出来。
async fn agent_sessions(surface_id: Option<&str>) -> Result<Value, CmuxError> {
    let mut command = tokio::process::Command::new(cli_path());
    command.args(["sessions", "list", "--json"]);
    if let Some(surface_id) = surface_id {
        command.args(["--surface", surface_id]);
    }
    let output = tokio::time::timeout(CLI_TIMEOUT, command.output())
        .await
        .map_err(|_| CmuxError::Timeout)??;
    serde_json::from_slice(&output.stdout).map_err(|error| CmuxError::Protocol(error.to_string()))
}

/// 各个 Codex 进程打开着的记录和套接字，按进程号。`select` 是 `lsof` 选进程的参数。查不出来时为空。
async fn open_files_of(select: [&str; 2]) -> HashMap<u32, OpenFiles> {
    // 只列带编号的文件描述符，不反查主机名和端口名。Codex 开着几十条网络连接，反查一轮实测要两秒多；
    // 不限制编号时 lsof 还要列出映射进来的库。
    let listing = tokio::process::Command::new("/usr/sbin/lsof")
        .args(["-n", "-P", "-a"])
        .args(select)
        .args(["-d", "0-4096", "-Ftdn"])
        .output();
    match tokio::time::timeout(CLI_TIMEOUT, listing).await {
        Ok(Ok(output)) => open_files(&String::from_utf8_lossy(&output.stdout)),
        _ => HashMap::new(),
    }
}

/// 从 `system.top` 的结果里找出各个终端里跑的是哪种 agent、进程号是多少：cmux 认得出哪些进程是 agent，也给出每个终端里的进程。
///
/// 看进程而不看 agent 向 cmux 的登记：恢复的 Codex 要到下一次发话才登记，Claude Code 退出后登记还在。
/// 一个终端里有几种时按 [`AgentKind`] 的先后取，Claude Code 会启动 Codex 当帮手。
fn agents_in_terminals(top: &Value) -> HashMap<String, (AgentKind, u32)> {
    fn list(value: &Value) -> impl Iterator<Item = &Value> {
        value.as_array().into_iter().flatten()
    }
    let agents: HashMap<u64, AgentKind> = list(&top["coding_agents"])
        .flat_map(|agent| {
            let kind = match agent["id"].as_str() {
                Some("claude") => AgentKind::ClaudeCode,
                Some("codex") => AgentKind::Codex,
                _ => AgentKind::Other,
            };
            list(&agent["resources"]["pids"])
                .filter_map(Value::as_u64)
                .map(move |pid| (pid, kind))
        })
        .collect();
    list(&top["windows"])
        .flat_map(|window| list(&window["workspaces"]))
        .flat_map(|workspace| list(&workspace["panes"]))
        .flat_map(|pane| list(&pane["surfaces"]))
        .filter_map(|surface| {
            let agent = list(&surface["resources"]["pids"])
                .filter_map(|pid| {
                    let pid = pid.as_u64()?;
                    Some((*agents.get(&pid)?, u32::try_from(pid).ok()?))
                })
                .min()?;
            Some((surface["id"].as_str()?.to_owned(), agent))
        })
        .collect()
}

/// 手机上看的对话从哪里读。
#[derive(Debug, PartialEq, Eq)]
enum Conversation {
    /// Claude Code 的记录文件，按 cmux 的登记。
    Claude(PathBuf),
    /// 这个 Codex 进程的主对话。
    Codex(u32),
}

/// 一个终端的对话从哪里读，和列表上认出来的是同一个 agent。
///
/// `list` 是 agent 向 cmux 的登记，`running` 是看进程认出来的。看不到进程(例如在 tmux 里)时才只凭登记：
/// Claude Code 派出去的 Codex 也会登记在同一个终端上。
fn conversation(
    list: &Value,
    surface_id: &str,
    running: Option<(AgentKind, u32)>,
) -> Option<Conversation> {
    let claude = || active_claude_transcript(list, surface_id).map(Conversation::Claude);
    let registered = || live_codex_pid(list, surface_id);
    match running {
        Some((AgentKind::ClaudeCode, _)) => claude(),
        Some((AgentKind::Codex, pid)) => Some(Conversation::Codex(registered().unwrap_or(pid))),
        Some((AgentKind::Other, _)) => None,
        None => claude().or_else(|| registered().map(Conversation::Codex)),
    }
}

/// 对话来自 Codex 的各个终端和它的进程号，见 [`conversation`]。
fn leading_codex(
    list: &Value,
    running: &HashMap<String, (AgentKind, u32)>,
) -> HashMap<String, u32> {
    let registered = list["sessions"].as_array().into_iter().flatten();
    registered
        .filter_map(|session| session["surface_id"].as_str())
        .chain(running.keys().map(String::as_str))
        .filter_map(|surface_id| {
            match conversation(list, surface_id, running.get(surface_id).copied())? {
                Conversation::Codex(pid) => Some((surface_id.to_owned(), pid)),
                Conversation::Claude(_) => None,
            }
        })
        .collect()
}

impl SocketCmux {
    /// 用一个请求应答客户端创建。
    pub fn new(rpc: RpcClient) -> Self {
        Self {
            rpc,
            cli: cli_path().into(),
            claude: std::env::home_dir().unwrap_or_default().join(".claude"),
            // 从当前时间算起：重启以后不会又用到上次用过的序号。
            listing: AtomicU64::new(
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |since| since.as_millis() as u64),
            ),
            shown: Mutex::new(HashMap::new()),
            agents: Mutex::new(None),
        }
    }

    /// 让 cmux 命令行做一件事。关闭和改名在 cmux 的公开说明里只有命令行的写法，所以不直接调接口。
    async fn command(&self, args: &[&str]) -> Result<(), CmuxError> {
        let output = tokio::process::Command::new(&self.cli).args(args).output();
        let output = tokio::time::timeout(CLI_TIMEOUT, output)
            .await
            .map_err(|_| CmuxError::Timeout)??;
        if output.status.success() {
            return Ok(());
        }
        Err(command_failure(&String::from_utf8_lossy(&output.stderr)))
    }

    /// 各个终端里正在跑哪种 agent 和它的进程号，按会话标识。
    async fn running_agents(&self) -> Result<HashMap<String, (AgentKind, u32)>, CmuxError> {
        let top = self
            .rpc
            .call("system.top", json!({"all_windows": true}))
            .await?;
        Ok(agents_in_terminals(&top))
    }

    /// 各个终端里的 Codex 正在谈的那段对话的记录文件，按会话标识；`pids` 是各个终端里 Codex 的进程号。
    ///
    /// 还没有开始对话，或看不出是哪一段的不在里面：宁可没有，也不能拿别的会话的来显示。
    async fn codex_rollouts(&self, pids: &HashMap<String, u32>) -> HashMap<String, PathBuf> {
        if pids.is_empty() {
            return HashMap::new();
        }
        let asked: Vec<String> = pids.values().map(u32::to_string).collect();
        let mut files = open_files_of(["-p", &asked.join(",")]).await;
        let direct = |files: &HashMap<u32, OpenFiles>, pid: &u32| {
            let own = files.get(pid).filter(|own| !own.is_shared())?;
            main_rollouts(&own.rollouts).into_iter().next()
        };
        let (mut found, mut rest) = (HashMap::new(), Vec::new());
        for (surface_id, pid) in pids {
            match direct(&files, pid) {
                Some(path) => drop(found.insert(surface_id.clone(), path)),
                None => rest.push((surface_id, *pid)),
            }
        }
        if rest.is_empty() {
            return found;
        }
        // 自己没有打开记录的，看它连着哪个共用的后台。
        files.extend(open_files_of(["-c", "codex"]).await);
        // 每个后台里的对话只读一遍，连着它的几个终端都拿这一份比。
        let mut said: HashMap<u32, Arc<Vec<Said>>> = HashMap::new();
        for (surface_id, pid) in rest {
            let Some(own) = files.get(&pid) else {
                continue;
            };
            let server = files.iter().find(|(id, other)| {
                other.is_shared() && (**id == pid || own.is_attached_to(other))
            });
            let Some((server, open)) = server else {
                continue;
            };
            let read = said.entry(*server).or_default();
            if let Some(path) = self.conversation_shown(surface_id, pid, open, read).await {
                found.insert(surface_id.clone(), path);
            }
        }
        found
    }

    /// 后台进程 `server` 打开着的几段对话里，这个终端的画面上是哪一段。
    ///
    /// 用户在电脑上往上翻，或画面上全是命令输出时看不出来，沿用上次认出来的。
    /// `said` 是这一轮里已经读出来的，为空时才去读。
    async fn conversation_shown(
        &self,
        surface_id: &str,
        pid: u32,
        server: &OpenFiles,
        said: &mut Arc<Vec<Said>>,
    ) -> Option<PathBuf> {
        let known = self
            .shown
            .lock()
            .expect("画面上的对话")
            .get(surface_id)
            .cloned()
            .filter(|(owner, _, path)| *owner == pid && server.rollouts.contains(path));
        if let Some((_, at, path)) = &known
            && at.elapsed() < SHOWN_TTL
        {
            return Some(path.clone());
        }
        let screen = self.read_text(surface_id, SCREEN_LINES).await.ok()?;
        let (rollouts, mut read) = (server.rollouts.clone(), said.clone());
        // 要读每一份的最后一页，放到可以阻塞的线程上。
        let compared = tokio::task::spawn_blocking(move || {
            if read.is_empty() {
                read = Arc::new(said_in(main_rollouts(&rollouts)));
            }
            (shown_on_screen(&screen, &read), read)
        });
        let (seen, read) = compared.await.expect("比对画面和记录");
        *said = read;
        let path = seen.or(known.map(|(_, _, path)| path))?;
        self.shown
            .lock()
            .expect("画面上的对话")
            .insert(surface_id.to_owned(), (pid, Instant::now(), path.clone()));
        Some(path)
    }
}

/// 把 cmux 的应答解码成指定结构，格式不符时报协议错误。
fn decode<T: DeserializeOwned>(value: Value) -> Result<T, CmuxError> {
    serde_json::from_value(value).map_err(|error| CmuxError::Protocol(error.to_string()))
}

#[derive(Deserialize)]
struct WindowList {
    windows: Vec<WindowItem>,
}

#[derive(Deserialize)]
struct WindowItem {
    id: String,
}

#[derive(Deserialize)]
struct WorkspaceList {
    workspaces: Vec<WorkspaceItem>,
}

#[derive(Deserialize)]
struct WorkspaceItem {
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    index: u32,
    #[serde(default)]
    current_directory: String,
}

#[derive(Deserialize)]
struct CreatedReply {
    workspace_id: String,
    surface_id: String,
}

impl From<CreatedReply> for CreatedTerminal {
    fn from(reply: CreatedReply) -> Self {
        Self {
            workspace_id: reply.workspace_id,
            surface_id: reply.surface_id,
        }
    }
}

#[derive(Deserialize)]
struct SurfaceList {
    surfaces: Vec<SurfaceItem>,
}

#[derive(Deserialize)]
struct SurfaceItem {
    id: String,
    #[serde(default)]
    title: String,
    #[serde(rename = "type", default)]
    kind: String,
}

#[derive(Deserialize)]
struct RawInputState {
    #[serde(default)]
    agent: bool,
    #[serde(default)]
    lifecycle: String,
    #[serde(default)]
    state: String,
    #[serde(default)]
    blocks_typing: bool,
}

#[derive(Deserialize)]
struct PasteReply {
    #[serde(default)]
    submitted: bool,
}

#[derive(Deserialize)]
struct TextReply {
    #[serde(default)]
    text: String,
}

impl CmuxApi for SocketCmux {
    async fn workspaces(&self) -> Result<Vec<WorkspaceInfo>, CmuxError> {
        let windows: WindowList = decode(self.rpc.call("window.list", json!({})).await?)?;
        let mut all = Vec::new();
        for window in windows.windows {
            let listed = self
                .rpc
                .call("workspace.list", json!({"window_id": window.id}))
                .await;
            let reply = match listed {
                Ok(reply) => reply,
                // 列出窗口之后它被关闭了：跳过它，其余照常。
                Err(CmuxError::Rpc { .. }) => continue,
                Err(error) => return Err(error),
            };
            let mut list = decode::<WorkspaceList>(reply)?.workspaces;
            list.sort_by_key(|item| item.index);
            for item in list {
                let index = all.len() as u32;
                all.push(WorkspaceInfo {
                    id: item.id,
                    title: item.title,
                    index,
                    directory: item.current_directory,
                });
            }
        }
        Ok(all)
    }

    fn expire_surfaces(&self) {
        self.listing.fetch_add(1, Ordering::Relaxed);
    }

    async fn surfaces(&self, workspace_id: &str) -> Result<Vec<SurfaceInfo>, CmuxError> {
        // cmux(0.65.2)按参数缓存清单，没有有效期，要等窗格布局、标题或目录变了才更新；
        // 在它里面按 Command+T 新开标签页不算。它不认识的参数会被忽略，但会算作另一次查询。
        let reply = self
            .rpc
            .call(
                "surface.list",
                json!({
                    "workspace_id": workspace_id,
                    "codehush_listing": self.listing.load(Ordering::Relaxed),
                }),
            )
            .await?;
        Ok(decode::<SurfaceList>(reply)?
            .surfaces
            .into_iter()
            .map(|item| SurfaceInfo {
                id: item.id,
                workspace_id: workspace_id.to_owned(),
                title: item.title,
                is_terminal: item.kind == "terminal",
            })
            .collect())
    }

    async fn input_state(&self, surface_id: &str) -> Result<InputState, CmuxError> {
        let reply = self
            .rpc
            .call("surface.input_state", json!({"surface_id": surface_id}))
            .await?;
        let raw: RawInputState = decode(reply)?;
        Ok(InputState {
            agent: raw.agent,
            lifecycle: match raw.lifecycle.as_str() {
                "running" => Lifecycle::Running,
                "idle" => Lifecycle::Idle,
                "needsInput" => Lifecycle::NeedsInput,
                _ => Lifecycle::Unknown,
            },
            prompt: match raw.state.as_str() {
                "empty" => PromptState::Empty,
                "draft" => PromptState::Draft,
                "dialog" => PromptState::Dialog,
                _ => PromptState::Unknown,
            },
            blocks_typing: raw.blocks_typing,
        })
    }

    async fn read_text(&self, surface_id: &str, lines: u32) -> Result<String, CmuxError> {
        let reply = self
            .rpc
            .call(
                "surface.read_text",
                json!({"surface_id": surface_id, "lines": lines}),
            )
            .await?;
        Ok(decode::<TextReply>(reply)?.text)
    }

    async fn send_text(&self, surface_id: &str, text: &str) -> Result<(), CmuxError> {
        self.rpc
            .call(
                "surface.send_text",
                json!({"surface_id": surface_id, "text": text}),
            )
            .await?;
        Ok(())
    }

    async fn paste_text(
        &self,
        surface_id: &str,
        text: &str,
        submit: bool,
    ) -> Result<bool, CmuxError> {
        let mut params = json!({"surface_id": surface_id, "text": text});
        // 要提交时不指定提交键：由 cmux 按会话里跑的是哪种 agent 来选。
        if !submit {
            params["submit_key"] = json!("none");
        }
        let reply = self.rpc.call("terminal.paste", params).await?;
        Ok(decode::<PasteReply>(reply)?.submitted)
    }

    async fn send_key(&self, surface_id: &str, key: TerminalKey) -> Result<(), CmuxError> {
        self.rpc
            .call(
                "surface.send_key",
                json!({"surface_id": surface_id, "key": key.cmux_name()}),
            )
            .await?;
        Ok(())
    }

    async fn create_workspace(
        &self,
        directory: &str,
        title: &str,
        initial_input: &str,
    ) -> Result<CreatedTerminal, CmuxError> {
        let mut params = json!({"cwd": directory, "focus": false});
        if !title.is_empty() {
            params["title"] = json!(title);
        }
        if !initial_input.is_empty() {
            params["initial_input"] = json!(initial_input);
        }
        let reply = self.rpc.call("workspace.create", params).await?;
        Ok(decode::<CreatedReply>(reply)?.into())
    }

    async fn create_terminal(
        &self,
        workspace_id: &str,
        initial_input: &str,
    ) -> Result<CreatedTerminal, CmuxError> {
        let mut params = json!({"workspace_id": workspace_id, "type": "terminal", "focus": false});
        if !initial_input.is_empty() {
            params["initial_input"] = json!(initial_input);
        }
        let reply = self.rpc.call("surface.create", params).await?;
        Ok(decode::<CreatedReply>(reply)?.into())
    }

    async fn close_session(&self, workspace_id: &str, surface_id: &str) -> Result<(), CmuxError> {
        // 关不关由用户定，到这里已经问过了，所以里面有程序在运行也照关。
        let target = ["--workspace", workspace_id, "--surface", surface_id];
        let closed = self
            .command(&[&["close-surface"], &target[..], &["--force"]].concat())
            .await;
        let Err(CmuxError::Rpc { code, .. }) = &closed else {
            return closed;
        };
        if code != "invalid_state" {
            return closed;
        }
        // cmux 不肯关工作区里的最后一个。确实只剩它才关工作区，不能把用户另开的网页也一起关掉。
        self.expire_surfaces();
        match self.surfaces(workspace_id).await?.as_slice() {
            [only] if only.id == surface_id => {
                self.command(&["close-workspace", "--workspace", workspace_id, "--force"])
                    .await
            }
            _ => closed,
        }
    }

    async fn rename_session(
        &self,
        workspace_id: &str,
        surface_id: &str,
        title: &str,
    ) -> Result<(), CmuxError> {
        let target = ["--workspace", workspace_id, "--surface", surface_id];
        self.command(&[&["tab-action"], &target[..], &renaming(title)].concat())
            .await
    }

    async fn rename_workspace(&self, workspace_id: &str, title: &str) -> Result<(), CmuxError> {
        let target = ["--workspace", workspace_id];
        self.command(&[&["workspace-action"], &target[..], &renaming(title)].concat())
            .await
    }

    async fn transcript(&self, surface_id: &str) -> Result<Option<Transcript>, CmuxError> {
        let running = self.running_agents().await.unwrap_or_default();
        let running = running.get(surface_id).copied();
        if let Some((AgentKind::ClaudeCode, pid)) = running
            && let Some(session_id) = claude_session(&self.claude, pid)
        {
            let path = claude_transcript(&self.claude, &session_id);
            return Ok(path.map(|path| Transcript {
                path,
                format: TranscriptFormat::ClaudeCode,
            }));
        }
        let list = agent_sessions(Some(surface_id)).await?;
        Ok(match conversation(&list, surface_id, running) {
            Some(Conversation::Claude(path)) => Some(Transcript {
                path,
                format: TranscriptFormat::ClaudeCode,
            }),
            Some(Conversation::Codex(pid)) => {
                let only = HashMap::from([(surface_id.to_owned(), pid)]);
                let path = self.codex_rollouts(&only).await.remove(surface_id);
                path.map(|path| Transcript {
                    path,
                    format: TranscriptFormat::Codex,
                })
            }
            None => None,
        })
    }

    async fn agents(&self) -> Result<Agents, CmuxError> {
        let cached = self.agents.lock().expect("agent 缓存").clone();
        if let Some((at, agents)) = cached
            && at.elapsed() < AGENTS_TTL
        {
            return Ok(agents);
        }
        let list = agent_sessions(None).await?;
        // 认不出类型只是少个图标，不能连累提问的提醒。
        let running = self.running_agents().await.ok();
        let pids = leading_codex(&list, running.as_ref().unwrap_or(&HashMap::new()));
        let rollouts = self.codex_rollouts(&pids).await;
        let agents = Agents {
            kinds: running.map(|running| {
                running
                    .into_iter()
                    .map(|(surface_id, (kind, _))| (surface_id, kind))
                    .collect()
            }),
            rollouts,
        };
        *self.agents.lock().expect("agent 缓存") = Some((Instant::now(), agents.clone()));
        Ok(agents)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{FakeCmuxServer, FakeReply};

    fn api(server: &FakeCmuxServer) -> SocketCmux {
        SocketCmux::new(RpcClient::new(server.socket_path()))
    }

    /// 假的 cmux 命令行：把收到的参数记进 `calls`，遇到 `failing` 这个子命令时照 cmux 的写法报错。
    fn with_command(api: &mut SocketCmux, dir: &Path, failing: &str, said: &str) {
        use std::os::unix::fs::PermissionsExt;
        let program = dir.join("cmux");
        let script = format!(
            "#!/bin/sh\nfor arg in \"$@\"; do printf '[%s]' \"$arg\"; done >> '{calls}'\necho >> '{calls}'\n\
             if [ \"$1\" = '{failing}' ]; then echo 'Error: {said}' >&2; exit 1; fi\n",
            calls = dir.join("calls").display(),
        );
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        api.cli = program;
    }

    fn calls(dir: &Path) -> Vec<String> {
        let calls = std::fs::read_to_string(dir.join("calls")).unwrap_or_default();
        calls.lines().map(str::to_owned).collect()
    }

    /// `W1` 里有这些 surface 的假接口。
    fn holding(surfaces: &'static [&'static str]) -> FakeCmuxServer {
        FakeCmuxServer::start(move |method, _| match method {
            "surface.list" => {
                let list: Vec<Value> = surfaces
                    .iter()
                    .map(|id| json!({"id": id, "title": "t", "type": "browser"}))
                    .collect();
                FakeReply::Ok(json!({"surfaces": list}))
            }
            _ => unknown(),
        })
    }

    #[tokio::test]
    async fn closing_a_session_ends_what_runs_in_it() {
        let dir = tempfile::tempdir().unwrap();
        let server = holding(&["S1", "S2"]);
        let mut api = api(&server);
        with_command(&mut api, dir.path(), "none", "");

        api.close_session("W1", "S1").await.unwrap();

        assert_eq!(
            calls(dir.path()),
            ["[close-surface][--workspace][W1][--surface][S1][--force]"]
        );
    }

    /// cmux 不肯关工作区里的最后一个，要改成关工作区。里面还有别的(例如网页)时不能连它们一起关掉。
    #[tokio::test]
    async fn closing_the_only_session_closes_its_workspace() {
        let refused = "invalid_state: Cannot close the last surface";
        let only = tempfile::tempdir().unwrap();
        let server = holding(&["S1"]);
        let mut alone = api(&server);
        with_command(&mut alone, only.path(), "close-surface", refused);

        alone.close_session("W1", "S1").await.unwrap();

        assert_eq!(
            calls(only.path())[1..],
            ["[close-workspace][--workspace][W1][--force]"]
        );

        let shared = tempfile::tempdir().unwrap();
        let server = holding(&["S1", "B1"]);
        let mut together = api(&server);
        with_command(&mut together, shared.path(), "close-surface", refused);

        let failure = together.close_session("W1", "S1").await.unwrap_err();

        assert!(
            matches!(failure, CmuxError::Rpc { ref code, .. } if code == "invalid_state"),
            "{failure:?}"
        );
        assert_eq!(calls(shared.path()).len(), 1);
    }

    #[tokio::test]
    async fn renaming_to_nothing_brings_back_the_automatic_title() {
        let dir = tempfile::tempdir().unwrap();
        let server = holding(&[]);
        let mut api = api(&server);
        with_command(&mut api, dir.path(), "none", "");

        api.rename_session("W1", "S1", "限流 方案").await.unwrap();
        api.rename_session("W1", "S1", "").await.unwrap();
        api.rename_workspace("W1", "导出改造").await.unwrap();
        api.rename_workspace("W1", "").await.unwrap();

        assert_eq!(
            calls(dir.path()),
            [
                "[tab-action][--workspace][W1][--surface][S1][--action][rename][--title][限流 方案]",
                "[tab-action][--workspace][W1][--surface][S1][--action][clear-name]",
                "[workspace-action][--workspace][W1][--action][rename][--title][导出改造]",
                "[workspace-action][--workspace][W1][--action][clear-name]",
            ]
        );
    }

    #[tokio::test]
    async fn a_failing_command_reports_the_same_codes_as_the_socket() {
        let dir = tempfile::tempdir().unwrap();
        let server = holding(&[]);
        let mut api = api(&server);
        with_command(
            &mut api,
            dir.path(),
            "tab-action",
            "not_found: Workspace not found",
        );

        let failure = api.rename_session("W1", "S1", "x").await.unwrap_err();

        assert!(
            matches!(failure, CmuxError::Rpc { ref code, .. } if code == "not_found"),
            "{failure:?}"
        );
    }

    fn unknown() -> FakeReply {
        FakeReply::Err {
            code: "method_not_found".to_owned(),
            message: "Unknown method".to_owned(),
        }
    }

    /// 几个终端共用一个后台时，看不出画面上是哪一段就沿用认出来过的，不能换成别的终端正在谈的。
    #[tokio::test]
    async fn an_ambiguous_screen_keeps_the_conversation_already_recognized() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, said: &str| {
            let path = dir.path().join(name);
            let item = |kind: &str, text: &str| {
                let content = json!([{"type": "text", "text": text}]);
                json!({"type": "event_msg", "payload": {
                    "type": "item_completed", "item": {"type": kind, "content": content},
                }})
            };
            let lines = [
                json!({"type": "session_meta", "payload": {"source": "vscode"}}),
                item("UserMessage", said),
                item("AgentMessage", "可以"),
            ];
            std::fs::write(&path, lines.map(|line| format!("{line}\n")).concat()).unwrap();
            path
        };
        let mine = write("mine", "修复导出接口的超时问题");
        // 后写的排在前面。
        let other = write("other", "整理本周的发布说明");
        let mut server = OpenFiles::default();
        server.rollouts = vec![other.clone(), mine.clone()];
        let screen = Arc::new(Mutex::new(String::new()));
        let shown = screen.clone();
        let cmux = FakeCmuxServer::start(move |_, _| {
            FakeReply::Ok(json!({"text": *shown.lock().unwrap()}))
        });
        let api = api(&cmux);
        // 画面上说过的话，和输入区里还没发出去的。
        let look = async |said: &str, draft: &str| {
            *screen.lock().unwrap() = format!("› {said}\n\n────\n› {draft}\n────\n");
            for (_, at, _) in api.shown.lock().unwrap().values_mut() {
                *at -= SHOWN_TTL;
            }
            api.conversation_shown("S1", 7, &server, &mut Arc::default())
                .await
        };

        assert_eq!(look("可以", "").await, None);
        assert_eq!(look("修复导出接口的超时问题", "").await, Some(mine.clone()));
        assert_eq!(look("可以", "").await, Some(mine.clone()));
        assert_eq!(look("可以", "整理本周的发布说明").await, Some(mine));
        // 在同一个终端里换了一段。
        assert_eq!(look("整理本周的发布说明", "").await, Some(other));
    }

    /// 真实的 cmux 按参数缓存会话清单，在它里面按 Command+T 新开标签页时不更新缓存。
    #[tokio::test]
    async fn expiring_the_listing_gets_past_the_list_cmux_has_cached() {
        let tabs = Arc::new(AtomicU64::new(1));
        let cache = Mutex::new(HashMap::new());
        let opened = tabs.clone();
        let server = FakeCmuxServer::start(move |_, params| {
            let mut cache = cache.lock().unwrap();
            let reply = cache.entry(params.to_string()).or_insert_with(|| {
                let surfaces: Vec<_> = (0..opened.load(Ordering::SeqCst))
                    .map(|n| json!({"id": format!("S{n}"), "title": "终端", "type": "terminal"}))
                    .collect();
                json!({"surfaces": surfaces})
            });
            FakeReply::Ok(reply.clone())
        });
        let api = api(&server);
        assert_eq!(api.surfaces("W1").await.unwrap().len(), 1);

        tabs.store(2, Ordering::SeqCst);
        assert_eq!(api.surfaces("W1").await.unwrap().len(), 1);
        api.expire_surfaces();
        assert_eq!(api.surfaces("W1").await.unwrap().len(), 2);
    }

    /// 对话要和列表上认出来的是同一个 agent，不能是同一个终端里以前的，或它派出去的帮手的。
    #[test]
    fn the_conversation_shown_belongs_to_the_agent_that_is_running() {
        let list = json!({"sessions": [
            {"surface_id": "S1", "agent": "claude", "active_for_surface": true,
             "transcript_backed": true, "transcript_path": "/claude.jsonl"},
            {"surface_id": "S1", "agent": "codex", "active_for_surface": false,
             "stored_pid_exists": true, "pid": 31},
        ]});
        let claude = Some(Conversation::Claude("/claude.jsonl".into()));

        let led_by = |kind| conversation(&list, "S1", Some((kind, 99)));
        assert_eq!(led_by(AgentKind::ClaudeCode), claude);
        assert_eq!(led_by(AgentKind::Codex), Some(Conversation::Codex(31)));
        assert_eq!(led_by(AgentKind::Other), None);
        // 看不到进程(例如在 tmux 里)，或查询失败时，按登记的来。
        assert_eq!(conversation(&list, "S1", None), claude);

        // 提问的提醒只看主导的 Codex，和对话取的是同一个。
        let watched = |running: &[(AgentKind, u32)]| {
            let running = running.iter().map(|agent| ("S1".to_owned(), *agent));
            leading_codex(&list, &running.collect())
        };
        assert_eq!(watched(&[(AgentKind::ClaudeCode, 99)]), HashMap::new());
        assert_eq!(watched(&[]), HashMap::new());
        let codex = HashMap::from([("S1".to_owned(), 31)]);
        assert_eq!(watched(&[(AgentKind::Codex, 99)]), codex);
    }

    /// 进程已经没了的 Claude Code，记录仍标为当前，不能再拿来当对话。
    #[test]
    fn an_exited_claude_code_leaves_no_conversation() {
        let list = json!({"sessions": [
            {"surface_id": "S1", "agent": "claude", "active_for_surface": true, "stored_pid_exists": false,
             "transcript_backed": true, "transcript_path": "/claude.jsonl"},
        ]});

        assert_eq!(conversation(&list, "S1", None), None);
        // 恢复的 Codex 还没登记，按进程认。
        let resumed = HashMap::from([("S1".to_owned(), (AgentKind::Codex, 99))]);
        assert_eq!(
            leading_codex(&list, &resumed),
            HashMap::from([("S1".to_owned(), 99)])
        );
    }

    /// 在 Claude Code 里换到另一段对话以后，cmux 登记的可能还是原来那段，所以以进程自己写的为准。
    #[tokio::test]
    async fn a_running_claude_code_tells_which_conversation_it_is_in() {
        let server = FakeCmuxServer::start(|method, _| match method {
            "system.top" => FakeReply::Ok(json!({
                "coding_agents": [{"id": "claude", "resources": {"pids": [21, 31]}}],
                "windows": [{"workspaces": [{"panes": [{"surfaces": [
                    {"id": "S1", "resources": {"pids": [20, 21]}},
                    {"id": "S2", "resources": {"pids": [30, 31]}},
                ]}]}]}],
            })),
            _ => unknown(),
        });
        let claude = tempfile::tempdir().unwrap();
        let write = |path: &str, content: &str| {
            let path = claude.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, content).unwrap();
            path
        };
        write("projects/-work-a/before.jsonl", "");
        // 记录留在开始这段对话的目录下，和进程现在所在的目录不一定相同。
        let resumed = write("projects/-work/resumed.jsonl", "");
        write(
            "sessions/21.json",
            r#"{"pid": 21, "sessionId": "resumed", "cwd": "/work/a"}"#,
        );
        write(
            "sessions/31.json",
            r#"{"pid": 31, "sessionId": "fresh", "cwd": "/work/a"}"#,
        );
        let mut api = api(&server);
        api.claude = claude.path().into();

        let found = api.transcript("S1").await.unwrap();
        let format = TranscriptFormat::ClaudeCode;
        assert_eq!(
            found,
            Some(Transcript {
                path: resumed,
                format
            })
        );
        // 刚开始的对话还没有记录，不能拿登记里以前的那段来显示。
        assert_eq!(api.transcript("S2").await.unwrap(), None);
    }

    #[test]
    fn a_terminal_is_told_by_the_agent_processes_in_it() {
        let surface = |id: &str, pids: &[u32]| json!({"id": id, "resources": {"pids": pids}});
        let top = json!({
            "coding_agents": [
                {"id": "claude", "resources": {"pids": [11, 21]}},
                {"id": "codex", "resources": {"pids": [12, 31]}},
                {"id": "opencode", "resources": {"pids": [41]}},
            ],
            "windows": [{"workspaces": [{"panes": [{"surfaces": [
                // Claude Code 里启动了 Codex。
                surface("AAAA", &[10, 12, 11]),
                surface("BBBB", &[20, 21]),
                surface("CCCC", &[30, 31]),
            ]}]}, {"panes": [{"surfaces": [surface("DDDD", &[41]), surface("EEEE", &[50])]}]}]}],
        });

        assert_eq!(
            agents_in_terminals(&top),
            HashMap::from([
                ("AAAA".to_owned(), (AgentKind::ClaudeCode, 11)),
                ("BBBB".to_owned(), (AgentKind::ClaudeCode, 21)),
                ("CCCC".to_owned(), (AgentKind::Codex, 31)),
                ("DDDD".to_owned(), (AgentKind::Other, 41)),
            ])
        );
    }

    #[tokio::test]
    async fn workspaces_walks_every_window() {
        let server = FakeCmuxServer::start(|method, params| match method {
            "window.list" => FakeReply::Ok(json!({"windows": [{"id": "W1"}, {"id": "W2"}]})),
            "workspace.list" => {
                let window = params["window_id"].as_str().unwrap_or_default();
                FakeReply::Ok(json!({"workspaces": [
                    {"id": format!("{window}-ws"), "title": format!("标题 {window}"), "index": 0, "pinned": false,
                     "current_directory": format!("/work/{window}")}
                ]}))
            }
            _ => unknown(),
        });

        let list = api(&server).workspaces().await.unwrap();

        assert_eq!(
            list,
            vec![
                WorkspaceInfo {
                    id: "W1-ws".into(),
                    title: "标题 W1".into(),
                    index: 0,
                    directory: "/work/W1".into()
                },
                WorkspaceInfo {
                    id: "W2-ws".into(),
                    title: "标题 W2".into(),
                    index: 1,
                    directory: "/work/W2".into()
                },
            ]
        );
    }

    #[tokio::test]
    async fn a_window_closed_while_listing_is_skipped() {
        let server = FakeCmuxServer::start(|method, params| match method {
            "window.list" => FakeReply::Ok(json!({"windows": [{"id": "gone"}, {"id": "W2"}]})),
            "workspace.list" if params["window_id"] == "gone" => FakeReply::Err {
                code: "not_found".into(),
                message: "Window not found".into(),
            },
            "workspace.list" => FakeReply::Ok(json!({"workspaces": [
                {"id": "ws", "title": "排查", "index": 0, "pinned": false, "current_directory": "/work"}
            ]})),
            _ => unknown(),
        });

        let list = api(&server).workspaces().await.unwrap();

        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "ws");
    }

    #[tokio::test]
    async fn a_workspace_is_created_in_a_directory_without_taking_focus() {
        let server = FakeCmuxServer::start(|method, params| {
            assert_eq!(method, "workspace.create");
            assert_eq!(
                params,
                &json!({"cwd": "/work/export", "focus": false, "title": "导出改造", "initial_input": "claude\r"})
            );
            FakeReply::Ok(json!({"workspace_id": "W9", "surface_id": "S9", "window_id": "X"}))
        });

        let created = api(&server)
            .create_workspace("/work/export", "导出改造", "claude\r")
            .await
            .unwrap();

        assert_eq!(
            created,
            CreatedTerminal {
                workspace_id: "W9".into(),
                surface_id: "S9".into()
            }
        );
    }

    #[tokio::test]
    async fn an_empty_title_or_initial_input_is_left_out_when_creating() {
        let server = FakeCmuxServer::start(|method, params| match method {
            "workspace.create" => {
                assert_eq!(params, &json!({"cwd": "/work", "focus": false}));
                FakeReply::Ok(json!({"workspace_id": "W9", "surface_id": "S9"}))
            }
            "surface.create" => {
                assert_eq!(
                    params,
                    &json!({"workspace_id": "W1", "type": "terminal", "focus": false})
                );
                FakeReply::Ok(json!({"workspace_id": "W1", "surface_id": "S8", "pane_id": "P"}))
            }
            _ => unknown(),
        });
        let api = api(&server);

        api.create_workspace("/work", "", "").await.unwrap();
        let terminal = api.create_terminal("W1", "").await.unwrap();

        assert_eq!(
            terminal,
            CreatedTerminal {
                workspace_id: "W1".into(),
                surface_id: "S8".into()
            }
        );
    }

    #[tokio::test]
    async fn surfaces_marks_terminals() {
        let server = FakeCmuxServer::start(|method, params| match method {
            "surface.list" => {
                assert_eq!(params["workspace_id"], "WS");
                FakeReply::Ok(json!({"surfaces": [
                    {"id": "S1", "title": "终端", "type": "terminal"},
                    {"id": "S2", "title": "网页", "type": "browser"}
                ]}))
            }
            _ => unknown(),
        });

        let list = api(&server).surfaces("WS").await.unwrap();

        assert_eq!(list.len(), 2);
        assert_eq!(
            list[0],
            SurfaceInfo {
                id: "S1".into(),
                workspace_id: "WS".into(),
                title: "终端".into(),
                is_terminal: true
            }
        );
        assert!(!list[1].is_terminal);
    }

    #[tokio::test]
    async fn input_state_parses_fields() {
        let server = FakeCmuxServer::start(|_, params| {
            if params["surface_id"] == "waiting" {
                FakeReply::Ok(json!({
                    "agent": true, "lifecycle": "needsInput", "state": "dialog",
                    "blocks_typing": true, "waiting_on_human": true, "terminal": true
                }))
            } else {
                FakeReply::Ok(json!({"agent": false, "lifecycle": "brand-new", "state": "???"}))
            }
        });
        let api = api(&server);

        let waiting = api.input_state("waiting").await.unwrap();
        let other = api.input_state("other").await.unwrap();

        assert_eq!(
            waiting,
            InputState {
                agent: true,
                lifecycle: Lifecycle::NeedsInput,
                prompt: PromptState::Dialog,
                blocks_typing: true
            }
        );
        assert_eq!(
            other,
            InputState {
                agent: false,
                lifecycle: Lifecycle::Unknown,
                prompt: PromptState::Unknown,
                blocks_typing: false
            }
        );
    }

    #[tokio::test]
    async fn read_text_returns_text_field() {
        let server = FakeCmuxServer::start(|method, params| {
            assert_eq!(method, "surface.read_text");
            assert_eq!(params["lines"], 40);
            FakeReply::Ok(json!({"text": "第一行\n第二行", "base64": "忽略"}))
        });

        let text = api(&server).read_text("S1", 40).await.unwrap();

        assert_eq!(text, "第一行\n第二行");
    }

    #[tokio::test]
    async fn send_text_passes_surface_and_text() {
        let server = FakeCmuxServer::start(|_, _| FakeReply::Ok(json!({"queued": false})));

        api(&server).send_text("S1", "你好").await.unwrap();

        let request = &server.requests()[0];
        assert_eq!(request["method"], "surface.send_text");
        assert_eq!(
            request["params"],
            json!({"surface_id": "S1", "text": "你好"})
        );
    }

    #[tokio::test]
    async fn paste_text_hands_over_the_whole_text_and_reports_whether_it_was_submitted() {
        let server = FakeCmuxServer::start(|_, params| {
            // cmux 送到了文字、但提交键没发出去时，应答仍是成功，只是 submitted 为 false。
            FakeReply::Ok(json!({"delivery": "delivered", "submitted": params["text"] != "没提交"}))
        });
        let api = api(&server);

        let submitted = api.paste_text("S1", "第一行\n第二行", true).await.unwrap();
        let left = api.paste_text("S1", "没提交", true).await.unwrap();
        api.paste_text("S1", "先放着", false).await.unwrap();

        assert!(submitted);
        assert!(!left);
        let requests = server.requests();
        assert_eq!(requests.len(), 3);
        assert_eq!(requests[0]["method"], "terminal.paste");
        assert_eq!(
            requests[0]["params"],
            json!({"surface_id": "S1", "text": "第一行\n第二行"})
        );
        assert_eq!(
            requests[2]["params"],
            json!({"surface_id": "S1", "text": "先放着", "submit_key": "none"})
        );
    }

    #[tokio::test]
    async fn send_key_uses_cmux_names() {
        let server = FakeCmuxServer::start(|_, _| FakeReply::Ok(json!({"queued": false})));
        let api = api(&server);

        for key in [
            TerminalKey::Enter,
            TerminalKey::ShiftEnter,
            TerminalKey::Escape,
            TerminalKey::Up,
            TerminalKey::Down,
            TerminalKey::Left,
            TerminalKey::Right,
            TerminalKey::PageUp,
            TerminalKey::PageDown,
            TerminalKey::Backspace,
        ] {
            api.send_key("S1", key).await.unwrap();
        }

        let keys: Vec<Value> = server
            .requests()
            .iter()
            .map(|request| request["params"]["key"].clone())
            .collect();
        // 这些名称在只运行读键程序的临时工作区里实测过：Shift+回车送达的是带 Shift 的回车，不是普通回车。
        assert_eq!(
            keys,
            [
                "enter",
                "shift+enter",
                "escape",
                "up",
                "down",
                "left",
                "right",
                "pageup",
                "pagedown",
                "backspace"
            ]
            .map(|name| json!(name))
        );
        assert_eq!(server.requests()[0]["method"], "surface.send_key");
    }
}
