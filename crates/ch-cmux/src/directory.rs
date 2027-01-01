use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{Mutex, watch};
use tokio::time::Instant;

use crate::api::CmuxApi;
use crate::error::CmuxError;
use crate::events::{EventFrame, EventStream};
use crate::model::{AgentKind, InputState, Lifecycle, PromptState};
use crate::questions::OpenQuestions;

/// 手机上显示的会话状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    /// agent 正在运行。
    Running,
    /// agent 空闲。
    Idle,
    /// 等待用户确认：屏幕上有对话框。
    WaitingForUser,
    /// 普通终端，或状态未知。
    Unknown,
}

impl SessionState {
    /// 由 cmux 上报的输入状态得出会话状态。
    ///
    /// “等待确认”以屏幕上有没有对话框为准。cmux 的“需要输入”标记在用户答复之后可能一直留着
    /// (它的文档写明只作参考)，单凭它判断，会话在确认之后仍会显示为等待。
    /// 标记还在、而 cmux 一时认不出输入区的样子时，对话框多半还开着，仍算等待。
    fn from_input(input: &InputState) -> Self {
        match (input.lifecycle, input.prompt) {
            (_, PromptState::Dialog) | (Lifecycle::NeedsInput, PromptState::Unknown) => {
                Self::WaitingForUser
            }
            (Lifecycle::Running, _) => Self::Running,
            (Lifecycle::Idle, _) => Self::Idle,
            // “需要输入”的标记还在，但输入区是空的或有草稿：对话框已经没了，实际在运行还是空闲无从得知。
            (Lifecycle::NeedsInput | Lifecycle::Unknown, _) => Self::Unknown,
        }
    }
}

/// 一个终端会话。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionEntry {
    /// surface 标识。
    pub surface_id: String,
    /// 所属工作区。
    pub workspace_id: String,
    /// 显示标题。
    pub title: String,
    /// 是否有 agent 在向 cmux 上报状态。
    pub is_agent: bool,
    /// 跑的是哪种 agent。没有 agent，或还没认出来时为空。
    pub agent: Option<AgentKind>,
    /// 会话状态。
    pub state: SessionState,
    /// Codex 向用户提了问题，还没有回答。它提问以后可能接着工作，所以和 `state` 分开。
    pub question: bool,
    /// 此时输入文字是否会打扰正在操作的人。
    pub blocks_typing: bool,
}

impl SessionEntry {
    /// 里面是不是跑着 agent。恢复的 Codex 要到下一次发话才上报，所以认出了进程也算。
    pub fn runs_agent(&self) -> bool {
        self.is_agent || self.agent.is_some()
    }
}

/// 一个工作区和它里面的终端会话。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceEntry {
    /// 工作区标识。
    pub id: String,
    /// 显示标题。
    pub title: String,
    /// 工作区所在的目录，cmux 没有给时为空。
    pub directory: String,
    /// 工作区里的终端会话，按 cmux 给出的顺序。
    pub sessions: Vec<SessionEntry>,
}

/// 和 cmux 连上了没有。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CmuxLink {
    /// cmux 没有运行，或还没有读过。
    #[default]
    NotRunning,
    /// cmux 开着，但没有允许轻码连接。
    Refused,
    /// 连上了。
    Connected,
}

/// 某一时刻的全部会话。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DirectorySnapshot {
    /// 和 cmux 连上了没有。没有连上时 `workspaces` 为空。
    pub link: CmuxLink,
    /// 全部工作区，按显示顺序。
    pub workspaces: Vec<WorkspaceEntry>,
    /// 内容每变化一次加一，内容不变时保持不变。
    pub revision: u64,
}

impl DirectorySnapshot {
    /// 和 cmux 连上了。
    pub fn available(&self) -> bool {
        self.link == CmuxLink::Connected
    }
}

/// 维护会话快照，并在内容变化时通知订阅者。
pub struct SessionDirectory<C: CmuxApi> {
    api: Arc<C>,
    tx: watch::Sender<Arc<DirectorySnapshot>>,
    // 刷新之间互斥，避免两次刷新交错后旧结果覆盖新结果。里面是各个 Codex 会话的记录读到了哪里，按会话标识。
    refreshing: Mutex<HashMap<String, OpenQuestions>>,
}

