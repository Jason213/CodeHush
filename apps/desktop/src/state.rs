//! 把 `ch-client` 的连接状态变成界面信号，记住选中的会话，并提供界面要用的读写函数。

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use ch_client::{
    Link, NetDialer, PhoneSession, PhoneState, PhoneStore, Via, outgoing_text,
    viewing::{self, Waiting, unsent},
};
use ch_proto::{Request, Response, Session, Snapshot, Workspace};
use nsh_core::prelude::*;

type Remote = Arc<PhoneSession<NetDialer>>;

/// 进程里唯一的连接。连接任务跑在下面的运行时里，界面线程只拿它发请求。
static REMOTE: OnceLock<Remote> = OnceLock::new();

/// 网络任务用的运行时。
static RUNTIME: OnceLock<Option<tokio::runtime::Runtime>> = OnceLock::new();

fn runtime() -> Option<&'static tokio::runtime::Runtime> {
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("ch-net")
                .enable_all()
                .build()
                .ok()
        })
        .as_ref()
}

/// 离开一个会话以后还要记着的，再回来时接着用。
#[derive(Clone, Default)]
struct Kept {
    /// 还没发出去的文字。
    draft: String,
    /// `draft` 已经发出去，还在等应答。
    sending: bool,
    /// 上次发的文字只输入到了会话里，还没有提交，差一次回车。
    unsubmitted: bool,
    /// 请 agent 翻上去了几页：对方的画面还停在那里。
    pages_up: u32,
}

/// 各会话记着的内容，按会话标识。
#[derive(Clone, Default)]
struct Kepts(BTreeMap<String, Kept>);

fn kept<R>(surface_id: &str, read: impl FnOnce(&Kept) -> R) -> R {
    global::<Kepts>().with(|kepts| match kepts.0.get(surface_id) {
        Some(kept) => read(kept),
        None => read(&Kept::default()),
    })
}

fn keep(surface_id: &str, change: impl FnOnce(&mut Kept)) {
    global::<Kepts>().update(|kepts| change(kepts.0.entry(surface_id.to_owned()).or_default()));
}

/// 右边正在看的会话。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Selected {
    pub(crate) surface_id: String,
    pub(crate) workspace_id: String,
    /// 选中时的标题。刚新建的会话还不在清单里，先用它。
    pub(crate) title: String,
}

impl From<&Session> for Selected {
    fn from(session: &Session) -> Self {
        Self {
            surface_id: session.surface_id.clone(),
            workspace_id: session.workspace_id.clone(),
            title: session.title.clone(),
        }
    }
}

#[derive(Clone, PartialEq)]
struct Ui {
    /// 已经读到本机保存的配对信息。在这之前不知道该显示配对页还是会话列表。
    ready: bool,
    remote: PhoneState,
    /// 无法启动的原因，出现时界面只显示它。
    fatal: Option<String>,
    selected: Option<Selected>,
    /// 刚才看的会话在对方那里关掉了。
    closed: bool,
}

impl Default for Ui {
    fn default() -> Self {
        Self {
            ready: false,
            remote: PhoneState {
                link: Link::Connecting,
                via: None,
                mac_name: None,
                snapshot: None,
            },
            fatal: None,
            selected: None,
            closed: false,
        }
    }
}

fn ui() -> Signal<Ui> {
    global::<Ui>()
}

/// 这台 Mac 在系统设置里的“电脑名称”，对方的设备列表里显示它。取不到时用“Mac”。
fn computer_name() -> String {
    std::process::Command::new("/usr/sbin/scutil")
        .args(["--get", "ComputerName"])
        .output()
        .ok()
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Mac".to_owned())
}

/// 启动连接并把它的状态接到信号上。由根组件调用一次，重复调用无效。
pub(crate) fn start() {
    let ui = ui();
    let fail = move |message: &str| ui.update(|ui| ui.fatal = Some(message.to_owned()));
    // 联调和界面测试用环境变量指向一个临时数据目录，不动正式的配对。
    let dir = std::env::var_os("CH_DESKTOP_DATA_DIR")
        .map(PathBuf::from)
        .or_else(data_dir);
    let Some(dir) = dir else {
        return fail("无法打开应用的数据目录");
    };
    // 根组件被重新创建时沿用已有的连接，不再起第二个连接任务。
    let existing = REMOTE.get().cloned();
    let Some(runtime) = runtime() else {
        return fail("无法启动网络线程");
    };
    let task = runtime.spawn(async move {
        match existing {
            Some(remote) => Ok(remote),
            None => PhoneSession::start(PhoneStore::new(dir), NetDialer, &computer_name()),
        }
    });
    spawn(async move {
        let remote = match task.await {
            Ok(Ok(remote)) => remote,
            _ => return fail("无法读取本机保存的配对信息"),
        };
        let remote = REMOTE.get_or_init(|| remote).clone();
        let mut states = remote.state();
        loop {
            let latest = states.borrow_and_update().clone();
            if ui.with_untracked(|ui| !ui.ready || ui.remote != latest) {
                ui.update(|ui| (ui.ready, ui.remote) = (true, latest));
            }
            if states.changed().await.is_err() {
                break;
            }
        }
    });
}

