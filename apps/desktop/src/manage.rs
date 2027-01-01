//! 管理一个会话：改名的对话框、关闭前的确认，以及打开它们的菜单。

use ch_client::manage::{Managed, closing};
use ch_proto::Response;
use nsh_base::{alert_dialog, dialog, theme};
use nsh_core::{
    element::desktop::{MenuItem, popup_menu},
    prelude::*,
};

use crate::{
    Shell,
    state::{self, Selected},
    ui,
};

/// 没有成功时写给用户看的原因。
fn failure(result: Result<Response, String>) -> Option<String> {
    match result {
        Ok(Response::Done) => None,
        Ok(Response::Error { message, .. }) => Some(message),
        Ok(_) => Some("对方返回了无法识别的应答".to_owned()),
        Err(reason) => Some(reason),
    }
}

/// 在主窗口的内容名下做 `act`。窗口已经关掉时不做。
fn in_window(shell: Shell, act: impl FnOnce()) {
    if let Some(content) = shell.content.get().filter(|content| content.is_live()) {
        content.run(act);
    }
}

/// 在指针旁边弹出会话 `target` 的菜单。
pub(crate) fn menu(shell: Shell, target: Selected) {
    let renamed = target.clone();
    let allowed = untracked(state::can_manage);
    let items = vec![
        MenuItem::new("改名…")
            .disabled(!allowed)
            .on_select(move || shell.renaming.set(Some(renamed.clone()))),
        MenuItem::new("关闭会话…")
            .disabled(!allowed)
            .on_select(move || close(shell, target.clone())),
    ];
    in_window(shell, || drop(popup_menu(items)));
}

/// 问过用户以后关闭会话 `target`。
pub(crate) fn close(shell: Shell, target: Selected) {
    let asked = untracked(state::snapshot).and_then(|now| closing(&now, &target.surface_id));
    let Some(asked) = asked else { return };
    in_window(shell, move || {
        let answer = alert_dialog()
            .title(asked.title)
            .description(asked.detail)
            .cancel("cancel", "取消")
            .destructive("close", "关闭会话")
            .show();
        spawn(async move {
            let answer = answer.await;
            if !answer.is_ok_and(|answer| answer.action.as_deref() == Some("close")) {
                return;
            }
            state::call(asked.request, move |result| match failure(result) {
                None => state::leave_closed(&target.surface_id),
                Some(reason) => drop(
                    alert_dialog()
                        .title("没有关闭")
                        .description(reason)
                        .cancel("ok", "好")
                        .show(),
                ),
            });
        });
    });
}

/// 给会话 `target` 和它所在工作区改名的对话框。
pub(crate) fn rename(shell: Shell, target: Selected) -> impl IntoElement {
    let close = move || shell.renaming.set(None);
    let managed =
        untracked(state::snapshot).and_then(|snapshot| Managed::of(&snapshot, &target.surface_id));
    let (session, workspace) = managed
        .as_ref()
        .map(|managed| (managed.session.clone(), managed.workspace.clone()))
        .unwrap_or_default();
    let (session, workspace) = (signal(session), signal(workspace));
    // 还有几个请求没有应答。
    let pending = signal(0usize);
    let notice = signal(None::<String>);

    let changes = move || {
        let (session, workspace) = (session.get(), workspace.get());
        let managed = managed.as_ref();
        managed
            .map(|managed| managed.changes(&session, &workspace))
            .unwrap_or_default()
    };
    let unchanged = {
        let changes = changes.clone();
        move || pending.get() > 0 || !state::can_manage() || changes().is_empty()
    };
    let save = {
        let unchanged = unchanged.clone();
        move || {
            if untracked(&unchanged) {
                return;
            }
            let requests = untracked(&changes);
            pending.set(requests.len());
            notice.set(None);
            for request in requests {
                state::call(request, move |result| {
                    if let Some(failed) = failure(result) {
                        notice.set(Some(failed));
                    }
                    pending.update(|pending| *pending -= 1);
                    if pending.get_untracked() == 0 && notice.with_untracked(Option::is_none) {
                        close();
                    }
                });
            }
        }
    };
    let problem = move || state::input_refusal().or_else(|| notice.get());
    let (enter_session, enter_workspace) = (save.clone(), save.clone());
    let group = |title: &'static str| ui::hint(title).font_weight(FontWeight::SEMIBOLD);

    dialog()
        .label("改名")
        .on_cancel(close)
        .flex_1()
        .items_center()
        .justify_center()
        .bg(black().opacity(0.35))
        .child(
            view()
                .test_id("rename")
                .w(px(380.0))
                .gap(px(8.0))
                .p(px(20.0))
                .rounded(px(ui::RADIUS_CARD))
                .bg(move || theme().background)
                .child(
                    text("改名")
                        .text_size(px(16.0))
                        .line_height(px(22.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(move || theme().foreground),
                )
                .child(group("会话名称").mt(px(6.0)))
                .child(
                    ui::field("session-name", "cmux 自动取的名称", session)
                        .auto_focus(true)
                        .on_submit(move |_: &str| enter_session()),
                )
                .child(group("工作区名称").mt(px(6.0)))
                .child(
                    ui::field("workspace-name", "cmux 自动取的名称", workspace)
                        .on_submit(move |_: &str| enter_workspace()),
                )
                .child(ui::hint("清空就用 cmux 自动取的名称。"))
                .child(when(
                    move || problem().is_some(),
                    move || {
                        ui::problem(move || problem().unwrap_or_default()).test_id("rename-failure")
                    },
                ))
                .child(
                    view()
                        .flex_row()
                        .justify_end()
                        .gap(px(8.0))
                        .mt(px(8.0))
                        .child(ui::secondary_button("取消", close))
                        .child(ui::primary_button("保存", unchanged, save).test_id("rename-save")),
                ),
        )
}