/// 读完各份 Codex 记录里新写的内容，在会话上标出有没有提问在等回答。
async fn mark_questions(
    watched: &mut HashMap<String, OpenQuestions>,
    workspaces: &mut [WorkspaceEntry],
) {
    let mut reading = std::mem::take(watched);
    // 第一次要读完整份记录，真实的有一百多 MB，所以放到可以阻塞的线程上。
    let read = tokio::task::spawn_blocking(move || {
        for questions in reading.values_mut() {
            // 读不了时沿用已经知道的，下次再试。
            let _ = questions.catch_up();
        }
        reading
    });
    *watched = read.await.expect("读 Codex 记录");
    for session in workspaces
        .iter_mut()
        .flat_map(|workspace| &mut workspace.sessions)
    {
        session.question = watched
            .get(&session.surface_id)
            .is_some_and(OpenQuestions::any);
    }
}

impl<C: CmuxApi> SessionDirectory<C> {
    /// 创建目录。初始快照为不可用，等第一次刷新后才有内容。
    pub fn new(api: Arc<C>) -> Self {
        let (tx, _) = watch::channel(Arc::new(DirectorySnapshot::default()));
        Self {
            api,
            tx,
            refreshing: Mutex::new(HashMap::new()),
        }
    }

    /// 订阅快照变化。
    pub fn subscribe(&self) -> watch::Receiver<Arc<DirectorySnapshot>> {
        self.tx.subscribe()
    }

    /// 当前快照。
    pub fn snapshot(&self) -> Arc<DirectorySnapshot> {
        self.tx.borrow().clone()
    }

    /// 在当前快照里查找一个会话。
    pub fn find(&self, surface_id: &str) -> Option<SessionEntry> {
        self.snapshot()
            .workspaces
            .iter()
            .flat_map(|workspace| &workspace.sessions)
            .find(|session| session.surface_id == surface_id)
            .cloned()
    }

    /// 没有收到变化时的兜底刷新：和 [`Self::refresh_all`] 一样，只是会话清单可能是 cmux 缓存的。
    ///
    /// 每绕开一次缓存，cmux 就多存一份，到它下次更新缓存时才清掉，所以不能定时去绕。
    async fn sweep(&self) {
        let mut watched = self.refreshing.lock().await;
        self.read_everything(&mut watched).await;
    }

    /// 重新读取全部工作区和会话。cmux 不可用时把快照标为不可用。
    pub async fn refresh_all(&self) {
        let mut watched = self.refreshing.lock().await;
        self.refresh_all_locked(&mut watched).await;
    }

    async fn refresh_all_locked(&self, watched: &mut HashMap<String, OpenQuestions>) {
        self.api.expire_surfaces();
        self.read_everything(watched).await;
    }

    async fn read_everything(&self, watched: &mut HashMap<String, OpenQuestions>) {
        let mut workspaces = match self.read_all().await {
            Ok(workspaces) => workspaces,
            // 开着却不让读清单，除了被拒绝没有别的原因。
            Err(CmuxError::Refused | CmuxError::Rpc { .. }) => {
                return self.publish(CmuxLink::Refused, Vec::new());
            }
            Err(_) => return self.publish(CmuxLink::NotRunning, Vec::new()),
        };
        self.identify(watched, &mut workspaces).await;
        mark_questions(watched, &mut workspaces).await;
        self.publish(CmuxLink::Connected, workspaces);
    }

    /// 认出各个会话里跑的是哪种 agent，并找到各个 Codex 的记录。
    async fn identify(
        &self,
        watched: &mut HashMap<String, OpenQuestions>,
        workspaces: &mut [WorkspaceEntry],
    ) {
        let Ok(agents) = self.api.agents().await else {
            return self.keep_known_agents(workspaces);
        };
        match agents.kinds {
            Some(kinds) => {
                for session in workspaces.iter_mut().flat_map(|w| &mut w.sessions) {
                    session.agent = kinds.get(&session.surface_id).copied();
                }
            }
            None => self.keep_known_agents(workspaces),
        }
        // 退出了的，或另开了对话、换了记录文件的，不再看原来那份。
        watched.retain(|surface_id, questions| {
            agents.rollouts.get(surface_id).map(PathBuf::as_path) == Some(questions.path())
        });
        for (surface_id, path) in agents.rollouts {
            watched
                .entry(surface_id)
                .or_insert_with(|| OpenQuestions::new(path));
        }
    }

