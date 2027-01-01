//! 让 Mac 在没人操作时不休眠。屏幕照常关闭和锁定，合上盖子仍会休眠。

use std::ffi::{CStr, c_char, c_void};

type CfString = *const c_void;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPMAssertionCreateWithName(
        kind: CfString,
        level: u32,
        name: CfString,
        assertion: *mut u32,
    ) -> i32;
    fn IOPMAssertionRelease(assertion: u32) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithCString(
        allocator: *const c_void,
        text: *const c_char,
        encoding: u32,
    ) -> CfString;
    fn CFRelease(object: *const c_void);
}

/// `kCFStringEncodingUTF8`。
const UTF8: u32 = 0x0800_0100;
/// `kIOPMAssertionLevelOn`。
const LEVEL_ON: u32 = 255;
/// 只拦空闲引起的休眠，不拦屏幕关闭。
const IDLE_SLEEP: &CStr = c"PreventUserIdleSystemSleep";

/// 一个系统字符串，丢弃时释放。
struct Text(CfString);

impl Text {
    /// 建立失败(内存不足)时为空。
    fn new(text: &CStr) -> Option<Self> {
        // SAFETY: `text` 是以零结尾的 UTF-8，调用期间有效；返回的对象归这里所有。
        let text = unsafe { CFStringCreateWithCString(std::ptr::null(), text.as_ptr(), UTF8) };
        // 要用 `then`：`then_some` 会先把 `Self` 建好，失败时也跟着释放一次。
        (!text.is_null()).then(|| Self(text))
    }
}

impl Drop for Text {
    fn drop(&mut self) {
        // SAFETY: 对象由 `Text::new` 取得，只释放这一次。
        unsafe { CFRelease(self.0) };
    }
}

/// 持有期间这台 Mac 不会因为没人操作而休眠，丢弃后恢复原来的设置。应用退出时系统也会收回。
#[derive(Debug)]
pub struct KeepAwake(u32);

impl KeepAwake {
    /// 开始阻止休眠。`reason` 显示在系统的电源记录里(`pmset -g assertions`)。系统拒绝时为空。
    pub fn start(reason: &CStr) -> Option<Self> {
        let (kind, name) = (Text::new(IDLE_SLEEP)?, Text::new(reason)?);
        let mut assertion = 0;
        // SAFETY: 两个字符串在调用期间有效，系统自己会再保留一份；`assertion` 指向可写的整数。
        let result =
            unsafe { IOPMAssertionCreateWithName(kind.0, LEVEL_ON, name.0, &mut assertion) };
        (result == 0).then(|| Self(assertion))
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        // SAFETY: 编号由系统在 `KeepAwake::start` 里给出，只归还这一次。
        unsafe { IOPMAssertionRelease(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 系统的电源记录里有没有这个名字。
    fn listed(reason: &str) -> bool {
        let output = std::process::Command::new("/usr/bin/pmset")
            .args(["-g", "assertions"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .any(|line| line.contains("PreventUserIdleSystemSleep") && line.contains(reason))
    }

    #[test]
    fn the_mac_is_kept_awake_only_while_it_is_held() {
        let held = KeepAwake::start(c"codehush keep-awake test").unwrap();
        assert!(listed("codehush keep-awake test"));

        drop(held);
        assert!(!listed("codehush keep-awake test"));
    }
}
