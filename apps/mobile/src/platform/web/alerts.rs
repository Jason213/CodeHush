//! 网页版的锁屏提醒和更新提示。
//!
//! 网页收起来以后不再运行，提醒由 Mac 推送过来，网页外的一小段脚本(`web/sw.js`)负责显示。
//! 这里管登记推送地址、告诉 Mac 网页有没有显示着，以及 Mac 更新以后提示刷新。

use ch_channel::rt;
use ch_client::Link;
use ch_proto::{Request, Response, WebPushTarget};
use nsh_base::theme;
use nsh_core::prelude::*;
use tokio::sync::mpsc;
use wasm_bindgen::{
    JsValue,
    prelude::{Closure, wasm_bindgen},
};
use wasm_bindgen_futures::{JsFuture, js_sys::Promise};

use crate::{state, ui};

#[wasm_bindgen(inline_js = r#"
const supported = () => 'Notification' in window && 'PushManager' in window && !!navigator.serviceWorker;
export function permission() { return supported() ? Notification.permission : 'unsupported'; }
export function ask() { return Notification.requestPermission(); }
export async function subscribe(key) {
  await navigator.serviceWorker.register('sw.js');
  const registration = await navigator.serviceWorker.ready;
  const text = atob(key.replaceAll('-', '+').replaceAll('_', '/'));
  const wanted = Uint8Array.from(text, (char) => char.charCodeAt(0));
  let current = await registration.pushManager.getSubscription();
  // Mac 换过密钥的话，原来登记的收不到了。
  const used = current && new Uint8Array(current.options.applicationServerKey ?? []);
  if (current && (used.length !== wanted.length || used.some((byte, i) => byte !== wanted[i]))) {
    await current.unsubscribe();
    current = null;
  }
  current ??= await registration.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: wanted });
  const { endpoint, keys } = current.toJSON();
  return JSON.stringify({ endpoint, p256dh: keys.p256dh, auth: keys.auth });
}
export async function clear() {
  const registration = await navigator.serviceWorker?.getRegistration();
  for (const shown of await registration?.getNotifications() ?? []) shown.close();
}
export function visible() { return document.visibilityState === 'visible'; }
export function on_visible(tell) { document.addEventListener('visibilitychange', () => tell(visible())); }
const runtime = (page) => page.getElementById('nsh-app')?.textContent.match(/"wasm":"([^"]+)"/)?.[1];
export async function outdated() {
  const answer = await fetch('./', { cache: 'no-store' });
  if (!answer.ok) return false;
  const latest = runtime(new DOMParser().parseFromString(await answer.text(), 'text/html'));
  return !!latest && latest !== runtime(document);
}
export function reload() { location.reload(); }
export async function keep_assets() {
  // 图标是用到时才取的；断线的图标用到时已经连不上 Mac 了。先都取一遍，之后浏览器用存下的。
  const assets = JSON.parse(document.getElementById('nsh-app').textContent).assets;
  await Promise.allSettled(Object.values(assets).filter((path) => path.endsWith('.svg')).map((path) => fetch(path)));
}
"#)]
extern "C" {
    fn permission() -> String;
    fn ask() -> Promise;
    #[wasm_bindgen(catch)]
    async fn subscribe(key: &str) -> Result<JsValue, JsValue>;
    #[wasm_bindgen(catch)]
    async fn clear() -> Result<(), JsValue>;
    fn visible() -> bool;
    fn on_visible(tell: &Closure<dyn FnMut(bool)>);
    #[wasm_bindgen(catch)]
    async fn outdated() -> Result<JsValue, JsValue>;
    fn reload();
    #[wasm_bindgen(catch)]
    async fn keep_assets() -> Result<(), JsValue>;
}

/// 能不能提醒用户。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
enum Alerts {
    /// 还没有问过用户。
    Undecided,
    /// 用户允许了。
    Allowed,
    /// 用户拒绝过，只能去系统设置里打开。
    Refused,
    /// 浏览器不支持。iPhone 上没有从主屏幕打开时也是这样。
    #[default]
    Unsupported,
}

#[derive(Clone, Copy, PartialEq, Default)]
struct Notices {
    alerts: Alerts,
    /// 要求登记过几次：用户答复了授权框，或者点了“重试”。
    asked: u32,
    /// 推送地址有没有交给 Mac。还没有结果时为空。
    registered: Option<bool>,
    /// Mac 上的网页版更新了，这个页面还是旧的。
    outdated: bool,
}

fn notices() -> Signal<Notices> {
    global::<Notices>()
}

fn read_permission() {
    let alerts = match permission().as_str() {
        "granted" => Alerts::Allowed,
        "denied" => Alerts::Refused,
        "default" => Alerts::Undecided,
        _ => Alerts::Unsupported,
    };
    if notices().with_untracked(|notices| notices.alerts) != alerts {
        notices().update(|notices| notices.alerts = alerts);
    }
}

/// 连上 Mac，或允许提醒以后，把推送地址交给 Mac。每次连上都交一次：浏览器会换地址，Mac 也可能重新配过对。
async fn register() {
    if permission() != "granted" {
        return;
    }
    let registered = hand_over().await.is_some();
    notices().update(|notices| notices.registered = Some(registered));
}

/// 向浏览器要推送地址，交给 Mac。哪一步没有成功都返回空。
async fn hand_over() -> Option<()> {
    let Response::WebPushKey { key } = state::ask(Request::GetWebPushKey).await? else {
        return None;
    };
    let target = subscribe(&key).await.ok()?.as_string()?;
    let target = ch_proto::decode::<WebPushTarget>(target.as_bytes()).ok()?;
    let saved = state::ask(Request::SetWebPush { target }).await?;
    (saved == Response::Done).then_some(())
}