    /// 这次查不出类型，沿用已经知道的。
    fn keep_known_agents(&self, workspaces: &mut [WorkspaceEntry]) {
        for session in workspaces.iter_mut().flat_map(|w| &mut w.sessions) {
            session.agent = self.find(&session.surface_id).and_then(|known| known.agent);
        }
    }

    async fn read_all(&self) -> Result<Vec<WorkspaceEntry>, CmuxError> {
        let mut workspaces = Vec::new();
        for workspace in self.api.workspaces().await? {
            let mut sessions = Vec::new();
            let surfaces = match self.api.surfaces(&workspace.id).await {
                Ok(surfaces) => surfaces,
                // 列出工作区之后它被关闭了：跳过它，其余照常。
                Err(CmuxError::Rpc { .. }) => continue,
                Err(error) => return Err(error),
            };
            for surface in surfaces {
                if !surface.is_terminal {
                    continue;
                }
                let input = match self.api.input_state(&surface.id).await {
                    Ok(input) => input,
                    // 列表和读状态之间会话被关闭：跳过它，其余照常。
                    Err(CmuxError::Rpc { .. }) => continue,
                    Err(error) => return Err(error),
                };
                sessions.push(SessionEntry {
                    surface_id: surface.id,
                    workspace_id: workspace.id.clone(),
                    title: surface.title,
                    is_agent: input.agent,
                    agent: None,
                    state: SessionState::from_input(&input),
                    question: false,
                    blocks_typing: input.blocks_typing,
                });
            }
            workspaces.push(WorkspaceEntry {
                id: workspace.id,
                title: workspace.title,
                directory: workspace.directory,
                sessions,
            });
        }
        Ok(workspaces)
    }

    /// 只重新读取一个会话的输入状态。会话不在快照里或已关闭时，改为全量刷新。
    pub async fn refresh_surface(&self, surface_id: &str) {
        let mut watched = self.refreshing.lock().await;
        let Some(known) = self.find(surface_id) else {
            return self.refresh_all_locked(&mut watched).await;
        };
        let Ok(input) = self.api.input_state(surface_id).await else {
            return self.refresh_all_locked(&mut watched).await;
        };
        let mut workspaces = self.snapshot().workspaces.clone();
        for session in workspaces
            .iter_mut()
            .flat_map(|workspace| &mut workspace.sessions)
        {
            if session.surface_id == surface_id {
                session.is_agent = input.agent;
                session.state = SessionState::from_input(&input);
                session.blocks_typing = input.blocks_typing;
            }
        }
        // agent 启动或退出了，或者还没认出来是哪种。
        if input.agent != known.is_agent || (input.agent && known.agent.is_none()) {
            self.identify(&mut watched, &mut workspaces).await;
        }
        mark_questions(&mut watched, &mut workspaces).await;
        self.publish(CmuxLink::Connected, workspaces);
    }

    /// 看各个 Codex 会话有没有新的提问或回答。只读记录里新写的内容，可以频繁调用。
    pub async fn refresh_questions(&self) {
        let mut watched = self.refreshing.lock().await;
        let current = self.snapshot();
        if watched.is_empty() || !current.available() {
            return;
        }
        let mut workspaces = current.workspaces.clone();
        mark_questions(&mut watched, &mut workspaces).await;
        self.publish(CmuxLink::Connected, workspaces);
    }

    /// 内容有变化才发布，并把修订号加一。
    fn publish(&self, link: CmuxLink, workspaces: Vec<WorkspaceEntry>) {
        self.tx.send_if_modified(|current| {
            if current.link == link && current.workspaces == workspaces {
                return false;
            }
            *current = Arc::new(DirectorySnapshot {
                link,
                workspaces,
                revision: current.revision + 1,
            });
            true
        });
    }
}

