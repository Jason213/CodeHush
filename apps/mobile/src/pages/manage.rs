//! 管理一个会话：给它和它所在的工作区改名，或关闭它。

use ch_client::manage::{Managed, closing};
use ch_proto::Response;
use nsh_base::{alert_dialog, nav_page, theme};
use nsh_core::{element::NavPage, prelude::*};

use super::create::{field, group_title};
use crate::{nav, state, ui};

/// 没有成功时写给用户看的原因。
fn failure(result: Result<Response, String>) -> Option<String> {
    match result {
        Ok(Response::Done) => None,
        Ok(Response::Error { message, .. }) => Some(message),
        Ok(_) => Some("Mac 返回了无法识别的应答".to_owned()),
        Err(reason) => Some(reason),
    }
}

pub(crate) fn manage(surface_id: String) -> NavPage {
    let managed =
        untracked(state::snapshot).and_then(|snapshot| Managed::of(&snapshot, &surface_id));
    let (session, workspace) = managed
        .as_ref()
        .map(|managed| (managed.session.clone(), managed.workspace.clone()))
        .unwrap_or_default();
    let (session, workspace) = (signal(session), signal(workspace));
    // 还有几个请求没有应答。
    let pending = signal(0usize);
    let busy = move || pending.get() > 0;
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
        move || busy() || !state::can_manage() || changes().is_empty()
    };
    let save = move || {
        let requests = untracked(&changes);
        pending.set(requests.len());
        notice.set(None);
        // 一起发出去：分先后的话，用户一按保存就返回，后面的就不会再发了。
        for request in requests {
            state::call(request, move |result| {
                if let Some(failed) = failure(result) {
                    notice.set(Some(failed));
                }
                pending.update(|pending| *pending -= 1);
                if pending.get_untracked() == 0 && notice.with_untracked(Option::is_none) {
                    nav::pop();
                }
            });
        }
    };
    let close = move || {
        let asked = untracked(state::snapshot).and_then(|snapshot| closing(&snapshot, &surface_id));
        let Some(asked) = asked else {
            return notice.set(Some("会话已关闭或已移动".to_owned()));
        };
        let answer = alert_dialog()
            .title(asked.title)
            .description(asked.detail)
            .cancel("cancel", "取消")
            .destructive("close", "关闭会话")
            .show();
        let surface_id = surface_id.clone();
        spawn(async move {
            let answer = answer.await;
            if !answer.is_ok_and(|answer| answer.action.as_deref() == Some("close")) {
                return;
            }
            pending.set(1);
            notice.set(None);
            state::call(asked.request, move |result| {
                pending.set(0);
                match failure(result) {
                    None => nav::leave_session(&surface_id),
                    failed => notice.set(failed),
                }
            });
        });
    };

    nav_page()
        .title("管理会话")
        .header(ui::header("管理会话"))
        .header_style_with(ui::header_colors)
        .header_shadow_visible(false)
        .child(
            view()
                .flex_1()
                .bg(move || theme().background)
                .px_safe_area()
                .pb_keyboard()
                .child(
                    // 键盘开着时，点一下按钮就生效，不用先点一下收起键盘。
                    scroll()
                        .flex_1()
                        .keyboard_taps(KeyboardTaps::Handled)
                        .child(
                            view()
                                .px_4()
                                .pb_safe_area_plus(px(16.0))
                                .child(
                                    // 横屏时两个名称并排。
                                    view()
                                        .style_when(ui::landscape, |style| style.flex_row().gap_4())
                                        .child(
                                            view()
                                                .style_when(ui::landscape, |style| style.flex_1())
                                                .child(group_title("会话名称"))
                                                .child(field(
                                                    "session-name",
                                                    "cmux 自动取的名称",
                                                    session,
                                                    move |text: &str| {
                                                        session.set(text.to_owned());
                                                    },
                                                )),
                                        )
                                        .child(
                                            view()
                                                .style_when(ui::landscape, |style| style.flex_1())
                                                .child(group_title("工作区名称"))
                                                .child(field(
                                                    "workspace-name",
                                                    "cmux 自动取的名称",
                                                    workspace,
                                                    move |text: &str| {
                                                        workspace.set(text.to_owned())
                                                    },
                                                )),
                                        ),
                                )
                                .child(
                                    view()
                                        .px_1()
                                        .pt_2()
                                        .child(ui::hint("清空就用 cmux 自动取的名称。")),
                                )
                                .child(when(
                                    move || notice.with(Option::is_some) || !state::input_allowed(),
                                    move || {
                                        view().px_1().pt_3().child(
                                            text(move || {
                                                notice.get().unwrap_or_else(|| {
                                                    "Mac 已关闭手机输入".to_owned()
                                                })
                                            })
                                            .test_id("manage-failure")
                                            .text_size(px(13.0))
                                            .text_color(move || theme().destructive),
                                        )
                                    },
                                ))
                                .child(
                                    view()
                                        .pt_4()
                                        .child(ui::primary_button(None, "保存", unchanged, save)),
                                )
                                .child(
                                    ui::card().mt(px(28.0)).child(
                                        ui::text_button("关闭会话…", || theme().destructive, close)
                                            .test_id("close-session")
                                            .disabled(move || busy() || !state::can_manage())
                                            .disabled_style(|style| style.opacity(0.4))
                                            .items_center()
                                            .min_h(px(52.0)),
                                    ),
                                ),
                        ),
                ),
        )
}
