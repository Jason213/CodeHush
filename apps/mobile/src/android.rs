//! Android 上要向系统要的东西：退到后台后保持连接、屏幕常亮、系统设置页、桌面角标。
//!
//! 都经 JNI 直接调用系统接口。随安装包带的 Java 类只有系统必须按类名创建的那几个，见 `android/`。

use std::sync::{Mutex, OnceLock, PoisonError};

use ch_client::Link;
use nsh::{
    jni::{
        JNIEnv,
        errors::Result,
        objects::{GlobalRef, JClass, JObject, JString, JValue},
    },
    proxy::{self, Proxy},
};
use nsh_core::{notifications::Notification, platform::Lifecycle, prelude::*};
use tokio::sync::watch;

use crate::{
    launcher::{self, Launcher},
    state,
};

/// 代替角标的那条通知。
const SUMMARY: &str = "codehush.pending";
/// nsh 发通知用的渠道。
const CHANNEL: &str = "com.longbridge.nsh.notifications";
/// 后台接收的常驻通知用的渠道。
const LINK_CHANNEL: &str = "codehush.receiving";

/// 后台接收的常驻通知在状态栏上的图标：应用图标的轮廓，由 `icon-notification.svg` 导出
/// (`rsvg-convert -w 96 -h 96`)。应用图标的单色那张四周留白多，放到状态栏上太小。
const NOTICE_ICON: &[u8] = include_bytes!("../icon-notification.png");

/// 在当前线程上做一组 JNI 调用。
///
/// # 错误
/// 返回失败的种类：Java 异常只给类名，不带正文，可以直接写进日志。
pub(crate) fn java<T>(
    calls: impl FnOnce(&mut JNIEnv<'_>) -> Result<T>,
) -> std::result::Result<T, String> {
    nsh::with_env(|env| {
        let done = calls(env);
        let thrown = env.exception_occurred()?;
        // 留着不管的话，nsh 会把异常连同正文写进日志。
        env.exception_clear()?;
        if thrown.is_null() {
            return Ok(done.map_err(|error| error.to_string()));
        }
        let kind = env.get_object_class(&thrown)?;
        let kind = env.call_method(kind, "getName", "()Ljava/lang/String;", &[])?;
        let kind = JString::from(kind.l()?);
        Ok(Err(env.get_string(&kind)?.into()))
    })
    .unwrap_or_else(|error| Err(error.to_string()))
}

/// 随安装包带的 Java 类。
///
/// 原生线程上直接按名字找，只找得到系统自带的类；应用的类要经应用自己的加载器，从主线程上取。
pub(crate) fn class<'a>(env: &mut JNIEnv<'a>, name: &str) -> Result<JClass<'a>> {
    static LOADER: OnceLock<GlobalRef> = OnceLock::new();
    let loader = match LOADER.get() {
        Some(loader) => loader,
        None => {
            let looper = "()Landroid/os/Looper;";
            let looper =
                env.call_static_method("android/os/Looper", "getMainLooper", looper, &[])?;
            let thread = env.call_method(looper.l()?, "getThread", "()Ljava/lang/Thread;", &[])?;
            let loader = "()Ljava/lang/ClassLoader;";
            let loader = env.call_method(thread.l()?, "getContextClassLoader", loader, &[])?;
            let loader = env.new_global_ref(loader.l()?)?;
            LOADER.get_or_init(|| loader)
        }
    };
    let name = env.new_string(name)?;
    let load = "(Ljava/lang/String;)Ljava/lang/Class;";
    let class = env.call_method(loader, "loadClass", load, &[JValue::Object(&name)])?;
    Ok(class.l()?.into())
}

/// 应用上下文。它不随界面销毁，退到后台也能用。
pub(crate) fn app<'a>(env: &mut JNIEnv<'a>) -> Result<JObject<'a>> {
    let permissions = class(env, "com.longbridge.nsh.Permissions")?;
    let signature = "()Landroid/content/Context;";
    env.call_static_method(permissions, "application", signature, &[])?
        .l()
}

/// 系统版本。
fn sdk(env: &mut JNIEnv<'_>) -> Result<i32> {
    env.get_static_field("android/os/Build$VERSION", "SDK_INT", "I")?
        .i()
}

/// 应用的包名。
fn package<'a>(env: &mut JNIEnv<'a>, app: &JObject<'_>) -> Result<JObject<'a>> {
    env.call_method(app, "getPackageName", "()Ljava/lang/String;", &[])?
        .l()
}

