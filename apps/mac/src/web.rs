//! “网页版”这一页：开关、打不开时怎么办，以及给手机扫的网址二维码。

use ch_host::{WebProblem, WebState};
use nsh_base::theme;
use nsh_core::prelude::*;

use crate::{
    qr, state,
    ui::{
        Icon, card, code, column, failure_line, hint, label, primary_button, quiet_button, row,
        toggle,
    },
};

/// Tailscale 管理后台里开启 HTTPS 证书的页面。
const CERTIFICATES: &str = "https://login.tailscale.com/admin/dns";

fn web() -> Option<WebState> {
    state::host().and_then(|host| host.web)
}

fn address() -> Option<String> {
    match web() {
        Some(WebState::On(address)) => Some(address),
        _ => None,
    }
}

/// 这个构建有没有带上网页。没有带上时不显示这一页。
pub(crate) fn included() -> bool {
    web().is_some()
}

/// 打开了，但是现在用不了，要用户处理。
pub(crate) fn blocked() -> bool {
    matches!(web(), Some(WebState::Unavailable(_)))
}

/// 开关下面的一句话。
fn status(web: &WebState) -> &'static str {
    match web {
        WebState::Off | WebState::On(_) => {
            "不用安装应用，手机浏览器就能看会话和答复。手机和 Mac 都要连着 Tailscale。"
        }
        WebState::Starting => "正在打开…",
        WebState::Unavailable(WebProblem::NotInstalled) => {
            "还打不开：这台 Mac 上没有 Tailscale。请在 Mac 和手机上都装好，并登录同一个账号。"
        }
        WebState::Unavailable(WebProblem::NotConnected) => {
            "还打不开：Tailscale 没有连上。请打开它，登录并连接。"
        }
        WebState::Unavailable(WebProblem::NoHttps) => {
            "还打不开：Tailscale 没有开启 HTTPS 证书。请在管理后台的 DNS 页面里开启。开启后，这台 Mac 的主机名会出现在公开的证书记录里。"
        }
        WebState::Unavailable(WebProblem::PortTaken) => {
            "还打不开：Tailscale 的 8443 端口已经转发给别的服务。请先取消那一项。"
        }
        WebState::Unavailable(WebProblem::Failed) => "没能打开，稍后会自动再试。",
    }
}

/// 二维码、怎么用和网址。
fn entrance() -> impl IntoElement {
    let copied = signal(false);
    let picture = computed(|| address().and_then(|address| qr::data_uri(&address)));
    card().child(
        view()
            .flex_row()
            .p(px(14.0))
            .gap(px(18.0))
            .child(when(
                move || picture.with(Option::is_some),
                move || code(move || picture.get().unwrap_or_default(), "web-qr", 180.0),
            ))
            .child(
                view()
                    .flex_1()
                    .gap(px(8.0))
                    .child(hint("1. 用手机相机扫码，在浏览器里打开。"))
                    .child(hint("2. 把它添加到主屏幕，再从主屏幕打开。"))
                    .child(hint(
                        "3. 在这台 Mac 上点“手机”里的“配对手机…”，用网页扫新出现的二维码。",
                    ))
                    .child(view().flex_1())
                    .child(
                        text(|| address().unwrap_or_default())
                            .test_id("web-address")
                            .selectable(true)
                            .text_size(px(12.0))
                            .text_color(move || theme().muted_foreground),
                    )
                    .child(view().flex_row().child(quiet_button(
                        "copy-web-address",
                        Some(Icon::Copy),
                        move || {
                            if copied.get() {
                                "已复制"
                            } else {
                                "复制网址"
                            }
                            .to_owned()
                        },
                        move || {
                            let Some(address) = address() else { return };
                            spawn(async move {
                                if set_clipboard_text(address).await != ClipboardWrite::Failed {
                                    copied.set(true);
                                }
                            });
                        },
                    ))),
            ),
    )
}

/// 整页内容。
pub(crate) fn page() -> impl IntoElement {
    let failure = signal(None::<String>);
    let enabled = || state::host().is_some_and(|host| host.settings.web);
    let needs_https = || web() == Some(WebState::Unavailable(WebProblem::NoHttps));
    column()
        .child(
            card()
                .child(row(
                    label("打开网页版").child(
                        hint(|| web().as_ref().map_or("", status).to_owned()).test_id("web-status"),
                    ),
                    toggle("toggle-web", "打开网页版", enabled, move || {
                        let next = !state::host_untracked().is_some_and(|host| host.settings.web);
                        failure.set(state::set_web_enabled(next).err());
                    }),
                ))
                .child(when(needs_https, || {
                    view()
                        .px(px(14.0))
                        .pb(px(14.0))
                        .flex_row()
                        .child(primary_button(
                            "open-certificates",
                            Some(Icon::Link),
                            || "打开管理后台".to_owned(),
                            || drop(open_url(CERTIFICATES)),
                        ))
                })),
        )
        .child(failure_line(failure))
        .child(when(|| address().is_some(), entrance))
}
