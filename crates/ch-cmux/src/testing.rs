//! 测试用的假 cmux：按约定格式应答的 Unix socket 服务。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

use crate::api::CmuxApi;
use crate::error::CmuxError;
use crate::model::{
    AgentKind, Agents, CreatedTerminal, InputState, Lifecycle, PromptState, SurfaceInfo,
    TerminalKey, WorkspaceInfo,
};
use crate::transcript::{Transcript, TranscriptFormat};

/// 假服务对一次请求的处理方式。
pub enum FakeReply {
    /// 正常应答，内容作为 `result`。
    Ok(Value),
    /// 业务错误。
    Err {
        /// 错误代码。
        code: String,
        /// 说明文字。
        message: String,
    },
    /// 不应答，连接保持打开。
    Hang,
    /// 原样写出这一行，用来构造不合约定的应答。
    Raw(String),
    /// 依次写出多行后关闭连接，用来模拟事件流。
    Stream(Vec<String>),
}

/// 在临时目录里监听 Unix socket 的假 cmux。
pub struct FakeCmuxServer {
    _dir: tempfile::TempDir,
    path: PathBuf,
    requests: Arc<Mutex<Vec<Value>>>,
    task: tokio::task::JoinHandle<()>,
}

impl FakeCmuxServer {
    /// 启动假服务。`handler` 收到方法名和参数，决定如何应答。
    ///
    /// 必须在 tokio 运行时里调用。
    pub fn start(handler: impl Fn(&str, &Value) -> FakeReply + Send + Sync + 'static) -> Self {
        let dir = tempfile::tempdir().expect("创建临时目录");
        let path = dir.path().join("s");
        let listener = UnixListener::bind(&path).expect("监听假接口");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let handler = Arc::new(handler);
        let recorded = requests.clone();
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let handler = handler.clone();
                let recorded = recorded.clone();
                tokio::spawn(async move {
                    let (read, mut write) = stream.into_split();
                    let mut lines = BufReader::new(read).lines();
                    while let Ok(Some(line)) = lines.next_line().await {
                        let Ok(request) = serde_json::from_str::<Value>(&line) else {
                            return;
                        };
                        let id = request.get("id").cloned().unwrap_or(Value::Null);
                        let method = request
                            .get("method")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned();
                        let params = request.get("params").cloned().unwrap_or(Value::Null);
                        recorded.lock().expect("记录请求").push(request);
                        let (out, close) = match handler(&method, &params) {
                            FakeReply::Ok(result) => (
                                vec![json!({"id": id, "ok": true, "result": result}).to_string()],
                                false,
                            ),
                            FakeReply::Err { code, message } => (
                                vec![
                                    json!({"id": id, "ok": false, "error": {"code": code, "message": message}})
                                        .to_string(),
                                ],
                                false,
                            ),
                            FakeReply::Raw(text) => (vec![text], false),
                            FakeReply::Stream(frames) => (frames, true),
                            FakeReply::Hang => {
                                std::future::pending::<()>().await;
                                return;
                            }
                        };
                        for text in out {
                            if write
                                .write_all(format!("{text}\n").as_bytes())
                                .await
                                .is_err()
                            {
                                return;
                            }
                        }
                        if close {
                            return;
                        }
                    }
                });
            }
        });
        Self {
            _dir: dir,
            path,
            requests,
            task,
        }
    }

    /// 假接口的路径。
    pub fn socket_path(&self) -> &Path {
        &self.path
    }

    /// 到目前为止收到的全部请求，按到达顺序。
    pub fn requests(&self) -> Vec<Value> {
        self.requests.lock().expect("读取请求记录").clone()
    }
}

impl Drop for FakeCmuxServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// 假 cmux 记录下来的一次输入。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SentInput {
    /// 逐字输入的文字。
    Text(String),
    /// 整段送进去的文字。
    Paste {
        /// 文字。
        text: String,
        /// 是否要求提交。
        submit: bool,
    },
    /// 按下的键。
    Key(TerminalKey),
}

#[derive(Default)]
struct FakeState {
    stopped: bool,
    refusing: bool,
    workspaces: Vec<WorkspaceInfo>,
    surfaces: Vec<SurfaceInfo>,
    input: HashMap<String, InputState>,
    text: HashMap<String, String>,
    sent: Vec<(String, SentInput)>,
    // 整段文字送到之后，提交键发不出去。
    submit_broken: bool,
    transcripts: HashMap<String, Transcript>,
    kinds: HashMap<String, AgentKind>,
    // 查不出各个终端里跑的是哪种 agent。
    agents_broken: bool,
    expired_listings: u32,
    transcript_delay: Duration,
    terminal_delay: Duration,
    input_delay: Duration,
    // 已经新建过多少个工作区和终端，用来给它们编号。
    created: u32,
    // 新建的工作区要再列几次清单才出现；以及还没出现的工作区各剩几次。
    listing_lag: u32,
    unlisted: HashMap<String, u32>,
}