/// 从桌面打开应用的那个 `Intent`。
fn launch_intent<'a>(env: &mut JNIEnv<'a>, app: &JObject<'_>) -> Result<JObject<'a>> {
    let manager = "()Landroid/content/pm/PackageManager;";
    let manager = env
        .call_method(app, "getPackageManager", manager, &[])?
        .l()?;
    let package = package(env, app)?;
    let signature = "(Ljava/lang/String;)Landroid/content/Intent;";
    let arguments = [JValue::Object(&package)];
    env.call_method(manager, "getLaunchIntentForPackage", signature, &arguments)?
        .l()
}

/// 建一个安静的通知渠道：不出声，不弹出来。已经建过的不受影响。
fn quiet_channel(
    env: &mut JNIEnv<'_>,
    app: &JObject<'_>,
    id: &str,
    name: &str,
    badge: bool,
) -> Result<()> {
    /// `NotificationManager.IMPORTANCE_LOW`。
    const LOW: i32 = 2;
    let id = env.new_string(id)?;
    let name = env.new_string(name)?;
    let channel = env.new_object(
        "android/app/NotificationChannel",
        "(Ljava/lang/String;Ljava/lang/CharSequence;I)V",
        &[JValue::Object(&id), JValue::Object(&name), JValue::Int(LOW)],
    )?;
    env.call_method(
        &channel,
        "setShowBadge",
        "(Z)V",
        &[JValue::Bool(badge.into())],
    )?;
    let service = env.new_string("notification")?;
    let signature = "(Ljava/lang/String;)Ljava/lang/Object;";
    let manager = env.call_method(
        app,
        "getSystemService",
        signature,
        &[JValue::Object(&service)],
    )?;
    env.call_method(
        manager.l()?,
        "createNotificationChannel",
        "(Landroid/app/NotificationChannel;)V",
        &[JValue::Object(&channel)],
    )?;
    Ok(())
}

/// 已经配对并且打开了“后台接收”时，让应用退到后台也保持连接。在应用根组件里调用一次。
pub(crate) fn keep_link() {
    let wanted = computed(|| state::link() != Link::Unpaired && state::receive_in_background());
    effect(move || {
        let on = wanted.get();
        // 系统不允许在后台开始。已经开始的不受影响，没开始的等回到前台。
        if lifecycle() != Lifecycle::Active && on {
            return;
        }
        // 已经在运行时再开始一次，只是把常驻通知重新贴上：用户刚刚才允许通知的话，之前那一条没有显示出来。
        if let Err(kind) = java(|env| link_service(env, on)) {
            log::warn!(target: "codehush", "keep link on={on}: {kind}");
        }
    });
}

/// 开始或停止前台服务。连接在 Rust 里，服务只用来让系统不冻结应用。
fn link_service(env: &mut JNIEnv<'_>, on: bool) -> Result<()> {
    let app = app(env)?;
    let service = class(env, "com.codehush.next.mobile.LinkService")?;
    let intent = env.new_object(
        "android/content/Intent",
        "(Landroid/content/Context;Ljava/lang/Class;)V",
        &[JValue::Object(&app), JValue::Object(&service)],
    )?;
    if !on {
        let signature = "(Landroid/content/Intent;)Z";
        env.call_method(&app, "stopService", signature, &[JValue::Object(&intent)])?;
        return Ok(());
    }
    let notice = link_notice(env, &app)?;
    let name = env.new_string("notice")?;
    env.call_method(
        &intent,
        "putExtra",
        "(Ljava/lang/String;Landroid/os/Parcelable;)Landroid/content/Intent;",
        &[JValue::Object(&name), JValue::Object(&notice)],
    )?;
    let signature = "(Landroid/content/Intent;)Landroid/content/ComponentName;";
    let arguments = [JValue::Object(&intent)];
    env.call_method(&app, "startForegroundService", signature, &arguments)?;
    Ok(())
}