/// 无法启动的原因。在绑定里调用会被跟踪，下同。
pub(crate) fn fatal() -> Option<String> {
    ui().with(|ui| ui.fatal.clone())
}

/// 知道该显示配对页还是会话列表了。
pub(crate) fn ready() -> bool {
    ui().with(|ui| ui.ready)
}

/// 连接状态。
pub(crate) fn link() -> Link {
    ui().with(|ui| ui.remote.link)
}

/// 已连接时走的是哪一种连接。
pub(crate) fn via() -> Option<Via> {
    ui().with(|ui| ui.remote.via)
}

/// 对方 Mac 的名称，还不知道时写“那台 Mac”。
pub(crate) fn mac_name() -> String {
    ui().with(|ui| ui.remote.mac_name.clone())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "那台 Mac".to_owned())
}

/// 最近一份会话清单。
pub(crate) fn snapshot() -> Option<Arc<Snapshot>> {
    ui().with(|ui| ui.remote.snapshot.clone())
}

/// 对方能不能列出文件夹。旧版的不能，向它要也不会应答。
pub(crate) fn folders_supported() -> bool {
    snapshot().is_some_and(|snapshot| snapshot.folders_supported)
}

/// 对方是否允许远程输入和答复。没有清单时按不允许处理。
pub(crate) fn input_allowed() -> bool {
    ui().with(|ui| {
        ui.remote
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.input_allowed)
    })
}

/// 现在能不能给会话改名、关闭会话：旧版的对方不认识这些请求，不会应答；关闭了远程输入时也不行。
pub(crate) fn can_manage() -> bool {
    input_allowed() && snapshot().is_some_and(|snapshot| snapshot.manage_supported)
}

/// 正在看的会话。
pub(crate) fn selected() -> Option<Selected> {
    ui().with(|ui| ui.selected.clone())
}

/// 正在看的是不是这个会话。
pub(crate) fn is_selected(surface_id: &str) -> bool {
    ui().with(|ui| {
        ui.selected
            .as_ref()
            .is_some_and(|selected| selected.surface_id == surface_id)
    })
}

/// 刚才看的会话是不是在对方那里关掉了。
pub(crate) fn just_closed() -> bool {
    ui().with(|ui| ui.closed)
}

/// 换到另一个会话。
pub(crate) fn select(selected: Selected) {
    ui().update(|ui| {
        ui.selected = Some(selected);
        ui.closed = false;
    });
}

/// 会话 `surface_id` 在对方那里关掉了：正在看它的话，不再显示它。
pub(crate) fn leave_closed(surface_id: &str) {
    if untracked(|| is_selected(surface_id)) {
        ui().update(|ui| {
            ui.selected = None;
            ui.closed = true;
        });
    }
}

/// 会话和它所在的工作区。不在清单里时为空。
fn place<'a>(snapshot: &'a Snapshot, surface_id: &str) -> Option<(&'a Workspace, &'a Session)> {
    snapshot.workspaces.iter().find_map(|workspace| {
        let mut sessions = workspace.sessions.iter();
        let session = sessions.find(|session| session.surface_id == surface_id)?;
        Some((workspace, session))
    })
}

/// 清单里的这个会话，以及它所在工作区的名称。
pub(crate) fn session(surface_id: &str) -> Option<(String, Session)> {
    let snapshot = snapshot()?;
    let (workspace, session) = place(&snapshot, surface_id)?;
    Some((workspace.title.clone(), session.clone()))
}

/// 某个会话此刻在等用户做什么；没在等时为空。
pub(crate) fn waiting(surface_id: &str) -> Option<Waiting> {
    ui().with(|ui| {
        let snapshot = ui.remote.snapshot.as_ref()?;
        let (_, session) = snapshot
            .waiting()
            .find(|(_, session)| session.surface_id == surface_id)?;
        Some(if session.question {
            Waiting::Answer
        } else {
            Waiting::Confirm
        })
    })
}