/// 内存里的假 cmux，实现 [`CmuxApi`]，供不想起 socket 的测试使用。
#[derive(Default)]
pub struct FakeCmux {
    state: Mutex<FakeState>,
}

/// 改成的名称；为空时是 cmux 自动取的标题。
fn automatic_unless(title: &str) -> String {
    if title.is_empty() { "Terminal" } else { title }.to_owned()
}

/// 空闲、没有对话框的 agent 输入状态，测试里的常用起点。
pub fn idle_agent() -> InputState {
    InputState {
        agent: true,
        lifecycle: Lifecycle::Idle,
        prompt: PromptState::Empty,
        blocks_typing: false,
    }
}

impl FakeCmux {
    /// 创建一个正在运行、没有任何工作区的假 cmux。
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, FakeState> {
        self.state.lock().expect("假 cmux 状态")
    }

    /// 增加一个工作区，顺序按添加先后。
    pub fn add_workspace(&self, id: &str, title: &str) {
        let mut state = self.lock();
        let index = state.workspaces.len() as u32;
        state.workspaces.push(WorkspaceInfo {
            id: id.to_owned(),
            title: title.to_owned(),
            index,
            directory: String::new(),
        });
    }

    /// 让之后新建的工作区再列 `listings` 次清单才出现。真实的 cmux 在新建后几十毫秒才把它列出来。
    pub fn set_listing_lag(&self, listings: u32) {
        self.lock().listing_lag = listings;
    }

    /// 指定一个工作区所在的目录。
    pub fn set_directory(&self, workspace_id: &str, directory: &str) {
        for workspace in &mut self.lock().workspaces {
            if workspace.id == workspace_id {
                directory.clone_into(&mut workspace.directory);
            }
        }
    }

    /// 在工作区里加一个刚打开的终端，屏幕上是启动时替用户输入的文字。
    fn open_terminal(
        state: &mut FakeState,
        workspace_id: String,
        initial_input: &str,
    ) -> CreatedTerminal {
        state.created += 1;
        let surface_id = format!("NS{}", state.created);
        state.surfaces.push(SurfaceInfo {
            id: surface_id.clone(),
            workspace_id: workspace_id.clone(),
            title: "Terminal".to_owned(),
            is_terminal: true,
        });
        state
            .text
            .insert(surface_id.clone(), initial_input.to_owned());
        CreatedTerminal {
            workspace_id,
            surface_id,
        }
    }

    /// 在工作区里增加一个终端会话。
    pub fn add_session(
        &self,
        workspace_id: &str,
        surface_id: &str,
        title: &str,
        input: InputState,
    ) {
        let mut state = self.lock();
        state.surfaces.push(SurfaceInfo {
            id: surface_id.to_owned(),
            workspace_id: workspace_id.to_owned(),
            title: title.to_owned(),
            is_terminal: true,
        });
        state.input.insert(surface_id.to_owned(), input);
    }

    /// 在工作区里增加一个非终端的 surface(如浏览器)。
    pub fn add_other_surface(&self, workspace_id: &str, surface_id: &str, title: &str) {
        self.lock().surfaces.push(SurfaceInfo {
            id: surface_id.to_owned(),
            workspace_id: workspace_id.to_owned(),
            title: title.to_owned(),
            is_terminal: false,
        });
    }

    /// 修改一个会话的输入状态。
    pub fn set_input_state(&self, surface_id: &str, input: InputState) {
        self.lock().input.insert(surface_id.to_owned(), input);
    }

    /// 在一个会话里启动 `kind` 这种 agent。
    pub fn set_agent(&self, surface_id: &str, kind: AgentKind) {
        self.lock().kinds.insert(surface_id.to_owned(), kind);
    }

    /// 让一个会话里的 agent 退出。
    pub fn remove_agent(&self, surface_id: &str) {
        self.lock().kinds.remove(surface_id);
    }

    /// 设置一个会话的屏幕文字。
    pub fn set_text(&self, surface_id: &str, text: &str) {
        self.lock()
            .text
            .insert(surface_id.to_owned(), text.to_owned());
    }

    /// 让之后每次读对话记录都多花这么久，用来模拟慢的网络。
    pub fn delay_transcripts(&self, delay: Duration) {
        self.lock().transcript_delay = delay;
    }