/// 开始跟着页面的动静。在应用根组件里调用一次。
pub(crate) fn follow() {
    read_permission();
    spawn(async { drop(keep_assets().await) });
    let (tell, mut shown) = mpsc::unbounded_channel();
    let on_change = Closure::new(move |visible: bool| {
        // 收起来以后页面随时会被系统停住，不等界面刷新，马上告诉 Mac。
        rt::spawn(state::ask(Request::WebVisible { visible }));
        let _ = tell.send(visible);
    });
    on_visible(&on_change);
    // 页面关掉之前一直要用。
    on_change.forget();

    let online = computed(|| state::link() == Link::Online);
    let check = || {
        spawn(async {
            if outdated().await.is_ok_and(|outdated| outdated.is_truthy()) {
                notices().update(|notices| notices.outdated = true);
            }
        });
    };
    effect(move || {
        if online.get() {
            check();
            spawn(async {
                state::ask(Request::WebVisible { visible: visible() }).await;
                register().await;
            });
        }
    });
    let asked = computed(|| notices().with(|notices| notices.asked));
    effect(move || {
        if asked.get() > 0 {
            spawn(async {
                register().await;
                // 没有权限时设的角标不显示，再设一次。
                if let Some(count) = state::waiting_count() {
                    set_badge(count);
                }
            });
        }
    });
    spawn(async move {
        while let Some(visible) = shown.recv().await {
            if visible {
                // 用户可能刚从系统设置里打开或关掉了提醒。
                let before = notices().with_untracked(|notices| notices.alerts);
                read_permission();
                let now = notices().with_untracked(|notices| notices.alerts);
                if now == Alerts::Allowed && before != now {
                    ask_to_register();
                }
                check();
                let _ = clear().await;
            }
        }
    });
}

/// 用户点了“开启”。浏览器要求授权框由点按直接触发，所以在这里就问，不能放到任务里。
fn enable() {
    let answer = JsFuture::from(ask());
    spawn(async move {
        let _ = answer.await;
        // 按钮随之消失，它名下的任务也跟着取消，所以登记交给 `follow` 去做。
        ask_to_register();
        read_permission();
    });
}

fn ask_to_register() {
    notices().update(|notices| {
        notices.asked += 1;
        notices.registered = None;
    });
}

/// 一行说明和右边的按钮。
fn notice(
    message: &'static str,
    action: &'static str,
    test_id: &'static str,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    view().pb_3().child(
        ui::card()
            .flex_row()
            .items_center()
            .gap_3()
            .px_4()
            .py_1()
            .child(
                view().flex_1().child(
                    text(message)
                        .text_size(px(15.0))
                        .line_height(px(21.0))
                        .text_color(move || theme().foreground),
                ),
            )
            .child(ui::text_button(action, ui::mint, on_press).test_id(test_id)),
    )
}

/// 会话列表最上面的提示：有更新时请用户刷新，还没问过时请用户开启提醒。
pub(crate) fn home_notices() -> impl IntoElement {
    view()
        .child(when(
            || notices().with(|notices| notices.outdated),
            || notice("Mac 上的轻码更新了", "刷新", "reload", reload),
        ))
        .child(when(
            || notices().with(|notices| notices.alerts == Alerts::Undecided),
            || notice("有会话等你确认时提醒你", "开启", "enable-alerts", enable),
        ))
}

/// 设置里的“提醒”。
pub(crate) fn alert_settings() -> impl IntoElement {
    let alerts = || notices().with(|notices| notices.alerts);
    let registered = || notices().with(|notices| notices.registered);
    let failed = move || alerts() == Alerts::Allowed && registered() == Some(false);
    view()
        .child(view().px_1().pt(px(20.0)).pb_2().child(ui::section("提醒")))
        .child(
            ui::card()
                .flex_row()
                .items_center()
                .gap_3()
                .px_4()
                .py_3()
                .child(
                    view()
                        .flex_1()
                        .gap_1()
                        .child(
                            text(move || {
                                match (alerts(), registered()) {
                                    (Alerts::Allowed, Some(true)) => "已开启提醒",
                                    (Alerts::Allowed, None) => "正在开启提醒…",
                                    _ => "未开启提醒",
                                }
                                .to_owned()
                            })
                            .test_id("alert-state")
                            .text_size(px(16.0))
                            .text_color(move || theme().foreground),
                        )
                        .child(ui::hint(move || {
                            match alerts() {
                                Alerts::Allowed if failed() => {
                                    "已经允许通知，但没能在 Mac 上登记，请重试。"
                                }
                                Alerts::Allowed | Alerts::Undecided => {
                                    "有会话等你确认时，在锁屏上提醒，并在图标上显示数量。"
                                }
                                Alerts::Refused => "请在系统设置的“通知”里允许轻码。",
                                Alerts::Unsupported => {
                                    "这个浏览器收不到提醒。在 iPhone 上要先添加到主屏幕，再从主屏幕打开。"
                                }
                            }
                            .to_owned()
                        })),
                )
                .child(when(
                    move || alerts() == Alerts::Undecided,
                    || ui::text_button("开启", ui::mint, enable).test_id("enable-alerts"),
                ))
                .child(when(failed, || {
                    ui::text_button("重试", ui::mint, ask_to_register).test_id("retry-alerts")
                })),
        )
}
