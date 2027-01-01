//! 轻码的手机界面。逻辑都在 `ch-client`，这里只把状态变成信号并渲染页面。

#[cfg(target_os = "android")]
mod android;
mod awake;
mod badge;
mod capture;
#[cfg(any(target_os = "android", test))]
mod launcher;
mod nav;
mod pages;
mod platform;
#[cfg(target_os = "ios")]
mod refresh;
mod scan;
mod state;
mod ui;

use ch_client::Link;
use nsh_base::{nav_stack, theme};
use nsh_core::platform::{Lifecycle, NetworkKind};
use nsh_core::{element::desktop::window as app_window, prelude::*};

#[native_module("ch/native")]
fn native(registry: &mut Registry) {
    registry.register::<App>();
    // 界面里的线条图标。
    registry.assets(assets!());
    #[cfg(target_os = "ios")]
    refresh::install();
}

/// 是否继续占着 Mac 上的麦克风。
///
/// 下拉通知栏、弹出系统对话框时应用仍然看得见，只是不活跃(`Inactive`)。持续收音这时不退出，
/// 否则它会悄悄变回按住说话，屏幕也不再常亮；按住说话则可能收不到松手，要立即收尾。
fn keeps_mic(on_page: bool, lifecycle: Lifecycle, continuous: bool) -> bool {
    on_page
        && match lifecycle {
            Lifecycle::Active => true,
            Lifecycle::Inactive => continuous,
            Lifecycle::Background => false,
        }
}

/// 根界面显示的内容。
#[derive(Debug, Clone, Copy, PartialEq)]
enum Front {
    /// 使用引导。
    Guide,
    /// 配对页。
    Pairing,
    /// 首页和它上面的页面。
    Home,
}

/// 根界面该显示什么。`guide` 是还要不要看使用引导。
fn front(guide: bool, link: Link) -> Front {
    // 配没配对都先看：引导是后来加的，已经配对的手机升级上来也没看过。
    match (guide, link) {
        (true, _) => Front::Guide,
        (false, Link::Unpaired) => Front::Pairing,
        _ => Front::Home,
    }
}

/// 应用的根：没看过引导先看引导，未配对时显示配对页，否则显示导航栈。
#[component]
pub fn App() -> impl IntoElement {
    state::start();
    badge::bind();
    platform::follow();
    #[cfg(target_os = "android")]
    {
        // 系统日志里留一行构建类型，装到设备上以后可以核对装的是不是调试构建。
        log::info!(target: "codehush", "build debug={}", cfg!(debug_assertions));
        android::keep_link();
    }
    #[cfg(target_os = "ios")]
    refresh::bind();
    // 回到前台，或前台时换了网络(例如从 Wi-Fi 切到蜂窝网络)，立刻探测连接或重连：
    // 切换网络后的连接不会自己报告断开。
    let network_kind = computed(|| network().kind);
    effect(move || {
        if lifecycle() == Lifecycle::Active && network_kind.get() != NetworkKind::None {
            state::retry_now();
        }
    });
    // 只随开关变化，电平的变化不会让下面两处重新执行。
    let continuous = computed(|| state::mic().continuous);
    // 离开麦克风模式(切到会话、打开别的页面、退到后台)时立即结束收音，并释放 Mac 上的麦克风。
    // 设置页是盖在首页上面的，所以看的是模式、路由栈和前后台，不是页面有没有销毁。
    effect(move || {
        let on_page = state::mic_mode() && nav::routes().is_empty();
        if !keeps_mic(on_page, lifecycle(), continuous.get()) {
            state::mic_leave();
        }
    });
    // 持续收音开着时屏幕保持常亮。
    effect(move || awake::keep(continuous.get()));
    let content = || {
        view()
            .flex_1()
            .bg(move || theme().background)
            // 各页的输入框跟着用。会话里可以选中的内容要在那一层另设，实测 Android 上拿不到这里的。
            .selection_color(ui::selection)
            .child(
                when(
                    || state::fatal().is_some(),
                    || ui::notice_page(state::fatal().unwrap_or_default()),
                )
                .otherwise(|| {
                    let shown = || front(state::guide_pending(), state::link());
                    when(move || shown() == Front::Guide, pages::first_guide).otherwise(move || {
                        when(move || shown() == Front::Pairing, pages::pairing).otherwise(shell)
                    })
                }),
            )
            .child(when(|| platform::WEB, ui::above_keyboard))
    };
    app_window().id("main").content(content)
}

/// 导航栈：底层是会话列表，上面是路由里的页面。
fn shell() -> impl IntoElement {
    nav_stack().flex_1().child(pages::sessions()).child(each(
        nav::routes,
        nav::Route::key,
        |route, depth| {
            let page = match route.get_untracked() {
                nav::Route::Session {
                    surface_id,
                    workspace_id,
                    title,
                } => pages::session(surface_id, workspace_id, title),
                nav::Route::Manage { surface_id } => pages::manage(surface_id),
                nav::Route::Settings => pages::settings(),
                nav::Route::Create => pages::create(),
                nav::Route::Folders { start } => pages::folders(start),
                nav::Route::Guide => pages::guide_page(),
                nav::Route::ChangeMac => pages::change_mac(),
            };
            // 系统的返回手势会直接弹出页面，路由随后跟上。
            page.on_dismiss(move || nav::truncate(depth.get_untracked()))
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phone_paired_before_the_guide_existed_still_sees_it_once() {
        for link in [Link::Connecting, Link::Online, Link::MacOffline] {
            assert_eq!(front(true, link), Front::Guide, "{link:?}");
            assert_eq!(front(false, link), Front::Home, "{link:?}");
        }
    }

    #[test]
    fn a_new_phone_sees_the_guide_and_then_the_pairing_page() {
        assert_eq!(front(true, Link::Unpaired), Front::Guide);
        assert_eq!(front(false, Link::Unpaired), Front::Pairing);
    }

    #[test]
    fn pulling_down_the_notifications_keeps_continuous_mode() {
        assert!(keeps_mic(true, Lifecycle::Inactive, true));
        assert!(
            !keeps_mic(true, Lifecycle::Inactive, false),
            "按住说话时松手可能收不到，要立即收尾"
        );
    }

    #[test]
    fn going_to_the_background_or_leaving_the_page_releases_the_microphone() {
        for continuous in [false, true] {
            assert!(keeps_mic(true, Lifecycle::Active, continuous));
            assert!(!keeps_mic(true, Lifecycle::Background, continuous));
            assert!(!keeps_mic(false, Lifecycle::Active, continuous));
        }
    }
}