    /// 让之后每次读终端画面、每次发按键都多花这么久。
    pub fn delay_terminals(&self, delay: Duration) {
        self.lock().terminal_delay = delay;
    }

    /// 让之后每次收文字和按键都多花这么久。
    pub fn delay_input(&self, delay: Duration) {
        self.lock().input_delay = delay;
    }

    /// 指定一个会话的对话记录。
    pub fn set_transcript(&self, surface_id: &str, transcript: Transcript) {
        self.lock()
            .transcripts
            .insert(surface_id.to_owned(), transcript);
    }

    /// 会话里的 agent 退出了，不再有对话记录。
    pub fn remove_transcript(&self, surface_id: &str) {
        self.lock().transcripts.remove(surface_id);
    }

    /// 关闭一个会话。
    pub fn remove_session(&self, surface_id: &str) {
        let mut state = self.lock();
        state.surfaces.retain(|surface| surface.id != surface_id);
        state.input.remove(surface_id);
        state.text.remove(surface_id);
    }

    /// 模拟 cmux 退出或重新启动。
    pub fn set_running(&self, running: bool) {
        self.lock().stopped = !running;
    }

    /// 模拟 cmux 开着、但没有允许别的程序连接。
    pub fn set_refusing(&self, refusing: bool) {
        self.lock().refusing = refusing;
    }

    /// 让之后都查不出终端里跑的是哪种 agent。
    pub fn break_agents(&self) {
        self.lock().agents_broken = true;
    }

    /// 到目前为止绕开过几次清单缓存。
    pub fn expired_listings(&self) -> u32 {
        self.lock().expired_listings
    }

    /// 让之后的提交都发不出去：文字送到了，但还留在输入区里。
    pub fn break_submit(&self) {
        self.lock().submit_broken = true;
    }

    /// 到目前为止收到的全部输入，按先后顺序，带目标会话标识。
    pub fn sent(&self) -> Vec<(String, SentInput)> {
        self.lock().sent.clone()
    }

    fn check(state: &FakeState, surface_id: Option<&str>) -> Result<(), CmuxError> {
        if state.stopped {
            return Err(CmuxError::NotRunning);
        }
        if state.refusing {
            return Err(CmuxError::Refused);
        }
        match surface_id {
            Some(id) if !state.surfaces.iter().any(|surface| surface.id == id) => {
                Err(CmuxError::Rpc {
                    code: "not_found".to_owned(),
                    message: "未找到表面".to_owned(),
                })
            }
            _ => Ok(()),
        }
    }
}

impl CmuxApi for FakeCmux {
    async fn workspaces(&self) -> Result<Vec<WorkspaceInfo>, CmuxError> {
        let mut state = self.lock();
        Self::check(&state, None)?;
        let listed = state
            .workspaces
            .iter()
            .filter(|workspace| !state.unlisted.contains_key(&workspace.id))
            .cloned()
            .collect();
        state.unlisted.retain(|_, left| {
            *left -= 1;
            *left > 0
        });
        Ok(listed)
    }

    fn expire_surfaces(&self) {
        self.lock().expired_listings += 1;
    }

    async fn surfaces(&self, workspace_id: &str) -> Result<Vec<SurfaceInfo>, CmuxError> {
        let state = self.lock();
        Self::check(&state, None)?;
        Ok(state
            .surfaces
            .iter()
            .filter(|surface| surface.workspace_id == workspace_id)
            .cloned()
            .collect())
    }

    async fn input_state(&self, surface_id: &str) -> Result<InputState, CmuxError> {
        let state = self.lock();
        Self::check(&state, Some(surface_id))?;
        Ok(state.input.get(surface_id).copied().unwrap_or(InputState {
            agent: false,
            lifecycle: Lifecycle::Unknown,
            prompt: PromptState::Unknown,
            blocks_typing: false,
        }))
    }

    async fn read_text(&self, surface_id: &str, lines: u32) -> Result<String, CmuxError> {
        let delay = self.lock().terminal_delay;
        tokio::time::sleep(delay).await;
        let state = self.lock();
        Self::check(&state, Some(surface_id))?;
        let text = state.text.get(surface_id).cloned().unwrap_or_default();
        let all: Vec<&str> = text.split('\n').collect();
        Ok(all[all.len().saturating_sub(lines as usize)..].join("\n"))
    }

    async fn send_text(&self, surface_id: &str, text: &str) -> Result<(), CmuxError> {
        let mut state = self.lock();
        Self::check(&state, Some(surface_id))?;
        state
            .sent
            .push((surface_id.to_owned(), SentInput::Text(text.to_owned())));
        state
            .text
            .entry(surface_id.to_owned())
            .or_default()
            .push_str(text);
        Ok(())
    }

