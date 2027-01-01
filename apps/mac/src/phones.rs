//! “手机”这一页：已配对的手机、配对、手机能不能输入，以及手机怎样找到这台 Mac。

use ch_channel::DeviceId;
use ch_host::DeviceStatus;
use nsh_base::{alert_dialog, button, dialog, theme};
use nsh_core::prelude::*;

use crate::{
    qr, state,
    ui::{
        self, Icon, RADIUS_CONTROL, body, card, divider, failure_line, glyph, hint, label, mint,
        primary_button, quiet_button, row, status, toggle,
    },
};

/// 配对时显示什么。
#[derive(Clone, PartialEq, Default)]
pub(crate) enum Pairing {
    /// 不显示。
    #[default]
    Hidden,
    /// 没有任何可以连接的地址，手机无从连接。
    NoAddress,
    /// 显示一份配对文本和它的二维码。
    Ready {
        /// 生成时已经用掉的配对文本数。变多说明这份已经用掉，对话框随之关闭。
        used_before: u64,
        /// 配对文本。
        text: String,
        /// 二维码图片的地址；文本放不进二维码时为空。
        image: Option<String>,
    },
}

/// 生成一份新的配对文本，得到配对时该显示的内容。
pub(crate) fn begin_pairing() -> Pairing {
    match state::issue_pairing() {
        Some(text) => Pairing::Ready {
            used_before: state::host_untracked().map_or(0, |host| host.pairings),
            image: qr::data_uri(&text),
            text,
        },
        None => Pairing::NoAddress,
    }
}

/// 用掉的配对文本变成 `used` 份了：正显示的这份要是在其中，就收起它。
///
/// 不能看已配对的手机数量：同一台手机重新配对时数量不变，撤销别的手机时数量会变。
pub(crate) fn retire_used_pairing(pairing: Signal<Pairing>, used: u64) {
    let used = pairing.with_untracked(
        |pairing| matches!(pairing, Pairing::Ready { used_before, .. } if *used_before != used),
    );
    if used {
        pairing.set(Pairing::Hidden);
    }
}

/// Tailscale 分给这台 Mac 的地址都在 100.64.0.0/10 里。
fn is_tailscale(endpoint: &str) -> bool {
    endpoint
        .split(':')
        .next()
        .and_then(|ip| ip.parse::<std::net::Ipv4Addr>().ok())
        .is_some_and(|ip| ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1]))
}

/// 先确认再撤销。撤销后这台手机从列表里消失。
///
/// 由 `window` 等确认框的答复：确认框开着时，手机上线或离线会重建设备行，从菜单栏也能换到别的分类，
/// 归它们等的话，答复会随旧的内容丢掉。
fn confirm_revoke(
    window: Owner,
    device_id: DeviceId,
    name: String,
    failure: Signal<Option<String>>,
) {
    let answer = alert_dialog()
        .title(format!("撤销“{name}”的配对？"))
        .description("撤销后这台设备无法再连接，需要重新配对。")
        .cancel("cancel", "取消")
        .destructive("revoke", "撤销配对")
        .show();
    window.run(|| {
        spawn(async move {
            if answer
                .await
                .is_ok_and(|answer| answer.action.as_deref() == Some("revoke"))
            {
                failure.set(state::revoke(device_id).err());
            }
        });
    });
}

/// 已配对的手机，包括现在不在线的。
pub(crate) fn devices() -> Vec<DeviceStatus> {
    state::host().map(|host| host.devices).unwrap_or_default()
}

/// 一台已配对设备的图标。
///
/// 设备配对时只报了名称，按各端固定的写法区分：手机应用报“iPhone”或“Android 手机”，网页版的名称以“网页版”结尾
/// (都在 `apps/mobile/src/platform/` 的 `device_name`)，其余的是“轻码会话”，报的是那台电脑的名称。
fn device_icon(name: &str) -> Icon {
    match name {
        "iPhone" | "Android 手机" => Icon::Phone,
        name if name.ends_with("网页版") => Icon::Globe,
        _ => Icon::Laptop,
    }
}

/// 列表里的一台手机。内容变化时整行重建，所以行内不需要再绑定信号。
///
/// `window` 是窗口的内容，确认框开着时一直在。
fn device_row(
    window: Owner,
    device: DeviceStatus,
    last: bool,
    failure: Signal<Option<String>>,
) -> AnyElement {
    let DeviceStatus {
        device_id,
        name,
        online,
    } = device;
    let shown = name.clone();
    view()
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .px(px(14.0))
                .min_h(px(48.0))
                .child(glyph(device_icon(&name), 20.0, move || {
                    if online {
                        mint()
                    } else {
                        theme().muted_foreground
                    }
                }))
                .child(
                    view().flex_1().child(
                        body(shown)
                            .number_of_lines(1)
                            .font_weight(FontWeight::SEMIBOLD),
                    ),
                )
                .child(
                    text(if online { "在线" } else { "不在线" })
                        .test_id("device-state")
                        .text_size(px(13.0))
                        .text_color(move || {
                            if online {
                                mint()
                            } else {
                                theme().muted_foreground
                            }
                        }),
                )
                .child(
                    button()
                        .test_id(&format!("revoke-{device_id}"))
                        .on_press(move || confirm_revoke(window, device_id, name.clone(), failure))
                        .px(px(8.0))
                        .min_h(px(28.0))
                        .justify_center()
                        .rounded(px(8.0))
                        .hover(|style| style.bg(move || theme().accent))
                        .active(|style| style.opacity(0.6))
                        .child(
                            text("撤销")
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || theme().destructive),
                        ),
                ),
        )
        .child((!last).then(divider))
        .into_element()
}