/// 后台接收时系统规定要有的常驻通知，点它打开应用。
fn link_notice<'a>(env: &mut JNIEnv<'a>, app: &JObject<'_>) -> Result<JObject<'a>> {
    /// `PendingIntent.FLAG_IMMUTABLE`。
    const IMMUTABLE: i32 = 1 << 26;
    /// `Notification.FOREGROUND_SERVICE_IMMEDIATE`。
    const IMMEDIATE: i32 = 1;

    // 桌面角标只数等待确认的会话，不算这一条。
    quiet_channel(env, app, LINK_CHANNEL, "后台接收", false)?;
    let channel = env.new_string(LINK_CHANNEL)?;
    let notice = env.new_object(
        "android/app/Notification$Builder",
        "(Landroid/content/Context;Ljava/lang/String;)V",
        &[JValue::Object(app), JValue::Object(&channel)],
    )?;
    let open = launch_intent(env, app)?;
    let open = env.call_static_method(
        "android/app/PendingIntent",
        "getActivity",
        "(Landroid/content/Context;ILandroid/content/Intent;I)Landroid/app/PendingIntent;",
        &[
            JValue::Object(app),
            JValue::Int(0),
            JValue::Object(&open),
            JValue::Int(IMMUTABLE),
        ],
    )?;
    let open = open.l()?;
    let title = env.new_string("正在后台接收待确认提醒")?;
    // 状态栏只取图标的轮廓，用应用图标会变成一个白块。
    let bytes = env.byte_array_from_slice(NOTICE_ICON)?;
    let icon = env.call_static_method(
        "android/graphics/drawable/Icon",
        "createWithData",
        "([BII)Landroid/graphics/drawable/Icon;",
        &[
            JValue::Object(&bytes),
            JValue::Int(0),
            JValue::Int(NOTICE_ICON.len() as i32),
        ],
    )?;

    let mut set = |name: &str, kind: &str, value: JValue<'_, '_>| {
        let signature = format!("({kind})Landroid/app/Notification$Builder;");
        env.call_method(&notice, name, signature, &[value])
            .map(drop)
    };
    set(
        "setSmallIcon",
        "Landroid/graphics/drawable/Icon;",
        icon.borrow(),
    )?;
    set(
        "setContentTitle",
        "Ljava/lang/CharSequence;",
        JValue::Object(&title),
    )?;
    set(
        "setContentIntent",
        "Landroid/app/PendingIntent;",
        JValue::Object(&open),
    )?;
    set("setOnlyAlertOnce", "Z", JValue::Bool(1))?;
    set("setShowWhen", "Z", JValue::Bool(0))?;
    set("setOngoing", "Z", JValue::Bool(1))?;
    if sdk(env)? >= 31 {
        // 新系统默认晚十秒才显示，用户会以为开关没有生效。
        let signature = "(I)Landroid/app/Notification$Builder;";
        let arguments = [JValue::Int(IMMEDIATE)];
        env.call_method(
            &notice,
            "setForegroundServiceBehavior",
            signature,
            &arguments,
        )?;
    }
    env.call_method(&notice, "build", "()Landroid/app/Notification;", &[])?
        .l()
}

/// 打开或关闭眼前这个界面的屏幕常亮。应用不在前台时没有界面可以设置，系统也不会让后台应用保持常亮。
pub(crate) fn keep_screen_on(on: bool) -> std::result::Result<(), String> {
    /// `WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON`。
    const KEEP_SCREEN_ON: i32 = 128;
    /// 最近一次设置。界面只能在主线程上改，轮到它之前要留着；又设了一次的话，前一次就不用做了。
    static LATEST: Mutex<Option<Proxy>> = Mutex::new(None);

    java(|env| {
        let permissions = class(env, "com.longbridge.nsh.Permissions")?;
        let signature = "()Landroid/app/Activity;";
        let front = env.call_static_method(permissions, "front", signature, &[])?;
        let front = front.l()?;
        if front.is_null() {
            return Ok(());
        }
        let front = env.new_global_ref(front)?;
        let page = front.clone();
        let task = proxy::implement(env, &["java.lang.Runnable"], move |env, _, _| {
            let window = env.call_method(&page, "getWindow", "()Landroid/view/Window;", &[])?;
            let method = if on { "addFlags" } else { "clearFlags" };
            env.call_method(window.l()?, method, "(I)V", &[JValue::Int(KEEP_SCREEN_ON)])?;
            Ok(None)
        })?;
        let arguments = [JValue::Object(task.as_obj())];
        env.call_method(
            &front,
            "runOnUiThread",
            "(Ljava/lang/Runnable;)V",
            &arguments,
        )?;
        *LATEST.lock().unwrap_or_else(PoisonError::into_inner) = Some(task);
        Ok(())
    })
}