    async fn paste_text(
        &self,
        surface_id: &str,
        text: &str,
        submit: bool,
    ) -> Result<bool, CmuxError> {
        let delay = self.lock().input_delay;
        tokio::time::sleep(delay).await;
        let mut state = self.lock();
        Self::check(&state, Some(surface_id))?;
        state.sent.push((
            surface_id.to_owned(),
            SentInput::Paste {
                text: text.to_owned(),
                submit,
            },
        ));
        state
            .text
            .entry(surface_id.to_owned())
            .or_default()
            .push_str(text);
        Ok(submit && !state.submit_broken)
    }

    async fn send_key(&self, surface_id: &str, key: TerminalKey) -> Result<(), CmuxError> {
        let delay = {
            let state = self.lock();
            state.terminal_delay.max(state.input_delay)
        };
        tokio::time::sleep(delay).await;
        let mut state = self.lock();
        Self::check(&state, Some(surface_id))?;
        state
            .sent
            .push((surface_id.to_owned(), SentInput::Key(key)));
        Ok(())
    }

    async fn create_workspace(
        &self,
        directory: &str,
        title: &str,
        initial_input: &str,
    ) -> Result<CreatedTerminal, CmuxError> {
        let mut state = self.lock();
        Self::check(&state, None)?;
        state.created += 1;
        let workspace_id = format!("NW{}", state.created);
        let index = state.workspaces.len() as u32;
        // 不起名时 cmux 用终端的标题。
        let title = if title.is_empty() { "Terminal" } else { title };
        state.workspaces.push(WorkspaceInfo {
            id: workspace_id.clone(),
            title: title.to_owned(),
            index,
            directory: directory.to_owned(),
        });
        if state.listing_lag > 0 {
            let lag = state.listing_lag;
            state.unlisted.insert(workspace_id.clone(), lag);
        }
        Ok(Self::open_terminal(&mut state, workspace_id, initial_input))
    }

    async fn create_terminal(
        &self,
        workspace_id: &str,
        initial_input: &str,
    ) -> Result<CreatedTerminal, CmuxError> {
        let mut state = self.lock();
        Self::check(&state, None)?;
        if !state
            .workspaces
            .iter()
            .any(|workspace| workspace.id == workspace_id)
        {
            return Err(CmuxError::Rpc {
                code: "not_found".to_owned(),
                message: "未找到工作区".to_owned(),
            });
        }
        Ok(Self::open_terminal(
            &mut state,
            workspace_id.to_owned(),
            initial_input,
        ))
    }

    async fn close_session(&self, workspace_id: &str, surface_id: &str) -> Result<(), CmuxError> {
        let mut state = self.lock();
        Self::check(&state, Some(surface_id))?;
        state.surfaces.retain(|surface| surface.id != surface_id);
        if !state
            .surfaces
            .iter()
            .any(|surface| surface.workspace_id == workspace_id)
        {
            state
                .workspaces
                .retain(|workspace| workspace.id != workspace_id);
        }
        Ok(())
    }

    async fn rename_session(
        &self,
        _workspace_id: &str,
        surface_id: &str,
        title: &str,
    ) -> Result<(), CmuxError> {
        let mut state = self.lock();
        Self::check(&state, Some(surface_id))?;
        for surface in &mut state.surfaces {
            if surface.id == surface_id {
                surface.title = automatic_unless(title);
            }
        }
        Ok(())
    }

    async fn rename_workspace(&self, workspace_id: &str, title: &str) -> Result<(), CmuxError> {
        let mut state = self.lock();
        Self::check(&state, None)?;
        for workspace in &mut state.workspaces {
            if workspace.id == workspace_id {
                workspace.title = automatic_unless(title);
            }
        }
        Ok(())
    }

    async fn transcript(&self, surface_id: &str) -> Result<Option<Transcript>, CmuxError> {
        let delay = self.lock().transcript_delay;
        tokio::time::sleep(delay).await;
        let state = self.lock();
        Self::check(&state, Some(surface_id))?;
        Ok(state.transcripts.get(surface_id).cloned())
    }

    async fn agents(&self) -> Result<Agents, CmuxError> {
        let state = self.lock();
        Self::check(&state, None)?;
        Ok(Agents {
            kinds: (!state.agents_broken).then(|| state.kinds.clone()),
            rollouts: state
                .transcripts
                .iter()
                .filter(|(_, transcript)| transcript.format == TranscriptFormat::Codex)
                .map(|(surface_id, transcript)| (surface_id.clone(), transcript.path.clone()))
                .collect(),
        })
    }
}
