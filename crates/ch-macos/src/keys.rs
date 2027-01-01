//! 向 Mac 的焦点窗口发送按键，以及发键前要查的两件事：辅助功能权限和是否锁屏。

unsafe extern "C" {
    fn ch_accessibility_trusted(prompt: i32) -> i32;
    fn ch_screen_locked() -> i32;
    fn ch_post_key(key_code: u16, kind: i32, flags: u64) -> i32;
}

/// Shift 的通用修饰位。
pub const FLAG_SHIFT: u64 = 0x0002_0000;
/// Control 的通用修饰位。
pub const FLAG_CONTROL: u64 = 0x0004_0000;
/// Option 的通用修饰位。
pub const FLAG_OPTION: u64 = 0x0008_0000;
/// Command 的通用修饰位。
pub const FLAG_COMMAND: u64 = 0x0010_0000;
/// fn 的通用修饰位。
pub const FLAG_FN: u64 = 0x0080_0000;

/// 一个按键和同时按住的修饰键。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Combo {
    /// 虚拟键码。可以是修饰键本身，例如单按右⌘。
    pub key_code: u16,
    /// 同时按住的修饰键，由 `FLAG_*` 组合，与系统事件里的一致：`key_code` 是修饰键时包含它自己，
    /// 是功能键、方向键这类键时包含系统自带的 [`FLAG_FN`]，见 [`carries_fn`]。
    pub modifiers: u64,
}

/// 可以发给焦点窗口的按键。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacKey {
    /// 回车。
    Return,
    /// Shift+回车。
    ShiftReturn,
    /// 退格。
    Backspace,
    /// 数字键 1 至 5，其他数字按 5 处理。
    Digit(u8),
    /// 任意按键或组合键，例如说话快捷键。
    Combo(Combo),
}

/// 按键没有发出的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum KeyError {
    /// 屏幕锁着。
    #[error("Mac 已锁屏")]
    ScreenLocked,
    /// 本应用没有辅助功能权限。
    #[error("没有辅助功能权限")]
    NeedsAccessibility,
    /// 系统没有创建出按键事件。
    #[error("按键事件创建失败")]
    EventCreationFailed,
}

/// 本应用是否已获得辅助功能权限。`prompt` 为真时，没有权限会让系统弹出授权引导。
pub fn accessibility_trusted(prompt: bool) -> bool {
    // SAFETY: 没有指针参数。
    unsafe { ch_accessibility_trusted(i32::from(prompt)) != 0 }
}

/// 屏幕是否锁着。读不到登录会话时按锁着处理。
pub fn screen_locked() -> bool {
    // SAFETY: 没有参数。
    unsafe { ch_screen_locked() != 0 }
}

/// 向焦点窗口发出一次按下和松开。
///
/// # 错误
/// 锁屏、没有辅助功能权限(会让系统弹出授权引导)或事件创建失败时返回 [`KeyError`]，此时什么都没有发出。
pub fn post(key: MacKey) -> Result<(), KeyError> {
    if screen_locked() {
        return Err(KeyError::ScreenLocked);
    }
    if !accessibility_trusted(true) {
        return Err(KeyError::NeedsAccessibility);
    }
    let (key_code, kind, flags) = event(key);
    // SAFETY: 没有指针参数。
    match unsafe { ch_post_key(key_code, kind, flags) } {
        0 => Ok(()),
        _ => Err(KeyError::EventCreationFailed),
    }
}

/// 发出一个键要交给 `ch_post_key` 的键码、种类和修饰位。
fn event(key: MacKey) -> (u16, i32, u64) {
    match key {
        MacKey::Return => (36, 0, 0),
        MacKey::ShiftReturn => (36, 1, FLAG_SHIFT),
        MacKey::Backspace => (51, 0, 0),
        // 主键盘区数字键的虚拟键码不是连续的。
        MacKey::Digit(digit) => (
            match digit {
                1 => 18,
                2 => 19,
                3 => 20,
                4 => 21,
                _ => 23,
            },
            0,
            0,
        ),
        MacKey::Combo(Combo {
            key_code,
            modifiers,
        }) => match own_flag(key_code) {
            Some(_) => (key_code, 2, modifiers | device_flag(key_code)),
            None => (key_code, 1, modifiers),
        },
    }
}

/// 区分左右修饰键的设备位(IOKit 的 `NX_DEVICE*KEYMASK`)。fn 只有一个，没有这一位。
fn device_flag(key_code: u16) -> u64 {
    match key_code {
        54 => 0x10,
        55 => 0x08,
        56 => 0x02,
        58 => 0x20,
        59 => 0x01,
        60 => 0x04,
        61 => 0x40,
        62 => 0x2000,
        _ => 0,
    }
}

/// `key_code` 是修饰键时，它自己的通用修饰位。
pub fn own_flag(key_code: u16) -> Option<u64> {
    match key_code {
        54 | 55 => Some(FLAG_COMMAND),
        56 | 60 => Some(FLAG_SHIFT),
        58 | 61 => Some(FLAG_OPTION),
        59 | 62 => Some(FLAG_CONTROL),
        63 => Some(FLAG_FN),
        _ => None,
    }
}

/// 系统是否总给这个键的事件带上 [`FLAG_FN`]，不管 fn 有没有按着：F1 至 F19、方向键、Home、End、翻页、向前删除等。
///
/// 名单取自 `CGEventCreateKeyboardEvent` 给每个键码填的修饰位。
pub fn carries_fn(key_code: u16) -> bool {
    matches!(key_code, 64 | 71 | 79 | 80 | 96..=101 | 103 | 105..=107 | 109 | 111 | 113..=126)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn combo(key_code: u16, modifiers: u64) -> MacKey {
        MacKey::Combo(Combo {
            key_code,
            modifiers,
        })
    }

    /// 修饰键要带上区分左右的设备位，否则只认右边那个键的应用收不到。
    #[test]
    fn a_modifier_is_posted_as_the_key_on_its_own_side() {
        for (key, flag, device) in [
            (54, FLAG_COMMAND, 0x10),
            (55, FLAG_COMMAND, 0x08),
            (56, FLAG_SHIFT, 0x02),
            (58, FLAG_OPTION, 0x20),
            (59, FLAG_CONTROL, 0x01),
            (60, FLAG_SHIFT, 0x04),
            (61, FLAG_OPTION, 0x40),
            (62, FLAG_CONTROL, 0x2000),
            (63, FLAG_FN, 0),
        ] {
            assert_eq!(event(combo(key, flag)), (key, 2, flag | device));
        }
    }

    #[test]
    fn an_ordinary_key_is_posted_with_exactly_its_modifiers() {
        let held = FLAG_CONTROL | FLAG_OPTION;
        assert_eq!(event(combo(49, held)), (49, 1, held));
        assert_eq!(event(combo(96, FLAG_FN)), (96, 1, FLAG_FN));
    }
}
