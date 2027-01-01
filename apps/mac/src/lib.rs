//! 轻码的 Mac 菜单栏应用。逻辑都在 `ch-host`，这里只把状态变成信号并渲染界面。

mod general;
mod mic;
mod microphone;
mod panel;
mod phones;
mod qr;
mod sessions;
mod shortcut;
mod state;
mod ui;
mod web;

use ch_cmux::CmuxLink;
use ch_host::{DeviceStatus, MicHolder};
use ch_macos::power::KeepAwake;
use nsh_core::desktop::{QuitMode, TitleBarOptions, TitleBarStyle, WindowAttributes};
use nsh_core::element::ImageAsset;
use nsh_core::element::desktop::{
    MenuItem, Tray, current_window, open_window, quit, set_quit_mode, set_tray, tray, window,
};
use nsh_core::prelude::*;

use crate::{panel::Page, phones::Pairing};

#[native_module("ch/native")]
fn native(registry: &mut Registry) {
    registry.register::<App>();
    // 菜单栏图标。
    registry.assets(assets!());
}

/// 菜单栏图标的四种样子，都是手机轮廓加状态角标。
#[derive(Clone, Copy, Debug, PartialEq)]
enum TrayIcon {
    /// 手机在持续收音：角标是麦克风。
    Continuous,
    /// 手机在按住说话：角标是手。
    Hold,
    /// 有手机连着，没有在用麦克风：角标是对勾。
    Connected,
    /// 没有手机连着：角标是叉。
    Disconnected,
}

impl TrayIcon {
    fn asset(self) -> ImageAsset {
        match self {
            Self::Continuous => asset!("menubar-continuous.svg"),
            Self::Hold => asset!("menubar-hold.svg"),
            Self::Connected => asset!("menubar-connected.svg"),
            Self::Disconnected => asset!("menubar-disconnected.svg"),
        }
    }
}

/// 菜单栏该显示哪个图标：有手机在用麦克风时显示它的收音模式，否则显示有没有手机连着。
fn tray_icon(devices: &[DeviceStatus], holder: Option<MicHolder>) -> TrayIcon {
    match holder {
        Some(now) if now.continuous => TrayIcon::Continuous,
        Some(_) => TrayIcon::Hold,
        None if devices.iter().any(|device| device.online) => TrayIcon::Connected,
        None => TrayIcon::Disconnected,
    }
}

/// 主窗口的标识。
const MAIN: &str = "main";

/// 打开主窗口；已经开着时把它带到前面。
fn show(open: Signal<bool>) {
    if open.get_untracked() {
        open_window(window().id(MAIN));
    } else {
        open.set(true);
    }
}

/// 菜单栏里的菜单：状态、手机输入开关、说话快捷键和入口。
fn menu(open: Signal<bool>, page: Signal<Page>, pairing: Signal<Pairing>) -> Tray {
    let mut items = Vec::new();
    match state::host() {
        None => items.push(MenuItem::new("正在启动…").disabled(true)),
        Some(host) => {
            let online = host.devices.iter().filter(|device| device.online).count();
            let phones = match (host.devices.len(), online) {
                (0, _) => "未配对".to_owned(),
                (_, 0) => "不在线".to_owned(),
                (_, online) => format!("{online} 台在线"),
            };
            let mic = match host.mic_holder {
                Some(now) if now.continuous => "持续收音",
                Some(_) => "按住说话",
                None => "待命",
            };
            let cmux = match host.cmux {
                CmuxLink::Connected => "已连接",
                CmuxLink::Refused => "没有允许轻码连接",
                CmuxLink::NotRunning => "未运行",
            };
            let allowed = host.settings.input_allowed;
            let talk = host.settings.talk_shortcut;
            let mut shortcuts: Vec<MenuItem> = shortcut::choices(talk)
                .into_iter()
                .map(|value| {
                    MenuItem::new(shortcut::name(value))
                        .checked(value == talk)
                        .on_select(move || {
                            // 保存失败时选择仍已生效，只是下次启动会恢复原来的值。
                            let _ = state::set_talk_shortcut(value);
                        })
                })
                .collect();
            shortcuts.extend([
                MenuItem::separator(),
                MenuItem::new("录制其他按键…").on_select(move || {
                    pairing.set(Pairing::Hidden);
                    page.set(Page::Microphone);
                    show(open);
                }),
            ]);
            items.extend([
                MenuItem::new(format!("cmux：{cmux}")).disabled(true),
                MenuItem::new(format!("手机：{phones}")).disabled(true),
                MenuItem::new(format!("麦克风：{mic}")).disabled(true),
                MenuItem::separator(),
                MenuItem::new("允许手机输入和答复")
                    .checked(allowed)
                    .on_select(move || {
                        // 保存失败时开关仍已生效，主窗口里的开关会显示原因。
                        let _ = state::set_input_allowed(!allowed);
                    }),
                MenuItem::submenu(format!("说话快捷键：{}", shortcut::name(talk)), shortcuts),
            ]);
        }
    }
    items.extend([
        MenuItem::separator(),
        MenuItem::new("配对手机…").on_select(move || {
            page.set(Page::Phones);
            pairing.set(phones::begin_pairing());
            show(open);
        }),
        MenuItem::new("打开轻码…").on_select(move || show(open)),
        MenuItem::separator(),
        MenuItem::new("退出轻码").on_select(quit),
    ]);
    let (devices, holder) = state::host()
        .map(|host| (host.devices, host.mic_holder))
        .unwrap_or_default();
    tray()
        .icon(tray_icon(&devices, holder).asset())
        .tooltip("轻码")
        .menu(items)
}