/// 某个会话里是不是在跑 agent。
pub(crate) fn is_agent(surface_id: &str) -> bool {
    session(surface_id).is_some_and(|(_, session)| session.is_agent)
}

/// 某个会话里跑的是不是会留对话记录的 agent。
pub(crate) fn keeps_record(surface_id: &str) -> bool {
    session(surface_id).is_some_and(|(_, session)| viewing::keeps_record(&session))
}

/// 一个会话里还没发出去的文字。
pub(crate) fn draft(surface_id: &str) -> String {
    kept(surface_id, |kept| kept.draft.clone())
}

/// 改写一个会话里还没发出去的文字。
pub(crate) fn write_draft(surface_id: &str, text: &str) {
    keep(surface_id, |kept| kept.draft = text.to_owned());
}

/// 一个会话的文字或对确认框的答复是不是已经发出去、还在等应答。
pub(crate) fn sending(surface_id: &str) -> bool {
    kept(surface_id, |kept| kept.sending)
}

/// 一个会话上次发的文字是不是只输入到了会话里，还没有提交。
pub(crate) fn unsubmitted(surface_id: &str) -> bool {
    kept(surface_id, |kept| kept.unsubmitted)
}

/// 一个会话请 agent 翻上去了几页。
pub(crate) fn pages_up(surface_id: &str) -> u32 {
    kept(surface_id, |kept| kept.pages_up)
}

/// 记下一个会话请 agent 翻上去了几页。
pub(crate) fn keep_pages_up(surface_id: &str, pages: u32) {
    keep(surface_id, |kept| kept.pages_up = pages);
}

/// 把一个会话里写好的文字发出去并提交，结果交给 `done`。上一段还没有提交时只提交它，后写的留着：
/// 空的文字由对方按一次回车，按之前会先看有没有确认框，不会把刚弹出来的答复了。
pub(crate) fn send_draft(
    selected: &Selected,
    done: impl FnOnce(Result<Response, String>) + 'static,
) {
    let surface_id = selected.surface_id.clone();
    let text = if untracked(|| unsubmitted(&surface_id)) {
        String::new()
    } else {
        outgoing_text(&untracked(|| draft(&surface_id)))
    };
    let request = Request::SendText {
        surface_id: surface_id.clone(),
        workspace_id: selected.workspace_id.clone(),
        text: text.clone(),
        submit: true,
    };
    deliver(surface_id, request, Some(text), done);
}

/// 把 `request` 发给一个会话，结果交给 `done`；有应答之前这个会话都算“发送中”。
/// `text` 是这次从输入框里发出去的文字，成功后从输入框里去掉，失败时保留；答复确认框时没有。
///
/// 等应答期间换到别的会话也要收尾：不然再回来时已经发出去的文字还留在输入框里，容易再发一遍。
/// 发起的那部分界面拆掉以后，只收尾，不再回调。
pub(crate) fn deliver(
    surface_id: String,
    request: Request,
    text: Option<String>,
    done: impl FnOnce(Result<Response, String>) + 'static,
) {
    keep(&surface_id, |kept| kept.sending = true);
    let page = Owner::current();
    Owner::detached().run(|| {
        call(request, move |result| {
            keep(&surface_id, |kept| {
                kept.sending = false;
                if let (Ok(answer @ (Response::Done | Response::Typed)), Some(text)) =
                    (&result, text)
                {
                    kept.unsubmitted = *answer == Response::Typed;
                    kept.draft = unsent(&kept.draft, &text);
                }
            });
            if page.is_live() {
                page.run(|| done(result));
            }
        });
    });
}

/// Dock 图标上的数字：几个会话在等用户。已经配对但还没收到清单时为空，表示先别动，
/// 清零再变回来，用户会以为处理完了。
pub(crate) fn badge() -> Option<u32> {
    if link() == Link::Unpaired {
        return Some(0);
    }
    snapshot().map(|snapshot| snapshot.waiting().count() as u32)
}

/// 从 `current` 往前或往后数的下一个会话，到头以后绕回另一头。没有会话时为空。
fn neighbour(sessions: &[Selected], current: Option<&str>, forward: bool) -> Option<Selected> {
    let count = sessions.len();
    let at = current.and_then(|id| sessions.iter().position(|one| one.surface_id == id));
    let next = match (at, forward) {
        (_, _) if count == 0 => return None,
        (Some(at), true) => (at + 1) % count,
        (Some(at), false) => (at + count - 1) % count,
        (None, true) => 0,
        (None, false) => count - 1,
    };
    sessions.get(next).cloned()
}