/// 这个事件是否意味着工作区或会话的结构变了，需要全量刷新。
pub fn should_refresh_all(event_name: &str) -> bool {
    const NOT_STRUCTURAL: [&str; 5] = [
        "surface.input_sent",
        "surface.key_sent",
        "surface.focused",
        "pane.focused",
        "workspace.selected",
    ];
    let structural = ["workspace.", "surface.", "pane."]
        .iter()
        .any(|prefix| event_name.starts_with(prefix));
    structural && !NOT_STRUCTURAL.contains(&event_name)
}

/// 一个会话的最后一条事件之后，隔多久再补读一次它的状态。
///
/// 实测 cmux 的状态比事件晚到：事件到达的那一刻去读，读到的有时还是变化前的值，
/// 一百多毫秒后才更新。不补读的话要等到下一条事件或 15 秒一次的全量刷新。
const RECHECK_AFTER: Duration = Duration::from_millis(500);

/// 隔多久看一次 Codex 会话有没有新的提问或回答，cmux 对此没有通知。
const QUESTIONS_EVERY: Duration = Duration::from_secs(2);

/// 事件之后要补读一次的会话，和各自该补读的时刻。
#[derive(Default)]
struct Rechecks {
    due: HashMap<String, Instant>,
}

impl Rechecks {
    /// 记下 `surface_id` 在 `now` 收到一条事件。同一个会话接着又来事件时，补读往后推。
    fn note(&mut self, surface_id: &str, now: Instant) {
        self.due.insert(surface_id.to_owned(), now + RECHECK_AFTER);
    }

    /// 最早的一个补读时刻；没有要补读的会话时为空。
    fn next(&self) -> Option<Instant> {
        self.due.values().min().copied()
    }

    /// 取出到 `now` 为止该补读的会话。
    fn take_due(&mut self, now: Instant) -> Vec<String> {
        let mut ready: Vec<String> = self
            .due
            .iter()
            .filter(|(_, at)| **at <= now)
            .map(|(surface_id, _)| surface_id.clone())
            .collect();
        ready.sort();
        for surface_id in &ready {
            self.due.remove(surface_id);
        }
        ready
    }
}

