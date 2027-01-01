//! 各家手机桌面接受角标数字的方式。
//!
//! Android 没有统一的接口：这几家各开了一个，其余的按通知里带的数字显示。

/// 一种方式。
#[derive(Debug, PartialEq)]
pub(crate) struct Launcher {
    /// 接口的地址。
    pub address: &'static str,
    /// 要调用的方法。
    pub method: &'static str,
    /// 数字放在哪个参数里。
    pub count_key: &'static str,
    /// 要写明是哪个应用的哪个启动页，否则由系统按调用方认出应用。
    pub names_app: bool,
    /// 接口一定会有应答，没有应答就是没有这个接口。
    pub answers: bool,
}

const VIVO: Launcher = Launcher {
    address: "content://com.vivo.abe.provider.launcher.notification.num",
    method: "change_badge",
    count_key: "badgenumber",
    names_app: true,
    answers: true,
};

const OPPO: Launcher = Launcher {
    address: "content://com.android.badge/badge",
    method: "setAppBadgeCount",
    count_key: "app_badge_count",
    names_app: false,
    answers: true,
};

const HONOR: Launcher = Launcher {
    address: "content://com.hihonor.android.launcher.settings/badge/",
    ..HUAWEI
};

const HUAWEI: Launcher = Launcher {
    address: "content://com.huawei.android.launcher.settings/badge/",
    method: "change_badge",
    count_key: "badgenumber",
    names_app: true,
    answers: false,
};

/// 这家厂商的手机依次该试哪些方式：前一种的接口不存在才试后一种。空的或都不存在时，改用通知。
pub(crate) fn ways(maker: &str) -> &'static [Launcher] {
    match maker.to_ascii_lowercase().as_str() {
        "vivo" | "iqoo" => &[VIVO],
        "oppo" | "oneplus" | "realme" => &[OPPO],
        // 荣耀早先的系统用的还是华为的桌面。
        "honor" => &[HONOR, HUAWEI],
        "huawei" => &[HUAWEI],
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makers_are_recognized_whatever_the_case() {
        assert_eq!(ways("VIvo"), [VIVO]);
        assert_eq!(ways("iQOO"), [VIVO]);
        for maker in ["OPPO", "OnePlus", "realme"] {
            assert_eq!(ways(maker), [OPPO], "{maker}");
        }
        assert_eq!(ways("HUAWEI"), [HUAWEI]);
    }

    #[test]
    fn honor_falls_back_to_the_huawei_launcher() {
        assert_eq!(ways("HONOR"), [HONOR, HUAWEI]);
    }

    #[test]
    fn other_makers_rely_on_the_notification() {
        for maker in ["Xiaomi", "samsung", "Google", ""] {
            assert!(ways(maker).is_empty(), "{maker}");
        }
    }
}
