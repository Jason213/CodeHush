//! 轻码会话：在另一台 Mac 上查看和操作 cmux 会话。连接和协议都在 `ch-client`，这里只把状态变成信号并渲染界面。

mod create;
mod folders;
mod manage;
mod pairing;
mod session;
mod sidebar;
mod state;
mod ui;

use ch_client::{Link, viewing::Tab};
use nsh_base::{h_resizable, resizable_panel, theme, title_bar};
use nsh_core::desktop::{QuitMode, TitleBarOptions, TitleBarStyle, WindowAttributes};
use nsh_core::element::desktop::{
    MenuItem, on_reopen, open_window, set_application_menu, set_quit_mode, window,
};
use nsh_core::platform::{Lifecycle, NetworkKind};
use nsh_core::prelude::*;

#[native_module("ch/native")]
fn native(registry: &mut Registry) {
    registry.register::<App>();
    // 界面里的线条图标和终端用的字体。
    registry.assets(assets!());
}

/// 主窗口的标识，窗口上次的位置和大小也按它记。
const MAIN: &str = "main";

/// 菜单、侧栏和会话共用的界面状态。
#[derive(Clone, Copy)]
pub(crate) struct Shell {
    /// 主窗口开着。
    open: Signal<bool>,
    /// 正在新建会话。
    pub(crate) creating: Signal<bool>,
    /// 正在更换 Mac。
    pub(crate) changing_mac: Signal<bool>,
    /// 正在给哪个会话改名。
    pub(crate) renaming: Signal<Option<state::Selected>>,
    /// 主窗口的内容。侧栏的行随清单重建，从行里弹出的菜单和确认框挂在它名下，才不会中途被收走。
    pub(crate) content: Stored<Option<Owner>>,
    /// 正在看的会话，菜单里的“对话”和“终端”交给它。
    pub(crate) viewer: Stored<Option<session::Viewer>>,
    /// 终端按窗口的宽度折行；平时和对方那里一样，放不下的左右滚动。
    pub(crate) wrapped: Signal<bool>,
    /// 终端文字放大了几档，缩小是负的。
    pub(crate) zoom: Signal<i32>,
}

/// 打开主窗口；已经开着时把它带到前面。
fn show(open: Signal<bool>) {
    if open.get_untracked() {
        open_window(window().id(MAIN));
    } else {
        open.set(true);
    }
}

