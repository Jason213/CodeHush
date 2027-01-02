//! 把 `ch-client` 的会话状态变成界面信号，并提供界面要用的读写函数。

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use ch_channel::rt;
use ch_client::{
    Link, Mic, MicState, PhoneSession, PhoneState, PhoneStore, Preferences, Preset, Via,
    viewing::{self, Waiting, unsent},
};
use ch_proto::{MicKey, Request, Response, Session, Snapshot};
use nsh_core::prelude::*;

use crate::platform;

type Phone = Arc<PhoneSession<platform::Dialer>>;

/// 进程里唯一的会话。连接任务跑在下面的运行时里，界面线程只拿它发请求。
static SESSION: OnceLock<Phone> = OnceLock::new();

/// 本机存储，保存使用偏好时用。
static STORE: OnceLock<PhoneStore> = OnceLock::new();

/// 麦克风的状态机，会话就绪后创建。
static MIC: OnceLock<Mic> = OnceLock::new();

#[derive(Clone, PartialEq)]
struct Ui {
    phone: PhoneState,
    /// 无法启动的原因，出现时界面只显示它。
    fatal: Option<String>,
    /// 使用偏好：后台接收(只有 Android 用得到)和上次所在的模式。
    preferences: Preferences,
    /// 要显示使用引导。本机的记录读出来之前不知道看没看过，先不显示，避免看过的人每次打开都闪一下。
    guide: bool,
}

/// 麦克风的状态单独放一个信号：说话时电平每秒变十次，不该带着会话列表一起重算。
#[derive(Clone, PartialEq, Default)]
struct MicUi(MicState);

fn mic_ui() -> Signal<MicUi> {
    global::<MicUi>()
}

impl Default for Ui {
    fn default() -> Self {
        // 启动的一瞬间还不知道是否配对过，先当作正在连接，避免配对页闪一下。
        Self {
            phone: PhoneState {
                link: Link::Connecting,
                via: None,
                mac_name: None,
                snapshot: None,
            },
            fatal: None,
            preferences: Preferences::default(),
            guide: false,
        }
    }
}

fn ui() -> Signal<Ui> {
    global::<Ui>()
}

/// 一个会话的输入框里留着的内容。返回列表再进来时接着用同一份，所以不归会话页所有；
/// 只在内存里，不写到手机上。
#[derive(Clone, Copy)]
pub(crate) struct Kept {
    /// 还没发出去的文字。
    pub(crate) draft: Signal<String>,
    /// `draft` 已经发出去，还在等 Mac 应答。
    pub(crate) sending: Signal<bool>,
    /// 上次发的文字只输入到了会话里，还没有提交，差一次回车。
    pub(crate) unsubmitted: Signal<bool>,
}

/// 各会话留着的内容，按会话标识。
#[derive(Clone, Default)]
struct Kepts(BTreeMap<String, Kept>);

/// 一个会话的输入框里留着的内容，第一次打开时是空的。
pub(crate) fn kept(surface_id: &str) -> Kept {
    let kepts = global::<Kepts>();
    if let Some(kept) = kepts.with_untracked(|kepts| kepts.0.get(surface_id).copied()) {
        return kept;
    }
    let made = Owner::detached().run(|| Kept {
        draft: signal(String::new()),
        sending: signal(false),
        unsubmitted: signal(false),
    });
    kepts.update(|kepts| {
        kepts.0.insert(surface_id.to_owned(), made);
    });
    made
}

