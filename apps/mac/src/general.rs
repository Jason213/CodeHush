//! “通用”这一页：登录时自动打开，以及不让这台 Mac 休眠。

use nsh_core::{
    desktop::LaunchAtLoginError,
    element::desktop::{launch_at_login, set_launch_at_login},
    platform::Lifecycle,
    prelude::*,
};

use crate::{
    state,
    ui::{card, column, divider, failure_line, hint, label, row, toggle},
};

/// 系统接受了，但还要用户在系统设置里允许。
const NEEDS_APPROVAL: &str = "还差一步：请在“系统设置 › 通用 › 登录项与扩展”里允许轻码。";

/// 系统没有照办时写给用户看的原因。
fn refusal(error: &LaunchAtLoginError) -> String {
    match error {
        LaunchAtLoginError::System(error) => format!("系统没有接受：{error}"),
        _ => "现在的运行方式不能设置，请用安装好的轻码。".to_owned(),
    }
}

/// 整页内容。
pub(crate) fn page() -> impl IntoElement {
    let failure = signal(None::<String>);
    // 以系统的记录为准，不自己存：用户也会在系统设置里改。
    let at_login = signal(false);
    let read = move || {
        spawn(async move {
            let now = launch_at_login().await;
            at_login.set(now);
            // 用户去系统设置里允许以后回来，这句话就过时了。
            if now && failure.with_untracked(|shown| shown.as_deref() == Some(NEEDS_APPROVAL)) {
                failure.set(None);
            }
        });
    };
    effect(move || {
        if lifecycle() == Lifecycle::Active {
            read();
        }
    });
    let set_at_login = move || {
        let wanted = !at_login.get_untracked();
        failure.set(None);
        spawn(async move {
            if let Err(error) = set_launch_at_login(wanted).await {
                failure.set(Some(refusal(&error)));
            }
            let now = launch_at_login().await;
            at_login.set(now);
            if wanted && !now && failure.with_untracked(Option::is_none) {
                failure.set(Some(NEEDS_APPROVAL.to_owned()));
            }
        });
    };
    let keep_awake = || state::host().is_some_and(|host| host.settings.keep_awake);

    column()
        .child(
            card()
                .child(row(
                    label("登录时自动打开")
                        .child(hint("Mac 重启并登录以后，手机不用等你回来打开轻码。")),
                    toggle(
                        "toggle-login",
                        "登录时自动打开",
                        move || at_login.get(),
                        set_at_login,
                    ),
                ))
                .child(divider())
                .child(row(
                    label("不让这台 Mac 休眠").child(hint(
                        "休眠后手机会断开。屏幕照常关闭和锁定；用电池时更耗电，合上盖子仍会休眠。",
                    )),
                    toggle(
                        "toggle-awake",
                        "不让这台 Mac 休眠",
                        keep_awake,
                        move || {
                            let next = !untracked(keep_awake);
                            failure.set(state::set_keep_awake(next).err());
                        },
                    ),
                )),
        )
        .child(failure_line(failure))
}