/// 菜单项被选中时，对正在看的会话做 `act`。
fn on_selected(act: impl Fn(state::Selected) + 'static) -> impl Fn() + 'static {
    move || {
        if let Some(target) = untracked(state::selected) {
            act(target);
        }
    }
}

/// 菜单栏的菜单。编辑、窗口这些标准菜单由系统补上。
fn menu(shell: Shell) -> Vec<MenuItem> {
    let paired = state::link() != Link::Unpaired && state::fatal().is_none();
    let open = shell.open.get();
    let viewing = open && state::selected().is_some();
    let item = move |label: &str, keys: &str, enabled: bool| {
        MenuItem::new(label).shortcut(keys).disabled(!enabled)
    };
    let manageable = viewing && state::can_manage();
    let look = move |tab: Tab| {
        move || {
            if let Some(viewer) = shell.viewer.get() {
                viewer.show(tab);
            }
        }
    };
    let resize =
        move |by: i32| move || shell.zoom.update(|zoom| *zoom = session::zoomed(*zoom, by));
    vec![
        MenuItem::submenu(
            "会话",
            [
                item(
                    "新建会话…",
                    "mod+n",
                    paired && open && state::input_allowed(),
                )
                .on_select(move || shell.creating.set(true)),
                MenuItem::new("改名…")
                    .disabled(!manageable)
                    .on_select(on_selected(move |target| shell.renaming.set(Some(target)))),
                MenuItem::new("关闭会话…")
                    .disabled(!manageable)
                    .on_select(on_selected(move |target| manage::close(shell, target))),
                MenuItem::separator(),
                item("重新读取", "mod+r", paired).on_select(state::refresh),
                MenuItem::separator(),
                item("下一个会话", "alt+mod+down", paired && open)
                    .on_select(|| state::step(true, false)),
                item("上一个会话", "alt+mod+up", paired && open)
                    .on_select(|| state::step(false, false)),
                item(
                    "下一个待确认的会话",
                    "mod+j",
                    paired && open && state::badge().is_some_and(|count| count > 0),
                )
                .on_select(|| state::step(true, true)),
                MenuItem::separator(),
                MenuItem::new("更换 Mac…")
                    .disabled(!(paired && open))
                    .on_select(move || shell.changing_mac.set(true)),
            ],
        ),
        MenuItem::submenu(
            "显示",
            [
                item("对话", "mod+1", viewing).on_select(look(Tab::Conversation)),
                item("终端", "mod+2", viewing).on_select(look(Tab::Terminal)),
                MenuItem::separator(),
                MenuItem::new("终端按窗口宽度折行")
                    .checked(shell.wrapped.get())
                    .on_select(move || shell.wrapped.update(|wrapped| *wrapped = !*wrapped)),
                item("放大终端文字", "mod+=", viewing).on_select(resize(1)),
                item("缩小终端文字", "mod+-", viewing).on_select(resize(-1)),
                item("还原终端文字", "mod+0", viewing).on_select(move || shell.zoom.set(0)),
            ],
        ),
    ]
}

/// 主窗口的外观：不要系统的标题栏，内容一直铺到窗口顶端；窗口按钮仍由系统画。
fn attributes() -> WindowAttributes {
    // 这两个类型不能在库外用结构体字面量构造，只能先取默认值再逐项设置。
    let mut title_bar = TitleBarOptions::default();
    title_bar.style = TitleBarStyle::Hidden;
    title_bar.height = Some(px(ui::HEADER));
    let mut attributes = WindowAttributes::default();
    attributes.title_bar = Some(title_bar);
    attributes.min_size = Some(Some(size(px(760.0), px(480.0))));
    attributes
}

/// 应用的根：一个主窗口，加上菜单栏菜单和 Dock 角标。
#[component]
pub fn App() -> impl IntoElement {
    state::start();
    let shell = Shell {
        open: signal(true),
        creating: signal(false),
        changing_mac: signal(false),
        renaming: signal(None),
        content: stored(None),
        viewer: stored(None),
        wrapped: signal(false),
        zoom: signal(0),
    };
    // 关掉窗口后应用继续运行，角标照常更新；点 Dock 图标重新打开。
    set_quit_mode(QuitMode::Explicit);
    on_reopen(move || show(shell.open));
    effect(move || set_application_menu(menu(shell)));
    let badge = computed(state::badge);
    effect(move || {
        if let Some(count) = badge.get() {
            set_badge(count);
        }
    });
    // 回到前台，或换了网络，立刻探测连接或重连：切换网络后的连接不会自己报告断开。
    let network_kind = computed(|| network().kind);
    effect(move || {
        if lifecycle() == Lifecycle::Active && network_kind.get() != NetworkKind::None {
            state::retry_now();
        }
    });
    view().child(
        window()
            .id(MAIN)
            .title("轻码会话")
            .default_size(size(px(1180.0), px(760.0)))
            .restore_bounds(true)
            .attributes(attributes())
            .open(move || shell.open.get())
            .on_open_change(move |change| shell.open.set(change.open))
            .content(move || content(shell)),
    )
}

/// 主窗口的内容。
fn content(shell: Shell) -> impl IntoElement {
    shell.content.replace(Some(Owner::current()));
    // 关窗口时开着的对话框，重新打开窗口后不再出现。
    cleanup(move || {
        shell.creating.set(false);
        shell.changing_mac.set(false);
        shell.renaming.set(None);
    });
    view()
        .flex_1()
        .bg(move || theme().background)
        .selection_color(ui::selection)
        .child(
            when(
                || state::fatal().is_some(),
                || ui::notice(|| state::fatal().unwrap_or_default()),
            )
            .otherwise(move || {
                when(state::ready, move || {
                    when(|| state::link() == Link::Unpaired, pairing::first_pairing)
                        .otherwise(move || columns(shell))
                })
            }),
        )
}

/// 左右两栏，中间的分隔线可以拖。
fn columns(shell: Shell) -> impl IntoElement {
    view()
        .flex_1()
        .child(
            h_resizable()
                .handle_class("bg-border")
                .handle_accessibility_label("调整会话列表的宽度")
                .flex_1()
                .child(
                    resizable_panel()
                        .size(px(290.0))
                        .size_range(px(220.0)..px(460.0))
                        .fixed(true)
                        .child(sidebar::sidebar(shell)),
                )
                .child(resizable_panel().min_size(px(420.0)).child(detail(shell))),
        )
        .child(when(
            move || shell.changing_mac.get(),
            move || pairing::change_mac(shell.changing_mac),
        ))
        .child(when(
            move || shell.creating.get(),
            move || create::create(shell.creating),
        ))
        .child(each(
            move || shell.renaming.get().into_iter().collect::<Vec<_>>(),
            |target: &state::Selected| target.surface_id.clone(),
            move |target, _| manage::rename(shell, target.get_untracked()),
        ))
}

/// 右边：选中的会话，没有选中时是一句说明。换了会话就整块重建，上一个会话迟到的应答不会写进来。
fn detail(shell: Shell) -> impl IntoElement {
    view()
        .flex_1()
        .child(each(
            || state::selected().into_iter().collect::<Vec<_>>(),
            |selected: &state::Selected| selected.surface_id.clone(),
            move |selected, _| session::session(selected.get_untracked(), shell),
        ))
        .child(when(
            || state::selected().is_none(),
            || {
                view().flex_1().child(title_bar().h(px(ui::HEADER))).child(
                    ui::notice(|| {
                        if state::just_closed() {
                            "这个会话已经关闭，从左边选一个别的会话"
                        } else {
                            "从左边选一个会话"
                        }
                        .to_owned()
                    })
                    .test_id("nothing-selected"),
                )
            },
        ))
}