/// 启动会话并把它的状态接到信号上。由根组件调用一次，重复调用无效。
pub(crate) fn start() {
    let ui = ui();
    let fail = move |message: &str| ui.update(|ui| ui.fatal = Some(message.to_owned()));
    let Some(store) = platform::store() else {
        return fail("无法打开应用的数据目录");
    };
    // 偏好读不出来时按默认值(不在后台接收、会话模式)处理。
    let preferences = store.load_preferences().unwrap_or_default();
    let _ = STORE.set(store.clone());
    // 根组件被重新创建时沿用已有的会话，不再起第二个连接任务。
    let existing = SESSION.get().cloned();
    let task = platform::run(async move {
        let session = match existing {
            Some(session) => session,
            None => PhoneSession::start(store, platform::Dialer, platform::device_name())?,
        };
        if !platform::WEB {
            // 麦克风的状态任务要在运行时里创建。
            MIC.get_or_init(|| Mic::start(session.clone(), crate::capture::capture()));
        }
        std::io::Result::Ok(session)
    });
    let Some(task) = task else {
        return fail("无法启动网络线程");
    };
    spawn(async move {
        ui.update(|ui| ui.preferences = preferences);
        let session = match task.await {
            Ok(Ok(session)) => session,
            _ => return fail("无法读取本机保存的配对信息"),
        };
        let session = SESSION.get_or_init(|| session).clone();
        // 和配对状态一起更新，引导最后一步才知道是去配对还是直接开始用。
        let phone = session.state().borrow().clone();
        ui.update(|ui| {
            ui.phone = phone;
            ui.guide = !platform::WEB && !ui.preferences.guided;
        });
        if let Some(mic) = MIC.get() {
            let mut states = mic.state();
            spawn(async move {
                loop {
                    let latest = MicUi(states.borrow_and_update().clone());
                    if mic_ui().with_untracked(|shown| *shown != latest) {
                        mic_ui().set(latest);
                    }
                    if states.changed().await.is_err() {
                        break;
                    }
                }
            });
        }
        let mut states = session.state();
        loop {
            let latest = states.borrow_and_update().clone();
            if ui.with_untracked(|ui| ui.phone != latest) {
                ui.update(|ui| ui.phone = latest);
            }
            if states.changed().await.is_err() {
                break;
            }
        }
    });
}

/// 无法启动的原因。
pub(crate) fn fatal() -> Option<String> {
    ui().with(|ui| ui.fatal.clone())
}

/// 连接状态。在绑定里调用会被跟踪，下同。
pub(crate) fn link() -> Link {
    ui().with(|ui| ui.phone.link)
}

/// 此刻是不是还没配对。只读一次，不跟踪。
pub(crate) fn unpaired() -> bool {
    ui().with_untracked(|ui| ui.phone.link == Link::Unpaired)
}

/// 已连接时走的是哪一种连接。
pub(crate) fn via() -> Option<Via> {
    ui().with(|ui| ui.phone.via)
}

/// 已配对的 Mac 的名称。
pub(crate) fn mac_name() -> Option<String> {
    ui().with(|ui| ui.phone.mac_name.clone())
}

/// 最近一份快照。
pub(crate) fn snapshot() -> Option<Arc<Snapshot>> {
    ui().with(|ui| ui.phone.snapshot.clone())
}

/// Mac 是否允许手机输入和答复。没有快照时按不允许处理。
pub(crate) fn input_allowed() -> bool {
    ui().with(|ui| {
        ui.phone
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.input_allowed)
    })
}

/// 等待确认的会话，带所属工作区的标题。
pub(crate) fn pending() -> Vec<(String, Session)> {
    snapshot().map_or_else(Vec::new, |snapshot| {
        snapshot
            .waiting()
            .map(|(workspace, session)| (workspace.title.clone(), session.clone()))
            .collect()
    })
}

/// 某个会话现在的标题和所在工作区的标题。会话不在清单里时为空。
pub(crate) fn titles(surface_id: &str) -> Option<(String, String)> {
    snapshot()?.workspaces.iter().find_map(|workspace| {
        let session = workspace
            .sessions
            .iter()
            .find(|session| session.surface_id == surface_id)?;
        Some((session.title.clone(), workspace.title.clone()))
    })
}