/// 持续跟随 cmux 的事件流刷新目录，直到任务被取消。
///
/// 每条带会话的事件到达时立刻读一次那个会话，之后再补读一次(见 [`RECHECK_AFTER`])。
/// 连接断开后 2 秒重连；另外每 15 秒全量刷新一次，兜住没有事件通知的变化。
pub async fn run_event_loop<C: CmuxApi>(directory: Arc<SessionDirectory<C>>, socket_path: PathBuf) {
    let mut after_seq = None;
    loop {
        directory.refresh_all().await;
        if let Ok(mut stream) = EventStream::connect(&socket_path, after_seq, &[]).await {
            let mut tick = tokio::time::interval(Duration::from_secs(15));
            tick.tick().await;
            let mut questions = tokio::time::interval(QUESTIONS_EVERY);
            let mut rechecks = Rechecks::default();
            loop {
                let recheck_at = rechecks.next();
                tokio::select! {
                    frame = stream.next() => match frame {
                        Ok(EventFrame::Ack { gap: true, .. }) => directory.refresh_all().await,
                        Ok(EventFrame::Ack { .. } | EventFrame::Heartbeat) => {}
                        Ok(EventFrame::Event(event)) => {
                            after_seq = Some(event.seq);
                            if should_refresh_all(&event.name) {
                                directory.refresh_all().await;
                            } else if let Some(surface_id) = &event.surface_id {
                                directory.refresh_surface(surface_id).await;
                                rechecks.note(surface_id, Instant::now());
                            }
                        }
                        Err(_) => break,
                    },
                    _ = tick.tick() => directory.sweep().await,
                    _ = questions.tick() => directory.refresh_questions().await,
                    _ = tokio::time::sleep_until(recheck_at.unwrap_or_else(Instant::now)), if recheck_at.is_some() => {
                        for surface_id in rechecks.take_due(Instant::now()) {
                            directory.refresh_surface(&surface_id).await;
                        }
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use serde_json::json;

    use super::*;
    use crate::api::SocketCmux;
    use crate::rpc::RpcClient;
    use crate::testing::{FakeCmux, FakeCmuxServer, FakeReply, idle_agent};
    use crate::transcript::{Transcript, TranscriptFormat};

    fn agent(lifecycle: Lifecycle, prompt: PromptState) -> InputState {
        InputState {
            agent: true,
            lifecycle,
            prompt,
            blocks_typing: prompt != PromptState::Empty,
        }
    }

    fn plain_terminal() -> InputState {
        InputState {
            agent: false,
            lifecycle: Lifecycle::Unknown,
            prompt: PromptState::Unknown,
            blocks_typing: false,
        }
    }

    fn setup() -> (Arc<FakeCmux>, SessionDirectory<FakeCmux>) {
        let fake = Arc::new(FakeCmux::new());
        fake.add_workspace("W1", "接口限流改造");
        fake.add_workspace("W2", "日志排查");
        fake.add_session("W1", "S1", "Claude Code", idle_agent());
        fake.set_agent("S1", AgentKind::ClaudeCode);
        fake.add_other_surface("W1", "B1", "网页");
        fake.add_session("W2", "S3", "终端", plain_terminal());
        let directory = SessionDirectory::new(fake.clone());
        (fake, directory)
    }

    /// “没有运行”和“没有允许连接”要分开说，用户要做的事不一样；互相变化时也要通知界面。
    #[tokio::test]
    async fn a_cmux_that_refuses_us_is_told_apart_from_one_that_is_not_running() {
        let (fake, directory) = setup();
        let mut changes = directory.subscribe();
        fake.set_refusing(true);
        directory.refresh_all().await;
        assert_eq!(changes.borrow_and_update().link, CmuxLink::Refused);

        fake.set_running(false);
        directory.refresh_all().await;
        assert!(changes.has_changed().unwrap());
        assert_eq!(changes.borrow_and_update().link, CmuxLink::NotRunning);

        fake.set_running(true);
        fake.set_refusing(false);
        directory.refresh_all().await;
        assert!(directory.snapshot().available());
    }

    /// 列出工作区之后、读它的会话之前它被关闭了：其余工作区照常，不能当成 cmux 出了问题。
    #[tokio::test]
    async fn a_workspace_closed_while_being_read_leaves_the_others() {
        let server = FakeCmuxServer::start(|method, params| match method {
            "window.list" => FakeReply::Ok(json!({"windows": [{"id": "WIN"}]})),
            "workspace.list" => FakeReply::Ok(json!({"workspaces": [
                {"id": "W1", "title": "一", "index": 0}, {"id": "W2", "title": "二", "index": 1}
            ]})),
            "surface.list" if params["workspace_id"] == "W2" => {
                FakeReply::Ok(json!({"surfaces": []}))
            }
            _ => FakeReply::Err {
                code: "not_found".to_owned(),
                message: "Workspace not found".to_owned(),
            },
        });
        let api = SocketCmux::new(RpcClient::new(server.socket_path()));
        let directory = SessionDirectory::new(Arc::new(api));

        directory.refresh_all().await;

        let snapshot = directory.snapshot();
        assert!(snapshot.available());
        let titles: Vec<&str> = snapshot
            .workspaces
            .iter()
            .map(|w| w.title.as_str())
            .collect();
        assert_eq!(titles, ["二"]);
    }

    #[tokio::test]
    async fn a_session_tells_which_agent_it_runs() {
        let (_, directory) = setup();
        directory.refresh_all().await;

        assert_eq!(
            directory.find("S1").unwrap().agent,
            Some(AgentKind::ClaudeCode)
        );
        assert_eq!(directory.find("S3").unwrap().agent, None);
    }

    /// 在已经打开的终端里启动 agent，来的只有这个会话自己的事件。
    #[tokio::test]
    async fn an_agent_started_in_an_open_terminal_is_recognised_until_it_exits() {
        let (fake, directory) = setup();
        directory.refresh_all().await;

        fake.set_input_state("S3", idle_agent());
        directory.refresh_surface("S3").await;
        assert!(directory.find("S3").unwrap().is_agent);
        assert_eq!(directory.find("S3").unwrap().agent, None);

        // 状态先变，进程晚一点才认出来，下一次读到时补上。
        fake.set_agent("S3", AgentKind::Codex);
        directory.refresh_surface("S3").await;
        assert_eq!(directory.find("S3").unwrap().agent, Some(AgentKind::Codex));

        fake.set_input_state("S3", plain_terminal());
        fake.remove_agent("S3");
        directory.refresh_surface("S3").await;
        assert_eq!(directory.find("S3").unwrap().agent, None);
        assert!(!directory.find("S3").unwrap().runs_agent());
    }

    /// 恢复的 Codex 要到下一次发话才向 cmux 登记，在那之前 cmux 说这个终端里没有 agent。
    #[tokio::test]
    async fn a_resumed_agent_is_recognised_before_it_reports_to_cmux() {
        let (fake, directory) = setup();
        fake.set_agent("S3", AgentKind::Codex);

        directory.refresh_all().await;

        let session = directory.find("S3").unwrap();
        assert!(session.runs_agent());
        assert_eq!(session.agent, Some(AgentKind::Codex));
        // 每按一个键都会来读一次状态，不能每次都重读全部会话。
        for _ in 0..3 {
            directory.refresh_surface("S3").await;
        }
        assert_eq!(fake.expired_listings(), 1);
    }

    /// cmux 偶尔答不出类型，图标不能跟着闪。
    #[tokio::test]
    async fn a_failed_lookup_keeps_the_agents_already_known() {
        let (fake, directory) = setup();
        directory.refresh_all().await;

        fake.break_agents();
        directory.refresh_all().await;

        assert_eq!(
            directory.find("S1").unwrap().agent,
            Some(AgentKind::ClaudeCode)
        );
    }

    /// cmux 会缓存会话清单。结构可能变了才绕开它，定时刷新和会话自己的变化不绕。
    #[tokio::test]
    async fn only_a_possible_change_of_structure_bypasses_the_cached_list() {
        let (fake, directory) = setup();
        directory.refresh_all().await;
        assert_eq!(fake.expired_listings(), 1);

        directory.sweep().await;
        directory.refresh_surface("S1").await;
        assert_eq!(fake.expired_listings(), 1);

        // 新标签页的事件带着它自己的标识，不在快照里。
        fake.add_session("W2", "S4", "新标签页", plain_terminal());
        directory.refresh_surface("S4").await;
        assert_eq!(fake.expired_listings(), 2);
        assert!(directory.find("S4").is_some());
    }

    fn states(snapshot: &DirectorySnapshot) -> Vec<(String, SessionState)> {
        snapshot
            .workspaces
            .iter()
            .flat_map(|workspace| &workspace.sessions)
            .map(|session| (session.surface_id.clone(), session.state))
            .collect()
    }

    #[tokio::test]
    async fn snapshot_groups_terminal_sessions_by_workspace() {
        let (_fake, directory) = setup();

        directory.refresh_all().await;

        let snapshot = directory.snapshot();
        assert!(snapshot.available());
        assert_eq!(snapshot.revision, 1);
        assert_eq!(
            snapshot.workspaces,
            vec![
                WorkspaceEntry {
                    id: "W1".into(),
                    title: "接口限流改造".into(),
                    directory: String::new(),
                    sessions: vec![SessionEntry {
                        surface_id: "S1".into(),
                        workspace_id: "W1".into(),
                        title: "Claude Code".into(),
                        is_agent: true,
                        agent: Some(AgentKind::ClaudeCode),
                        state: SessionState::Idle,
                        question: false,
                        blocks_typing: false,
                    }],
                },
                WorkspaceEntry {
                    id: "W2".into(),
                    title: "日志排查".into(),
                    directory: String::new(),
                    sessions: vec![SessionEntry {
                        surface_id: "S3".into(),
                        workspace_id: "W2".into(),
                        title: "终端".into(),
                        is_agent: false,
                        agent: None,
                        state: SessionState::Unknown,
                        question: false,
                        blocks_typing: false,
                    }],
                },
            ]
        );
    }

    /// cmux 的“需要输入”标记在用户答复之后可能一直留着(它的文档写明只作参考)，
    /// 所以要看屏幕上是不是真有对话框，不能只看这个标记。
    #[tokio::test]
    async fn a_dialog_on_screen_means_waiting_and_a_leftover_needs_input_flag_does_not() {
        let (fake, directory) = setup();
        let cases = [
            (
                "S4",
                Lifecycle::NeedsInput,
                PromptState::Dialog,
                SessionState::WaitingForUser,
            ),
            (
                "S5",
                Lifecycle::Running,
                PromptState::Dialog,
                SessionState::WaitingForUser,
            ),
            // 对话框还开着，只是 cmux 一时认不出输入区的样子。
            (
                "S6",
                Lifecycle::NeedsInput,
                PromptState::Unknown,
                SessionState::WaitingForUser,
            ),
            // 已经答复：对话框没了，标记还留着。
            (
                "S7",
                Lifecycle::NeedsInput,
                PromptState::Empty,
                SessionState::Unknown,
            ),
            (
                "S8",
                Lifecycle::NeedsInput,
                PromptState::Draft,
                SessionState::Unknown,
            ),
            (
                "S9",
                Lifecycle::Running,
                PromptState::Empty,
                SessionState::Running,
            ),
        ];
        for (surface, lifecycle, prompt, _) in cases {
            fake.add_session("W1", surface, "Claude Code", agent(lifecycle, prompt));
        }

        directory.refresh_all().await;

        let states = states(&directory.snapshot());
        for (surface, lifecycle, prompt, expected) in cases {
            assert!(
                states.contains(&(surface.to_owned(), expected)),
                "{lifecycle:?} 加 {prompt:?} 应为 {expected:?}"
            );
        }
    }

    /// 实测：事件到达的那一刻去读，cmux 给的有时还是变化前的状态，要等一百多毫秒才更新。
    /// 所以每个会话在最后一条事件之后再补读一次。
    #[test]
    fn an_event_schedules_one_recheck_after_the_quiet_period() {
        let start = Instant::now();
        let mut rechecks = Rechecks::default();

        rechecks.note("S1", start);

        assert_eq!(rechecks.next(), Some(start + RECHECK_AFTER));
        assert!(
            rechecks
                .take_due(start + RECHECK_AFTER - Duration::from_millis(1))
                .is_empty()
        );
        assert_eq!(
            rechecks.take_due(start + RECHECK_AFTER),
            vec!["S1".to_owned()]
        );
        assert!(rechecks.take_due(start + RECHECK_AFTER * 2).is_empty());
        assert_eq!(rechecks.next(), None);
    }

    #[test]
    fn more_events_for_the_same_session_push_its_recheck_back() {
        let start = Instant::now();
        let later = start + Duration::from_millis(200);
        let mut rechecks = Rechecks::default();

        rechecks.note("S1", start);
        rechecks.note("S2", start);
        rechecks.note("S1", later);

        assert_eq!(
            rechecks.take_due(start + RECHECK_AFTER),
            vec!["S2".to_owned()]
        );
        assert_eq!(rechecks.next(), Some(later + RECHECK_AFTER));
        assert_eq!(
            rechecks.take_due(later + RECHECK_AFTER),
            vec!["S1".to_owned()]
        );
    }

    #[tokio::test]
    async fn refresh_surface_updates_only_that_session_and_bumps_revision() {
        let (fake, directory) = setup();
        directory.refresh_all().await;
        fake.set_input_state("S1", agent(Lifecycle::NeedsInput, PromptState::Dialog));
        fake.set_input_state("S3", agent(Lifecycle::Running, PromptState::Empty));

        directory.refresh_surface("S1").await;

        let snapshot = directory.snapshot();
        assert_eq!(snapshot.revision, 2);
        assert_eq!(
            states(&snapshot),
            vec![
                ("S1".into(), SessionState::WaitingForUser),
                ("S3".into(), SessionState::Unknown)
            ]
        );
        assert!(directory.find("S1").unwrap().blocks_typing);
    }

    #[tokio::test]
    async fn unchanged_refresh_keeps_revision() {
        let (_fake, directory) = setup();
        directory.refresh_all().await;
        let mut updates = directory.subscribe();
        updates.borrow_and_update();

        directory.refresh_all().await;
        directory.refresh_surface("S1").await;

        assert_eq!(directory.snapshot().revision, 1);
        assert!(!updates.has_changed().unwrap());
    }

    #[tokio::test]
    async fn not_running_marks_unavailable_and_recovers() {
        let (fake, directory) = setup();
        directory.refresh_all().await;

        fake.set_running(false);
        directory.refresh_all().await;

        let stopped = directory.snapshot();
        assert_eq!(stopped.link, CmuxLink::NotRunning);
        assert!(stopped.workspaces.is_empty());
        assert_eq!(stopped.revision, 2);

        fake.set_running(true);
        directory.refresh_all().await;

        let back = directory.snapshot();
        assert!(back.available());
        assert_eq!(back.workspaces.len(), 2);
    }

    #[tokio::test]
    async fn refresh_surface_of_closed_session_drops_it() {
        let (fake, directory) = setup();
        directory.refresh_all().await;
        fake.remove_session("S1");

        directory.refresh_surface("S1").await;

        assert!(directory.find("S1").is_none());
        assert!(directory.find("S3").is_some());
    }

    #[tokio::test]
    async fn refresh_surface_of_unseen_session_picks_it_up() {
        let (fake, directory) = setup();
        directory.refresh_all().await;
        fake.add_session("W2", "S9", "新会话", idle_agent());

        directory.refresh_surface("S9").await;

        assert_eq!(directory.find("S9").unwrap().workspace_id, "W2");
    }

    #[test]
    fn should_refresh_all_matches_structure_events_only() {
        for name in [
            "workspace.created",
            "workspace.closed",
            "surface.created",
            "surface.closed",
            "pane.created",
        ] {
            assert!(should_refresh_all(name), "{name}");
        }
        for name in [
            "surface.input_sent",
            "surface.key_sent",
            "surface.focused",
            "pane.focused",
            "workspace.selected",
            "agent.hook.Stop",
            "feed.item.received",
            "notification.created",
        ] {
            assert!(!should_refresh_all(name), "{name}");
        }
    }

    #[tokio::test]
    async fn a_codex_question_is_noticed_without_any_signal_from_cmux() {
        let (fake, directory) = setup();
        let mut rollout = tempfile::NamedTempFile::new().unwrap();
        let path = rollout.path().to_owned();
        let mut write = |item: serde_json::Value| {
            let payload = json!({"type": "item_completed", "item": item});
            writeln!(
                rollout,
                "{}",
                json!({"type": "event_msg", "payload": payload})
            )
            .unwrap();
        };
        write(
            json!({"type": "UserMessage", "id": "1", "content": [{"type": "text", "text": "改一下导出"}]}),
        );
        fake.add_session(
            "W1",
            "S2",
            "Codex",
            agent(Lifecycle::Running, PromptState::Empty),
        );
        let transcript = Transcript {
            path,
            format: TranscriptFormat::Codex,
        };
        fake.set_transcript("S2", transcript);
        let seen = || {
            let session = directory.find("S2").unwrap();
            (
                session.state,
                session.question,
                directory.snapshot().revision,
            )
        };
        let question = json!({"type": "AgentMessage", "id": "call_1", "content": [], "questions": [{"title": "先改哪一边？"}]});

        directory.refresh_all().await;
        assert_eq!(seen(), (SessionState::Running, false, 1));
        directory.refresh_questions().await;
        assert_eq!(seen(), (SessionState::Running, false, 1));

        write(question.clone());
        directory.refresh_questions().await;
        assert_eq!(seen(), (SessionState::Running, true, 2));
        assert!(!directory.find("S1").unwrap().question);

        // 从手机回答以后只重读这一个会话。
        write(
            json!({"type": "UserMessage", "id": "2", "content": [{"type": "text", "text": "先改接口"}]}),
        );
        directory.refresh_surface("S2").await;
        assert_eq!(seen(), (SessionState::Running, false, 3));

        // 没回答就退出了 Codex。
        write(question);
        directory.refresh_all().await;
        assert_eq!(seen(), (SessionState::Running, true, 4));
        fake.remove_transcript("S2");
        directory.refresh_all().await;
        assert_eq!(seen(), (SessionState::Running, false, 5));
    }

    #[tokio::test]
    async fn looking_for_questions_does_not_bring_back_a_stopped_cmux() {
        let (fake, directory) = setup();
        let rollout = tempfile::NamedTempFile::new().unwrap();
        let transcript = Transcript {
            path: rollout.path().to_owned(),
            format: TranscriptFormat::Codex,
        };
        fake.set_transcript("S1", transcript);
        directory.refresh_all().await;
        fake.set_running(false);
        directory.refresh_all().await;

        directory.refresh_questions().await;

        assert!(!directory.snapshot().available());
    }
}
