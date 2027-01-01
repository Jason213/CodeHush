//! iPhone 退到后台以后，系统偶尔给应用几十秒。趁这时连一次 Mac，把等待确认的数量更新到图标角标上。

use std::{
    ptr::NonNull,
    sync::{Arc, Mutex, MutexGuard, Once, PoisonError},
    time::Duration,
};

use block2::RcBlock;
use ch_client::Link;
use dispatch2::DispatchQueue;
use nsh_core::{platform::Lifecycle, prelude::*};
use nsh_platform_ios::{ApplicationEvent, on_application_event};
use objc2::{AllocAnyThread, MainThreadMarker, rc::Retained};
use objc2_background_tasks::{BGAppRefreshTaskRequest, BGTask, BGTaskScheduler};
use objc2_foundation::{NSString, ns_string};
use tokio::sync::mpsc;

use crate::state;

/// 连 Mac 最多花多久。系统给的时间不固定，通常三十秒左右，要留出更新角标的余地。
const LIMIT: Duration = Duration::from_secs(20);

/// 后台刷新的标识，和 `nsh.json` 里登记的一致。
fn identifier() -> &'static NSString {
    ns_string!("com.codehush.next.mobile.refresh")
}

/// 系统给的一次机会。丢掉它就是交还，所以不管停在哪一步，系统都会得到回话。
struct Chance {
    task: Arc<Task>,
    fetched: bool,
}

impl Drop for Chance {
    fn drop(&mut self) {
        self.task.finish(self.fetched);
        log::info!(target: "codehush", "refresh: finished fetched={}", self.fetched);
    }
}

/// 系统的任务对象。系统可能提前收回，应用也可能正好这时交还：谁先到算谁的，只回话一次。
struct Task(Mutex<Option<Retained<BGTask>>>);

// SAFETY: 任务对象只在锁里取出来用一次，用来回话；系统允许在任意线程回话。
unsafe impl Send for Task {}
// SAFETY: 同上。
unsafe impl Sync for Task {}

impl Task {
    fn finish(&self, fetched: bool) {
        let task = self.0.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(task) = task {
            // SAFETY: 每个任务只在这里回话，取走以后不会有第二次。
            unsafe { task.setTaskCompletedWithSuccess(fetched) };
        }
    }
}

/// 把机会交给根组件的通道。根组件还没有建好时为空。
fn inbox() -> MutexGuard<'static, Option<mpsc::UnboundedSender<Chance>>> {
    static INBOX: Mutex<Option<mpsc::UnboundedSender<Chance>>> = Mutex::new(None);
    INBOX.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 得到一次机会。
fn begin(task: Retained<BGTask>) {
    // 一次申请只换来一次机会，用掉以后接着申请下一次。
    request();
    let shared = Arc::new(Task(Mutex::new(Some(task.clone()))));
    let expired = Arc::clone(&shared);
    let expired = RcBlock::new(move || expired.finish(false));
    // SAFETY: 系统会复制这个块，回话以后由它自己清掉。
    unsafe { task.setExpirationHandler(Some(&expired)) };
    let chance = Chance {
        task: shared,
        fetched: false,
    };
    // 系统可能在没有界面的情况下唤醒应用，这时没有人接，机会当场交还。
    if let Some(inbox) = &*inbox() {
        let _ = inbox.send(chance);
    }
}

/// 申请下一次机会，还没兑现的旧申请会被替换。什么时候给由系统决定。
fn request() {
    // SAFETY: 标识已经在 `nsh.json` 里登记；没登记或系统不允许时只返回错误。
    let asked = unsafe {
        let next = BGAppRefreshTaskRequest::initWithIdentifier(
            BGAppRefreshTaskRequest::alloc(),
            identifier(),
        );
        BGTaskScheduler::sharedScheduler().submitTaskRequest_error(&next)
    };
    if let Err(error) = asked {
        log::warn!(target: "codehush", "refresh: request error={}", error.code());
    }
}

/// 在 `native_module` 入口调用，等应用启动时向系统登记。
pub(crate) fn install() {
    // 入口可能不止运行一次，也可能不在主线程上；登记只能有一次，并且只能在主线程上安排。
    static INSTALLED: Once = Once::new();
    if MainThreadMarker::new().is_some() {
        INSTALLED.call_once(|| {
            on_application_event(|event| {
                if let ApplicationEvent::Launched { .. } = event {
                    register();
                }
            });
        });
    }
}

/// 向系统登记。系统规定要在应用启动完成之前做。
fn register() {
    let launched = RcBlock::new(|task: NonNull<BGTask>| {
        // SAFETY: 系统给的任务对象在回调期间有效，这里留住它。
        if let Some(task) = unsafe { Retained::retain(task.as_ptr()) } {
            begin(task);
        }
    });
    // SAFETY: 这里正是应用启动的回调；系统会复制这个块。
    let registered = unsafe {
        BGTaskScheduler::sharedScheduler().registerForTaskWithIdentifier_usingQueue_launchHandler(
            identifier(),
            Some(DispatchQueue::main()),
            &launched,
        )
    };
    log::info!(target: "codehush", "refresh: registered={registered}");
}

/// 在应用根组件里调用一次：已配对的应用退到后台时申请机会，得到以后更新角标。
pub(crate) fn bind() {
    let paired = computed(|| state::link() != Link::Unpaired);
    effect(move || {
        if !paired.get() {
            // SAFETY: 没有申请过时什么也不做。
            unsafe {
                BGTaskScheduler::sharedScheduler().cancelTaskRequestWithIdentifier(identifier());
            }
        } else if lifecycle() == Lifecycle::Background {
            request();
        }
    });

    let (sender, mut chances) = mpsc::unbounded_channel::<Chance>();
    *inbox() = Some(sender);
    spawn(async move {
        while let Some(mut chance) = chances.recv().await {
            let Some(sessions) = state::fetch_sessions(LIMIT).await else {
                continue;
            };
            set_badge(sessions.waiting().count() as u32);
            // 一交还应用就可能被挂起。等系统答一句话，确保前面的角标已经送到。
            let _ = notification_permission().await;
            chance.fetched = true;
        }
    });
}