/// 换到清单里的上一个或下一个会话。`waiting` 为真时只在待确认的会话里找。
pub(crate) fn step(forward: bool, waiting: bool) {
    untracked(|| {
        let Some(snapshot) = snapshot() else { return };
        let sessions: Vec<Selected> = if waiting {
            let waiting = snapshot.waiting();
            waiting.map(|(_, session)| session.into()).collect()
        } else {
            let workspaces = snapshot.workspaces.iter();
            workspaces
                .flat_map(|workspace| &workspace.sessions)
                .map(Selected::from)
                .collect()
        };
        let current = selected().map(|selected| selected.surface_id);
        if let Some(next) = neighbour(&sessions, current.as_deref(), forward) {
            select(next);
        }
    });
}

/// 向对方发出请求，结果回到界面线程交给 `done`。发起请求的那部分界面拆掉以后不再回调。
pub(crate) fn call(request: Request, done: impl FnOnce(Result<Response, String>) + 'static) {
    let (Some(remote), Some(runtime)) = (REMOTE.get().cloned(), runtime()) else {
        return done(Err("尚未就绪".to_owned()));
    };
    let task = runtime.spawn(async move { remote.request(request).await });
    spawn(async move {
        done(match task.await {
            Ok(Ok(response)) => Ok(response),
            Ok(Err(error)) => Err(error.to_string()),
            Err(_) => Err("内部错误".to_owned()),
        });
    });
}

/// 让对方重新读一遍 cmux。清单有变化时会推送过来，这里不用等结果。没连上时立即重连。
pub(crate) fn refresh() {
    retry_now();
    call(Request::GetSnapshot, |_| {});
}

/// 用配对文本配对，结果交给 `done`；失败时给出可以直接显示的原因。
/// 发起配对的那部分界面拆掉就中止配对，原来的配对不变。
pub(crate) fn pair(text: String, done: impl FnOnce(Result<(), String>) + 'static) {
    let (Some(remote), Some(runtime)) = (REMOTE.get().cloned(), runtime()) else {
        return done(Err("尚未就绪".to_owned()));
    };
    // `JoinSet` 丢弃时会中止里面的任务；单独的任务丢弃后还会在后台跑完，把配对换掉。
    let mut pairing = tokio::task::JoinSet::new();
    pairing.spawn_on(
        async move { remote.pair(&text, "").await },
        runtime.handle(),
    );
    spawn(async move {
        let result = match pairing.join_next().await {
            Some(Ok(Ok(()))) => Ok(()),
            Some(Ok(Err(failure))) => Err(failure.to_string()),
            _ => Err("内部错误".to_owned()),
        };
        if result.is_ok() {
            // 之前看的会话和没发出去的文字属于原来那台 Mac。
            ui().update(|ui| (ui.selected, ui.closed) = (None, false));
            global::<Kepts>().update(|kepts| kepts.0.clear());
        }
        done(result);
    });
}

/// 对方没有允许输入时，给用户看的说明。
pub(crate) fn input_refusal() -> Option<String> {
    (!input_allowed()).then(|| {
        format!(
            "{} 没有允许远程输入，请在那边的轻码里打开“允许手机输入和答复”",
            mac_name()
        )
    })
}

/// 立即重试连接。
pub(crate) fn retry_now() {
    if let Some(remote) = REMOTE.get() {
        remote.retry_now();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str) -> Selected {
        Selected {
            surface_id: id.to_owned(),
            workspace_id: "W".to_owned(),
            title: id.to_owned(),
        }
    }

    #[test]
    fn stepping_through_the_sessions_wraps_around() {
        let sessions = [session("甲"), session("乙"), session("丙")];
        let next = |current, forward| {
            neighbour(&sessions, current, forward).map(|selected| selected.surface_id)
        };

        assert_eq!(next(Some("甲"), true).as_deref(), Some("乙"));
        assert_eq!(next(Some("丙"), true).as_deref(), Some("甲"));
        assert_eq!(next(Some("甲"), false).as_deref(), Some("丙"));
        // 还没有选中，或选中的已经不在清单里。
        assert_eq!(next(None, true).as_deref(), Some("甲"));
        assert_eq!(next(Some("丁"), false).as_deref(), Some("丙"));
        assert_eq!(neighbour(&[], Some("甲"), true), None);
    }
}