/// 设置页可以直接打开的系统页面。
#[derive(Clone, Copy)]
pub(crate) enum SystemPage {
    /// 电池优化的应用列表。只带用户过去，不替应用申请豁免。
    Battery,
    /// 本应用的通知设置。vivo、OPPO 等系统的桌面角标默认关闭，只能由用户在这里打开。
    Notifications,
}

/// 打开一个系统页面，打不开时告诉用户。
pub(crate) fn open_system_page(page: SystemPage) {
    let opened = java(|env| {
        /// `Intent.FLAG_ACTIVITY_NEW_TASK`：不是从界面上打开的，要写明。
        const NEW_TASK: i32 = 1 << 28;

        let app = app(env)?;
        let action = env.new_string(match page {
            SystemPage::Battery => "android.settings.IGNORE_BATTERY_OPTIMIZATION_SETTINGS",
            SystemPage::Notifications => "android.settings.APP_NOTIFICATION_SETTINGS",
        })?;
        let arguments = [JValue::Object(&action)];
        let intent = env.new_object(
            "android/content/Intent",
            "(Ljava/lang/String;)V",
            &arguments,
        )?;
        if let SystemPage::Notifications = page {
            let name = env.new_string("android.provider.extra.APP_PACKAGE")?;
            let package = package(env, &app)?;
            env.call_method(
                &intent,
                "putExtra",
                "(Ljava/lang/String;Ljava/lang/String;)Landroid/content/Intent;",
                &[JValue::Object(&name), JValue::Object(&package)],
            )?;
        }
        let signature = "(I)Landroid/content/Intent;";
        env.call_method(&intent, "addFlags", signature, &[JValue::Int(NEW_TASK)])?;
        let signature = "(Landroid/content/Intent;)V";
        env.call_method(&app, "startActivity", signature, &[JValue::Object(&intent)])?;
        Ok(())
    });
    // 有的系统没有某一页，或不允许应用打开它。
    if let Err(kind) = opened {
        log::warn!(target: "codehush", "system page: {kind}");
        spawn(async {
            let _ = nsh_base::alert_dialog()
                .title("无法打开系统设置")
                .cancel("close", "关闭")
                .show()
                .await;
        });
    }
}

/// 让桌面角标一直跟着 `count`，它为空时保持原样。
pub(crate) fn follow_badge(count: impl Fn() -> Option<u32> + 'static) {
    let (wanted, mut changes) = watch::channel(None);
    effect(move || {
        let background = lifecycle() == Lifecycle::Background;
        wanted.send_replace(count().map(|count| (count, background)));
    });
    // 桌面要过一会儿才应答，所以一次只交一个数；等应答期间变了几次，只交最后一个。
    spawn(async move {
        let mut ways = launcher::ways(&maker());
        while changes.changed().await.is_ok() {
            let Some((count, background)) = *changes.borrow_and_update() else {
                continue;
            };
            while let [way, others @ ..] = ways {
                if blocking(move || put(way, count)).await.unwrap_or(false) {
                    break;
                }
                // 没有这个接口，这次运行里不再试它。
                ways = others;
            }
            if ways.is_empty() {
                notify(count, background).await;
            }
        }
    });
}

/// 系统厂商名，读不到时为空。
fn maker() -> String {
    java(|env| {
        let name =
            env.get_static_field("android/os/Build", "MANUFACTURER", "Ljava/lang/String;")?;
        Ok(env.get_string(&JString::from(name.l()?))?.into())
    })
    .unwrap_or_default()
}

/// 把数字交给桌面，返回它有没有这个接口。
fn put(way: &Launcher, count: u32) -> bool {
    match java(|env| ask_launcher(env, way, count)) {
        Ok(Some(result)) => {
            log::info!(target: "codehush", "badge {}: count={count} result={result}", way.address);
            true
        }
        Ok(None) => {
            log::info!(target: "codehush", "badge {}: no answer", way.address);
            !way.answers
        }
        Err(kind) => {
            log::info!(target: "codehush", "badge {}: {kind}", way.address);
            false
        }
    }
}

