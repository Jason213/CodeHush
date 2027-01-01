// 向 Mac 的焦点窗口发送按键，以及发键前要查的两件事：辅助功能权限和是否锁屏。

#include <ApplicationServices/ApplicationServices.h>
#include <stdbool.h>
#include <stdint.h>

// 给自己发出的事件打的标记，快捷键监听据此不把它当成用户按的。
#define CH_SYNTHETIC_EVENT 0x434f444548555348LL

/// 本进程是否已获得辅助功能权限。`prompt` 非零时，没有权限会让系统弹出授权引导。
int32_t ch_accessibility_trusted(int32_t prompt) {
    const void *keys[] = {kAXTrustedCheckOptionPrompt};
    const void *values[] = {prompt ? kCFBooleanTrue : kCFBooleanFalse};
    CFDictionaryRef options = CFDictionaryCreate(NULL, keys, values, 1,
                                                 &kCFCopyStringDictionaryKeyCallBacks,
                                                 &kCFTypeDictionaryValueCallBacks);
    Boolean trusted = AXIsProcessTrustedWithOptions(options);
    CFRelease(options);
    return trusted ? 1 : 0;
}

/// 屏幕是否锁着。读不到登录会话时按锁着处理。
int32_t ch_screen_locked(void) {
    CFDictionaryRef session = CGSessionCopyCurrentDictionary();
    if (session == NULL) {
        return 1;
    }
    CFBooleanRef locked = CFDictionaryGetValue(session, CFSTR("CGSSessionScreenIsLocked"));
    int32_t result = locked != NULL && CFBooleanGetValue(locked);
    CFRelease(session);
    return result;
}

/// 发出一次按下和松开。
///
/// `kind` 为 0：普通按键，修饰键状态沿用系统当前的；为 1：普通按键并把修饰键状态设为 `flags`(方向键和小键盘自带的标记保留)；
/// 为 2：`key_code` 本身是修饰键，按下时状态为 `flags`，松开时清空。
/// 返回 0 表示已发出，1 表示事件创建失败。
int32_t ch_post_key(uint16_t key_code, int32_t kind, uint64_t flags) {
    CGEventSourceRef source = CGEventSourceCreate(kCGEventSourceStateHIDSystemState);
    if (source == NULL) {
        return 1;
    }
    CGEventRef down = CGEventCreateKeyboardEvent(source, key_code, true);
    CGEventRef up = CGEventCreateKeyboardEvent(source, key_code, false);
    int32_t result = 1;
    if (down != NULL && up != NULL) {
        if (kind == 1) {
            CGEventFlags all = (CGEventFlags)flags |
                               (CGEventGetFlags(down) & kCGEventFlagMaskNumericPad);
            CGEventSetFlags(down, all);
            CGEventSetFlags(up, all);
        } else if (kind == 2) {
            CGEventSetType(down, kCGEventFlagsChanged);
            CGEventSetFlags(down, (CGEventFlags)flags);
            CGEventSetType(up, kCGEventFlagsChanged);
            CGEventSetFlags(up, 0);
        }
        CGEventSetIntegerValueField(down, kCGEventSourceUserData, CH_SYNTHETIC_EVENT);
        CGEventSetIntegerValueField(up, kCGEventSourceUserData, CH_SYNTHETIC_EVENT);
        CGEventPost(kCGHIDEventTap, down);
        CGEventPost(kCGHIDEventTap, up);
        result = 0;
    }
    if (down != NULL) {
        CFRelease(down);
    }
    if (up != NULL) {
        CFRelease(up);
    }
    CFRelease(source);
    return result;
}

// 保持与 Rust 的事件适配层一致。
enum { CH_DISABLED, CH_FLAGS, CH_DOWN, CH_UP };
typedef bool (*ChReady)(void *context, CFRunLoopRef loop);
typedef bool (*ChHandleKey)(void *context, uint32_t kind, uint16_t code,
                            uint64_t flags, bool repeat, bool can_swallow);

struct ChShortcut {
    CFMachPortRef tap;
    uint16_t key;
    bool can_swallow;
    ChHandleKey handle;
    void *context;
};

/// 事件的种类和修饰键状态，与键盘无关的事件返回假。忽略左右设备位、大小写锁定等与组合键无关的状态。
static bool ch_read_key(CGEventType type, CGEventRef event, uint32_t *kind, uint16_t *code,
                        uint64_t *flags, bool *repeat) {
    switch (type) {
        case kCGEventFlagsChanged: *kind = CH_FLAGS; break;
        case kCGEventKeyDown: *kind = CH_DOWN; break;
        case kCGEventKeyUp: *kind = CH_UP; break;
        default: return false;
    }
    *code = (uint16_t)CGEventGetIntegerValueField(event, kCGKeyboardEventKeycode);
    *flags = CGEventGetFlags(event) &
        (kCGEventFlagMaskCommand | kCGEventFlagMaskControl | kCGEventFlagMaskAlternate |
         kCGEventFlagMaskShift | kCGEventFlagMaskSecondaryFn);
    *repeat = type == kCGEventKeyDown &&
              CGEventGetIntegerValueField(event, kCGKeyboardEventAutorepeat) != 0;
    return true;
}

/// 是不是轻码自己发出的按键。
static bool ch_is_synthetic(CGEventRef event) {
    return CGEventGetIntegerValueField(event, kCGEventSourceUserData) == CH_SYNTHETIC_EVENT;
}