/// 开始配对的按钮。没有配对过时在空白页的中间，配对过以后在这一页的右上角。
pub(crate) fn pair_button(pairing: Signal<Pairing>) -> impl IntoElement {
    primary_button(
        "start-pairing",
        Some(Icon::Link),
        || "配对手机…".to_owned(),
        move || pairing.set(begin_pairing()),
    )
}

/// 配对的对话框：左边二维码，右边怎么用。配对成功后自己关闭。
pub(crate) fn pairing_dialog(pairing: Signal<Pairing>) -> impl IntoElement {
    let copied = signal(false);
    let close = move || pairing.set(Pairing::Hidden);
    let current = move || match pairing.get() {
        Pairing::Ready { text, .. } => text,
        _ => String::new(),
    };
    let picture = move || match pairing.get() {
        Pairing::Ready {
            image: Some(image), ..
        } => image,
        _ => String::new(),
    };
    dialog()
        .label("用手机配对")
        .on_cancel(close)
        .flex_1()
        .items_center()
        .justify_center()
        .bg(black().opacity(0.35))
        .child(
            view()
                .w(px(560.0))
                .p(px(20.0))
                .gap(px(16.0))
                .rounded(px(16.0))
                .bg(move || theme().background)
                .child(
                    view()
                        .flex_row()
                        .gap(px(20.0))
                        .child(when(
                            move || !picture().is_empty(),
                            move || ui::code(picture, "pairing-qr", 216.0),
                        ))
                        .child(
                            view()
                                .flex_1()
                                .gap(px(8.0))
                                .child(
                                    text("用手机配对")
                                        .text_size(px(17.0))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(move || theme().foreground),
                                )
                                .child(hint(
                                    "在手机的轻码里点“扫码配对”，对准二维码。5 分钟内有效，只能用一次。",
                                ))
                                .child(hint(
                                    "手机和 Mac 要在同一个 Wi-Fi 下，或都连着 Tailscale。",
                                ))
                                .child(view().flex_1())
                                .child(hint("扫不了，或在“轻码会话”里配对，就把这段文本粘贴过去："))
                                .child(
                                    view()
                                        .px(px(10.0))
                                        .py(px(7.0))
                                        .rounded(px(RADIUS_CONTROL))
                                        .bg(move || theme().card)
                                        .child(
                                            text(current)
                                                .test_id("pairing-text")
                                                .selectable(true)
                                                .number_of_lines(1)
                                                .text_size(px(11.0))
                                                .line_height(px(15.0))
                                                .font_family("monospace")
                                                .text_color(move || theme().muted_foreground),
                                        ),
                                )
                                .child(
                                    view()
                                        .flex_row()
                                        .gap(px(8.0))
                                        .child(quiet_button(
                                            "copy-pairing",
                                            Some(Icon::Copy),
                                            move || {
                                                if copied.get() { "已复制" } else { "复制配对文本" }.to_owned()
                                            },
                                            move || {
                                                if let Pairing::Ready { text, .. } =
                                                    pairing.get_untracked()
                                                {
                                                    spawn(async move {
                                                        if set_clipboard_text(text).await
                                                            != ClipboardWrite::Failed
                                                        {
                                                            copied.set(true);
                                                        }
                                                    });
                                                }
                                            },
                                        ))
                                        .child(quiet_button(
                                            "renew-pairing",
                                            Some(Icon::Refresh),
                                            || "重新生成".to_owned(),
                                            move || {
                                                copied.set(false);
                                                pairing.set(begin_pairing());
                                            },
                                        )),
                                ),
                        ),
                )
                .child(view().flex_row().justify_end().child(primary_button(
                    "hide-pairing",
                    None,
                    || "完成".to_owned(),
                    close,
                ))),
        )
}

/// 还没有配对过手机：这一页的中间就是配对的入口。
fn nobody(pairing: Signal<Pairing>) -> impl IntoElement {
    card()
        .items_center()
        .px(px(20.0))
        .py(px(24.0))
        .gap(px(10.0))
        .child(glyph(Icon::Devices, 40.0, mint))
        .child(
            view()
                .items_center()
                .gap(px(3.0))
                .child(body("还没有配对的手机。").font_weight(FontWeight::SEMIBOLD))
                .child(hint(
                    "配对后，手机可以当麦克风用，也可以远程控制 cmux 会话。",
                )),
        )
        .child(view().pt(px(4.0)).child(pair_button(pairing)))
}