/// 调用一家桌面的接口，返回它给的结果码，没有应答时为空。
///
/// 结果码不算失败：用户可能自己关掉了角标，不该换一种方式绕过去。
fn ask_launcher(env: &mut JNIEnv<'_>, way: &Launcher, count: u32) -> Result<Option<i32>> {
    const PUT_TEXT: &str = "(Ljava/lang/String;Ljava/lang/String;)V";

    let app = app(env)?;
    let request = env.new_object("android/os/Bundle", "()V", &[])?;
    let key = env.new_string(way.count_key)?;
    let arguments = [JValue::Object(&key), JValue::Int(count as i32)];
    env.call_method(&request, "putInt", "(Ljava/lang/String;I)V", &arguments)?;
    let address = env.new_string(way.address)?;
    let signature = "(Ljava/lang/String;)Landroid/net/Uri;";
    let uri = env.call_static_method(
        "android/net/Uri",
        "parse",
        signature,
        &[JValue::Object(&address)],
    )?;
    let uri = uri.l()?;
    let method = env.new_string(way.method)?;
    let nothing = JObject::null();
    let signature = "()Landroid/content/ContentResolver;";
    let resolver = env
        .call_method(&app, "getContentResolver", signature, &[])?
        .l()?;

    let answer = if way.names_app {
        let page = launch_intent(env, &app)?;
        let signature = "()Landroid/content/ComponentName;";
        let page = env.call_method(page, "getComponent", signature, &[])?.l()?;
        for (key, getter) in [("package", "getPackageName"), ("class", "getClassName")] {
            let key = env.new_string(key)?;
            let value = env
                .call_method(&page, getter, "()Ljava/lang/String;", &[])?
                .l()?;
            let arguments = [JValue::Object(&key), JValue::Object(&value)];
            env.call_method(&request, "putString", PUT_TEXT, &arguments)?;
        }
        // vivo 只接受这一种客户端。它还有个好处：桌面进程退出时，系统不会连带结束本应用。
        let desktop = env.call_method(
            &resolver,
            "acquireUnstableContentProviderClient",
            "(Landroid/net/Uri;)Landroid/content/ContentProviderClient;",
            &[JValue::Object(&uri)],
        )?;
        let desktop = desktop.l()?;
        if desktop.is_null() {
            return Err(nsh::jni::errors::Error::NullPtr("launcher"));
        }
        let answer = env.call_method(
            &desktop,
            "call",
            "(Ljava/lang/String;Ljava/lang/String;Landroid/os/Bundle;)Landroid/os/Bundle;",
            &[
                JValue::Object(&method),
                JValue::Object(&nothing),
                JValue::Object(&request),
            ],
        );
        // 抛了异常也要关掉它；带着异常不能再调用 Java，先收起来，关完放回去。
        let thrown = env.exception_occurred()?;
        env.exception_clear()?;
        env.call_method(&desktop, "close", "()V", &[])?;
        if !thrown.is_null() {
            env.throw(thrown)?;
        }
        answer?
    } else {
        env.call_method(
            &resolver,
            "call",
            "(Landroid/net/Uri;Ljava/lang/String;Ljava/lang/String;Landroid/os/Bundle;)Landroid/os/Bundle;",
            &[
                JValue::Object(&uri),
                JValue::Object(&method),
                JValue::Object(&nothing),
                JValue::Object(&request),
            ],
        )?
    };
    let answer = answer.l()?;
    if answer.is_null() {
        return Ok(None);
    }
    let key = env.new_string("result")?;
    let arguments = [JValue::Object(&key), JValue::Int(-1)];
    let result = env.call_method(answer, "getInt", "(Ljava/lang/String;I)I", &arguments)?;
    Ok(Some(result.i()?))
}

/// 桌面没有接口时用一条安静的通知代替。许多桌面按通知里带的数字显示角标，没有通知就没有角标。
async fn notify(count: u32, background: bool) {
    // 回到应用里就看得到清单，通知可以收起来了。
    if count == 0 || !background {
        close_notification(SUMMARY);
        return;
    }
    // nsh 第一次发通知时会把渠道建成最响的一档，建好以后应用就调不低了，所以抢在它前面建。
    let quiet = java(|env| {
        let app = app(env)?;
        quiet_channel(env, &app, CHANNEL, "待确认提醒", true)
    });
    if let Err(kind) = quiet {
        log::warn!(target: "codehush", "notification channel: {kind}");
        return;
    }
    // 通知发出时带上这个数字。
    set_badge(count);
    let text = format!("有 {count} 个会话在等你确认");
    let shown = show_notification(Notification::new(SUMMARY, "轻码", text).silent(true)).await;
    log::info!(target: "codehush", "badge notification: count={count} shown={shown}");
}