/// 只在监听线程的运行循环中调用。返回原事件表示放行，返回空表示本次拦截。
///
/// 只把正在监听的那个键的键码交给应用，其他键一律换成没有键使用的 UINT16_MAX(0 是字母 A)。
static CGEventRef ch_shortcut_event(CGEventTapProxy proxy, CGEventType type,
                                    CGEventRef event, void *info) {
    (void)proxy;
    struct ChShortcut *watch = info;
    if (type == kCGEventTapDisabledByTimeout || type == kCGEventTapDisabledByUserInput) {
        watch->handle(watch->context, CH_DISABLED, 0, 0, false, false);
        CGEventTapEnable(watch->tap, true);
        return event;
    }
    uint32_t kind;
    uint16_t code;
    uint64_t flags;
    bool repeat;
    if (event == NULL || ch_is_synthetic(event) ||
        !ch_read_key(type, event, &kind, &code, &flags, &repeat)) {
        return event;
    }
    if (code != watch->key) {
        code = UINT16_MAX;
    }
    bool swallow = watch->handle(watch->context, kind, code, flags, repeat, watch->can_swallow);
    return watch->can_swallow && swallow ? NULL : event;
}

static const CGEventMask CH_KEY_EVENTS = CGEventMaskBit(kCGEventFlagsChanged) |
                                         CGEventMaskBit(kCGEventKeyDown) |
                                         CGEventMaskBit(kCGEventKeyUp);

/// 在调用线程运行已经建好的监听，停止后移除并释放。只有成功后才通过 ready 交出运行循环引用。
static void ch_tap_run(CFMachPortRef tap, void *context, ChReady ready) {
    CFRunLoopSourceRef source = CFMachPortCreateRunLoopSource(NULL, tap, 0);
    if (source != NULL) {
        CFRunLoopRef loop = CFRunLoopGetCurrent();
        CFRunLoopAddSource(loop, source, kCFRunLoopDefaultMode);
        CGEventTapEnable(tap, true);
        CFRetain(loop);
        if (ready(context, loop)) {
            CFRunLoopRun();
        } else {
            CFRelease(loop);
        }
        CGEventTapEnable(tap, false);
        CFRunLoopRemoveSource(loop, source, kCFRunLoopDefaultMode);
        CFRelease(source);
    }
    CFMachPortInvalidate(tap);
    CFRelease(tap);
}

/// 在调用线程安装会话级监听并运行，直到被要求停止。
void ch_shortcut_run(void *context, uint16_t key, ChReady ready, ChHandleKey handle) {
    struct ChShortcut watch = {
        .key = key, .can_swallow = true, .handle = handle, .context = context};
    watch.tap = CGEventTapCreate(kCGSessionEventTap, kCGHeadInsertEventTap,
                                 kCGEventTapOptionDefault, CH_KEY_EVENTS, ch_shortcut_event,
                                 &watch);
    if (watch.tap == NULL) {
        watch.can_swallow = false;
        watch.tap = CGEventTapCreate(kCGSessionEventTap, kCGHeadInsertEventTap,
                                     kCGEventTapOptionListenOnly, CH_KEY_EVENTS, ch_shortcut_event,
                                     &watch);
    }
    if (watch.tap != NULL) {
        ch_tap_run(watch.tap, context, ready);
    }
}

typedef bool (*ChRecordKey)(void *context, uint32_t kind, uint16_t code, uint64_t flags,
                            bool repeat);

struct ChRecord {
    CFMachPortRef tap;
    ChRecordKey handle;
    void *context;
};

/// 录制期间的键盘事件都不往下传，轻码自己发出的除外。处理函数返回假时停止监听。
static CGEventRef ch_record_event(CGEventTapProxy proxy, CGEventType type, CGEventRef event,
                                  void *info) {
    (void)proxy;
    struct ChRecord *record = info;
    if (type == kCGEventTapDisabledByTimeout || type == kCGEventTapDisabledByUserInput) {
        CGEventTapEnable(record->tap, true);
        return event;
    }
    uint32_t kind;
    uint16_t code;
    uint64_t flags;
    bool repeat;
    if (event == NULL || ch_is_synthetic(event) ||
        !ch_read_key(type, event, &kind, &code, &flags, &repeat)) {
        return event;
    }
    if (!record->handle(record->context, kind, code, flags, repeat)) {
        CFRunLoopStop(CFRunLoopGetCurrent());
    }
    return NULL;
}

/// 在调用线程录制快捷键，直到处理函数返回假或被要求停止。
///
/// 监听装在事件流的最前端(kCGHIDEventTap)：要录的往往就是听写软件自己的快捷键，装在后面会先被它拿走。
void ch_record_run(void *context, ChReady ready, ChRecordKey handle) {
    struct ChRecord record = {.handle = handle, .context = context};
    record.tap = CGEventTapCreate(kCGHIDEventTap, kCGHeadInsertEventTap, kCGEventTapOptionDefault,
                                  CH_KEY_EVENTS, ch_record_event, &record);
    if (record.tap != NULL) {
        ch_tap_run(record.tap, context, ready);
    }
}

/// 任意线程都可以请求停止。把停止操作排入循环，避免在 ready 返回到进入循环之间丢失停止请求。
void ch_shortcut_stop(CFRunLoopRef loop) {
    CFRunLoopPerformBlock(loop, kCFRunLoopDefaultMode, ^{
        CFRunLoopStop(CFRunLoopGetCurrent());
    });
    CFRunLoopWakeUp(loop);
    CFRelease(loop);
}
