//! 图标角标：有几个会话在等用户确认。

use ch_client::Link;
use nsh_core::{notifications::NotificationPermission, platform::Lifecycle, prelude::*};
use tokio::sync::watch;

use crate::{platform, state};

/// 角标该是几。已经配对但还没收到会话清单时为空，表示先别动：清零再变回来，用户会以为处理完了。
fn badge_count(link: Link, waiting: Option<u32>) -> Option<u32> {
    if link == Link::Unpaired {
        Some(0)
    } else {
        waiting
    }
}

/// 用户还没有做过选择时申请通知权限。必须在前台调用，后台弹不出授权框。
pub(crate) async fn ask_permission() {
    if notification_permission().await == NotificationPermission::Default {
        request_notification_permission().await;
    }
}

/// 让图标角标一直跟着等待确认的数量。在应用根组件里调用一次。
pub(crate) fn bind() {
    // 没有通知权限，iOS 不显示角标，Android 发不出代替角标的通知。一配对就问，不等到第一个待确认的会话：
    // 那时应用多半在后台。
    let (ready, mut answerable) = watch::channel(false);
    effect(move || {
        // 刚启动时还没读出配对过没有，连接状态先当作“正在连接”，不能拿它判断。
        if state::mac_name().is_some() && lifecycle() == Lifecycle::Active {
            ready.send_replace(true);
        }
    });
    let asked = signal(false);
    spawn(async move {
        if answerable.wait_for(|ready| *ready).await.is_ok() {
            // 网页只能在用户点按时申请，见 `platform::home_notices`。
            if !platform::WEB {
                ask_permission().await;
            }
            asked.set(true);
        }
    });

    let count = computed(|| badge_count(state::link(), state::waiting_count()));
    let wanted = move || {
        // 问过以后再设一次：之前没有权限，设了也不显示。
        asked.get();
        count.get()
    };
    #[cfg(target_os = "android")]
    crate::android::follow_badge(wanted);
    #[cfg(not(target_os = "android"))]
    effect(move || {
        if let Some(count) = wanted() {
            set_badge(count);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badge_is_cleared_when_unpaired_and_kept_until_sessions_are_known() {
        assert_eq!(badge_count(Link::Unpaired, Some(3)), Some(0));
        assert_eq!(badge_count(Link::Connecting, None), None);
        assert_eq!(badge_count(Link::MacOffline, Some(2)), Some(2));
        assert_eq!(badge_count(Link::Online, Some(0)), Some(0));
    }
}