/// 已配对的手机，一台一行。
fn paired(window: Owner, failure: Signal<Option<String>>) -> impl IntoElement {
    card().child(each(
        || {
            let all = devices();
            let last = all.len().saturating_sub(1);
            all.into_iter()
                .enumerate()
                .map(|(index, device)| (device, index == last))
                .collect::<Vec<_>>()
        },
        |(device, last): &(DeviceStatus, bool)| {
            format!(
                "{}:{}:{}:{last}",
                device.device_id, device.name, device.online
            )
        },
        move |row, _| {
            let (device, last) = row.get_untracked();
            device_row(window, device, last, failure)
        },
    ))
}

/// 手机能不能输入和答复。
fn input_switch(failure: Signal<Option<String>>) -> impl IntoElement {
    let allowed = || state::host().is_some_and(|host| host.settings.input_allowed);
    card().child(row(
        label("允许手机输入和答复").child(
            hint(move || {
                SharedString::from(if allowed() {
                    "关闭后手机只能查看。"
                } else {
                    "已关闭，手机只能查看。"
                })
            })
            .test_id("input-state"),
        ),
        toggle(
            "toggle-input",
            "允许手机输入和答复",
            allowed,
            move || {
                let next = !state::host_untracked().is_some_and(|host| host.settings.input_allowed);
                failure.set(state::set_input_allowed(next).err());
            },
        ),
    ))
}

/// 手机现在能从哪里连上这台 Mac，以及它在手机上叫什么。
fn reach(failure: Signal<Option<String>>) -> impl IntoElement {
    // 手机能连到这台 Mac 的两种地址：同一个 Wi-Fi 里的，和 Tailscale 的。
    let reachable = |tailscale: bool| {
        state::host().is_some_and(|host| {
            host.lan
                .iter()
                .any(|endpoint| is_tailscale(endpoint) == tailscale)
        })
    };
    let wifi = move || reachable(false);
    let tailscale = move || reachable(true);
    let name = state::host_untracked()
        .map(|host| host.settings.mac_name)
        .unwrap_or_default();
    card()
        .child(row(
            label("手机怎么连上").child(when(
                move || !tailscale(),
                || hint("不在同一个 Wi-Fi 时，两边都要装 Tailscale 并登录同一个账号。"),
            )),
            view()
                .flex_row()
                .gap(px(14.0))
                .child(status("lan-state", wifi, move || {
                    if wifi() {
                        "同一个 Wi-Fi"
                    } else {
                        "没有连上网络"
                    }
                    .to_owned()
                }))
                .child(status("tailscale-state", tailscale, move || {
                    if tailscale() {
                        "Tailscale"
                    } else {
                        "Tailscale 未连接"
                    }
                    .to_owned()
                })),
        ))
        .child(divider())
        .child(ui::setting(
            "在手机上显示的名称",
            "这台 Mac 的名称",
            "mac-name",
            name,
            failure,
            |typed| {
                let typed = typed.trim();
                // 清空就等于不改：手机上总要有个名称。
                if typed.is_empty() {
                    return Ok(state::host_untracked()
                        .map(|host| host.settings.mac_name)
                        .unwrap_or_default());
                }
                state::save_mac_name(typed).map(|()| typed.to_owned())
            },
        ))
}

/// 整页内容。
///
/// `window` 和 `failure` 属于窗口：换到别的分类以后，撤销的结果仍要有地方处理和显示。
pub(crate) fn page(
    window: Owner,
    pairing: Signal<Pairing>,
    failure: Signal<Option<String>>,
) -> impl IntoElement {
    let empty = || devices().is_empty();
    ui::column()
        .child(when(
            move || pairing.get() == Pairing::NoAddress,
            || {
                ui::todo(
                    "no-address",
                    "这台 Mac 现在没有可以连接的地址",
                    "请先连上 Wi-Fi，或打开 Tailscale，再配对。",
                    None,
                )
            },
        ))
        .child(when(empty, move || nobody(pairing)).otherwise(move || paired(window, failure)))
        .child(input_switch(failure))
        .child(reach(failure))
        .child(failure_line(failure))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_addresses_in_the_tailscale_range_count_as_tailscale() {
        assert!(is_tailscale("100.64.0.1:5000"));
        assert!(is_tailscale("100.127.9.9:5000"));
        assert!(!is_tailscale("100.63.0.1:5000"));
        assert!(!is_tailscale("100.128.0.1:5000"));
        assert!(!is_tailscale("192.168.1.20:5000"));
        assert!(!is_tailscale("不是地址"));
    }

    #[test]
    fn paired_devices_get_the_icon_of_what_they_are() {
        assert!(device_icon("iPhone") == Icon::Phone);
        assert!(device_icon("Android 手机") == Icon::Phone);
        assert!(device_icon("iPhone 网页版") == Icon::Globe);
        assert!(device_icon("浏览器网页版") == Icon::Globe);
        assert!(device_icon("小五的 MacBook Pro") == Icon::Laptop);
    }
}