/// 主窗口的外观：不要系统的标题栏，薄荷底色一直铺到窗口顶端；窗口按钮仍由系统画。
fn main_window_attributes() -> WindowAttributes {
    // 这两个类型不能在库外用结构体字面量构造，只能先取默认值再逐项设置。
    let mut title_bar = TitleBarOptions::default();
    title_bar.style = TitleBarStyle::Hidden;
    title_bar.height = Some(px(panel::HEADER));
    let mut attributes = WindowAttributes::default();
    attributes.title_bar = Some(title_bar);
    attributes.min_size = Some(Some(size(px(660.0), px(440.0))));
    attributes
}

/// 应用的根：菜单栏里的一项，加一个按需打开的主窗口。
#[component]
pub fn App() -> impl IntoElement {
    let open = signal(false);
    let page = signal(Page::Phones);
    let pairing = signal(Pairing::Hidden);
    let mut launched = false;
    let mut awake = None;
    state::start(move |host| {
        if host.settings.keep_awake != awake.is_some() {
            let keep = host.settings.keep_awake;
            awake = keep.then(|| KeepAwake::start(c"CodeHush")).flatten();
        }
        // 还没有配对过手机时直接打开窗口，否则第一次启动看不出应用已经在运行。
        if !launched && host.devices.is_empty() {
            open.set(true);
        }
        launched = true;
        phones::retire_used_pairing(pairing, host.pairings);
    });
    // 关掉窗口后应用继续留在菜单栏里。
    set_quit_mode(QuitMode::Explicit);
    effect(move || set_tray(menu(open, page, pairing)));
    view().child(
        window()
            .id(MAIN)
            .title("轻码")
            .default_size(size(px(740.0), px(520.0)))
            .attributes(main_window_attributes())
            .open(move || open.get())
            .on_open_change(move |change| open.set(change.open))
            .content(move || {
                // 菜单栏应用没有 Dock 图标，窗口打开时自己来到最前，否则会被别的窗口挡住。
                current_window().focus();
                panel::panel(page, pairing)
            }),
    )
}

#[cfg(test)]
mod tests {
    use ch_channel::DeviceId;

    use super::*;

    fn phone(online: bool) -> DeviceStatus {
        DeviceStatus {
            device_id: DeviceId::random(),
            name: "手机".to_owned(),
            online,
        }
    }

    #[test]
    fn no_paired_phone_shows_the_disconnected_icon() {
        assert_eq!(tray_icon(&[], None), TrayIcon::Disconnected);
    }

    #[test]
    fn paired_phones_that_are_all_offline_show_the_disconnected_icon() {
        assert_eq!(
            tray_icon(&[phone(false), phone(false)], None),
            TrayIcon::Disconnected
        );
    }

    #[test]
    fn one_online_phone_among_several_shows_the_connected_icon() {
        assert_eq!(
            tray_icon(&[phone(false), phone(true)], None),
            TrayIcon::Connected
        );
    }

    #[test]
    fn a_phone_using_the_microphone_shows_its_mode() {
        let device = phone(true);
        let holder = |continuous| {
            Some(MicHolder {
                device_id: device.device_id,
                continuous,
            })
        };
        let devices = [device.clone()];

        assert_eq!(tray_icon(&devices, holder(true)), TrayIcon::Continuous);
        assert_eq!(tray_icon(&devices, holder(false)), TrayIcon::Hold);
        assert_eq!(tray_icon(&devices, None), TrayIcon::Connected);
    }
}