/// 某个会话此刻在等用户做什么；没在等时为空。
pub(crate) fn waiting(surface_id: &str) -> Option<Waiting> {
    ui().with(|ui| {
        let (_, session) = ui
            .phone
            .snapshot
            .as_ref()?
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
    ui().with(|ui| {
        ui.phone.snapshot.as_ref().is_some_and(|snapshot| {
            snapshot
                .workspaces
                .iter()
                .flat_map(|workspace| &workspace.sessions)
                .any(|session| session.surface_id == surface_id && session.is_agent)
        })
    })
}

/// 某个会话里跑的是不是会留对话记录的 agent。
pub(crate) fn keeps_record(surface_id: &str) -> bool {
    ui().with(|ui| {
        ui.phone.snapshot.as_ref().is_some_and(|snapshot| {
            snapshot
                .workspaces
                .iter()
                .flat_map(|workspace| &workspace.sessions)
                .any(|session| session.surface_id == surface_id && viewing::keeps_record(session))
        })
    })
}

/// 等待确认的会话数量，也是图标角标的数字。还没收到会话清单时为空。
pub(crate) fn waiting_count() -> Option<u32> {
    snapshot().map(|snapshot| snapshot.waiting().count() as u32)
}

/// 让 Mac 重新读一遍 cmux，返回最新的会话清单。没连上时先重连，每秒重试，超过时限返回空。
///
/// 清单有变化时 Mac 也会推送给界面，只是想更新界面的话不用处理返回值。
pub(crate) async fn fetch_sessions(limit: std::time::Duration) -> Option<Snapshot> {
    let session = SESSION.get().cloned()?;
    session.retry_now();
    let fetching = platform::run(async move {
        let fresh = async {
            loop {
                if let Ok(Response::Snapshot(snapshot)) =
                    session.request(Request::GetSnapshot).await
                {
                    return snapshot;
                }
                rt::sleep(std::time::Duration::from_secs(1)).await;
            }
        };
        rt::timeout(limit, fresh).await.ok()
    })?;
    fetching.await.ok().flatten()
}

/// 退到后台后是否继续接收待确认提醒。
#[cfg(target_os = "android")]
pub(crate) fn receive_in_background() -> bool {
    ui().with(|ui| ui.preferences.receive_in_background)
}

/// 切换“后台接收”并保存。保存失败时开关仍然生效，下次启动回到之前的值。
#[cfg(target_os = "android")]
pub(crate) fn toggle_receive_in_background() {
    let enabled = !ui().with_untracked(|ui| ui.preferences.receive_in_background);
    ui().update(|ui| ui.preferences.receive_in_background = enabled);
    save_preferences();
}

/// 把当前的使用偏好写回本机。写不进去时这次仍然生效，下次启动回到之前的值。
fn save_preferences() {
    if let Some(store) = STORE.get() {
        let _ = store.save_preferences(&ui().with_untracked(|ui| ui.preferences));
    }
}

/// 首页此刻是不是麦克风模式。
pub(crate) fn mic_mode() -> bool {
    !platform::WEB && ui().with(|ui| ui.preferences.mic_mode)
}

/// 切换首页的模式并记住，下次打开直接进入。
pub(crate) fn set_mic_mode(on: bool) {
    if ui().with_untracked(|ui| ui.preferences.mic_mode) != on {
        ui().update(|ui| ui.preferences.mic_mode = on);
        save_preferences();
    }
}

/// 对面的 Mac 端有没有麦克风功能。还没收到它的状态时为空。
pub(crate) fn mic_supported() -> Option<bool> {
    snapshot().map(|snapshot| snapshot.mic_supported)
}

/// 对面的 Mac 端能不能列出文件夹。旧版的不能，向它要也不会应答。
pub(crate) fn folders_supported() -> bool {
    snapshot().is_some_and(|snapshot| snapshot.folders_supported)
}

/// 现在能不能给会话改名、关闭会话：旧版的 Mac 端不认识这些请求，不会应答；关闭了手机输入时也不行。
pub(crate) fn can_manage() -> bool {
    snapshot().is_some_and(|snapshot| snapshot.manage_supported && snapshot.input_allowed)
}

/// 要不要显示使用引导：没看过，或者在配对页点了“查看使用说明”。
pub(crate) fn guide_pending() -> bool {
    ui().with(|ui| ui.guide)
}

/// 看完引导：记住选的用法，之后不再自动出现。
pub(crate) fn finish_guide(mic_mode: bool) {
    ui().update(|ui| {
        ui.guide = false;
        ui.preferences.guided = true;
        ui.preferences.mic_mode = mic_mode;
    });
    save_preferences();
}

/// 还没配对时重新看一遍引导。
pub(crate) fn reopen_guide() {
    ui().update(|ui| ui.guide = true);
}

/// 麦克风的状态。
pub(crate) fn mic() -> MicState {
    mic_ui().with(|shown| shown.0.clone())
}

/// 手指按下“按住说话”。
pub(crate) fn mic_press() {
    if let Some(mic) = MIC.get() {
        mic.press();
    }
}

/// 手指松开。
pub(crate) fn mic_release() {
    if let Some(mic) = MIC.get() {
        mic.release();
    }
}

/// 离开麦克风模式：立即停止采集，并释放 Mac 上的麦克风。
pub(crate) fn mic_leave() {
    if let Some(mic) = MIC.get() {
        mic.leave();
    }
}

/// 在按住说话和持续收音之间切换。
pub(crate) fn mic_set_continuous(on: bool) {
    if let Some(mic) = MIC.get() {
        mic.set_continuous(on);
    }
}

/// 持续收音时点“开始说话”或“停止说话”。
pub(crate) fn mic_toggle() {
    if let Some(mic) = MIC.get() {
        mic.toggle();
    }
}

/// 换声音处理的预设。
pub(crate) fn mic_set_preset(preset: Preset) {
    if let Some(mic) = MIC.get() {
        mic.set_preset(preset);
    }
}

/// 向 Mac 的焦点窗口发回车、换行或退格，结果交给 `done`；失败时给出可以直接显示的原因。
pub(crate) fn mic_key(key: MicKey, done: impl FnOnce(Result<(), String>) + 'static) {
    let Some(task) = MIC.get().and_then(|mic| platform::run(mic.key(key))) else {
        return done(Err("尚未就绪".to_owned()));
    };
    spawn(async move {
        done(task.await.unwrap_or_else(|_| Err("内部错误".to_owned())));
    });
}

/// 向 Mac 发出请求，结果回到界面线程交给 `done`。页面关闭后不再回调。
pub(crate) fn call(request: Request, done: impl FnOnce(Result<Response, String>) + 'static) {
    let task = SESSION
        .get()
        .cloned()
        .and_then(|session| platform::run(async move { session.request(request).await }));
    let Some(task) = task else {
        return done(Err("尚未就绪".to_owned()));
    };
    spawn(async move {
        done(match task.await {
            Ok(Ok(response)) => Ok(response),
            Ok(Err(error)) => Err(error.to_string()),
            Err(_) => Err("内部错误".to_owned()),
        });
    });
}

/// 把 `request` 发给一个会话，结果交给 `done`；有应答之前这个会话都算“发送中”。
/// `text` 是取自输入框的文字，送到以后从输入框里去掉，失败时保留；给上一段补提交时是空的，答复确认框时没有。
///
/// 等应答期间离开会话页也要收尾：不然再进来时已经发出去的文字还在输入框里，容易再发一遍；
/// 已经补过的回车也会再要一次。页面关闭以后只收尾，不再回调。
pub(crate) fn deliver(
    kept: Kept,
    request: Request,
    text: Option<String>,
    done: impl FnOnce(Result<Response, String>) + 'static,
) {
    kept.sending.set(true);
    let page = Owner::current();
    Owner::detached().run(|| {
        call(request, move |result| {
            kept.sending.set(false);
            if let (Ok(answer @ (Response::Done | Response::Typed)), Some(text)) = (&result, text) {
                kept.unsubmitted.set(*answer == Response::Typed);
                kept.draft.set(unsent(&kept.draft.get_untracked(), &text));
            }
            if page.is_live() {
                page.run(|| done(result));
            }
        });
    });
}

/// 向 Mac 发出请求并等应答；没有连上或出错时返回空。不依赖任何页面，页面关了也会发完。
#[cfg_attr(
    not(target_arch = "wasm32"),
    allow(dead_code, reason = "只有网页版要在后台发请求")
)]
pub(crate) async fn ask(request: Request) -> Option<Response> {
    let session = SESSION.get().cloned()?;
    session.request(request).await.ok()
}

/// 用配对文本配对，结果交给 `done`；失败时给出可以直接显示的原因。
/// 页面关闭就中止配对，原来的配对不变。
pub(crate) fn pair(text: String, done: impl FnOnce(Result<(), String>) + 'static) {
    let pairing = SESSION.get().cloned().and_then(|session| {
        platform::run_until_dropped(async move { session.pair(&text, "").await })
    });
    let Some(mut pairing) = pairing else {
        return done(Err("尚未就绪".to_owned()));
    };
    spawn(async move {
        let result = match pairing.join_next().await {
            Some(Ok(Ok(()))) => Ok(()),
            Some(Ok(Err(failure))) => Err(failure.to_string()),
            _ => Err("内部错误".to_owned()),
        };
        if result.is_ok() {
            // 没发出去的文字属于原来那台 Mac。
            global::<Kepts>().update(|kepts| kepts.0.clear());
        }
        done(result);
    });
}

/// 立即重试连接。
pub(crate) fn retry_now() {
    if let Some(session) = SESSION.get() {
        session.retry_now();
    }
}
