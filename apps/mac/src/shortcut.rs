//! 说话快捷键在界面上的名称和可选项。

use ch_host::TalkShortcut;
use ch_macos::keys::{
    Combo, FLAG_COMMAND, FLAG_CONTROL, FLAG_FN, FLAG_OPTION, FLAG_SHIFT, carries_fn, own_flag,
};

/// 不用录制就能选的几项，按界面上的顺序。
pub(crate) const FIXED: [Option<TalkShortcut>; 3] = [
    Some(TalkShortcut::RIGHT_COMMAND),
    Some(TalkShortcut::RIGHT_CONTROL),
    None,
];

/// 菜单里列出的全部选项：固定的几项，加上现在用着的录制结果。
pub(crate) fn choices(current: Option<TalkShortcut>) -> Vec<Option<TalkShortcut>> {
    let mut all = FIXED.to_vec();
    if !all.contains(&current) {
        all.push(current);
    }
    all
}

/// 录到的按键作为说话快捷键。
pub(crate) fn from_combo(combo: Combo) -> TalkShortcut {
    TalkShortcut {
        key_code: combo.key_code,
        modifiers: combo.modifiers,
    }
}

/// 说话快捷键要监听和发出的按键。
pub(crate) fn to_combo(shortcut: TalkShortcut) -> Combo {
    Combo {
        key_code: shortcut.key_code,
        modifiers: shortcut.modifiers,
    }
}

/// 说话快捷键在界面上的名称，例如“右⌘”“⌃⌥空格”；空是“不发送”。
pub(crate) fn name(shortcut: Option<TalkShortcut>) -> String {
    let Some(TalkShortcut {
        key_code,
        modifiers,
    }) = shortcut
    else {
        return "不发送".to_owned();
    };
    // 键名已经说明的修饰键、系统自带的 fn 标记，都不再重复写。
    let implied = own_flag(key_code).unwrap_or(if carries_fn(key_code) { FLAG_FN } else { 0 });
    let mut name: String = [
        (FLAG_CONTROL, "⌃"),
        (FLAG_OPTION, "⌥"),
        (FLAG_SHIFT, "⇧"),
        (FLAG_COMMAND, "⌘"),
        (FLAG_FN, "fn "),
    ]
    .into_iter()
    .filter(|(flag, _)| modifiers & !implied & flag != 0)
    .map(|(_, symbol)| symbol)
    .collect();
    match key_label(key_code) {
        "" => name.push_str(&format!("键码 {key_code}")),
        label => name.push_str(label),
    }
    name
}

/// 虚拟键码对应的键名，按美式键盘的位置；没有名称的键为空。
fn key_label(key_code: u16) -> &'static str {
    match key_code {
        0 => "A",
        1 => "S",
        2 => "D",
        3 => "F",
        4 => "H",
        5 => "G",
        6 => "Z",
        7 => "X",
        8 => "C",
        9 => "V",
        11 => "B",
        12 => "Q",
        13 => "W",
        14 => "E",
        15 => "R",
        16 => "Y",
        17 => "T",
        18 => "1",
        19 => "2",
        20 => "3",
        21 => "4",
        22 => "6",
        23 => "5",
        24 => "=",
        25 => "9",
        26 => "7",
        27 => "-",
        28 => "8",
        29 => "0",
        30 => "]",
        31 => "O",
        32 => "U",
        33 => "[",
        34 => "I",
        35 => "P",
        36 => "↩",
        37 => "L",
        38 => "J",
        39 => "'",
        40 => "K",
        41 => ";",
        42 => "\\",
        43 => ",",
        44 => "/",
        45 => "N",
        46 => "M",
        47 => ".",
        48 => "⇥",
        49 => "空格",
        50 => "`",
        51 => "⌫",
        53 => "Esc",
        54 => "右⌘",
        55 => "左⌘",
        56 => "左⇧",
        58 => "左⌥",
        59 => "左⌃",
        60 => "右⇧",
        61 => "右⌥",
        62 => "右⌃",
        63 => "fn",
        64 => "F17",
        65 => "小键盘 .",
        67 => "小键盘 *",
        69 => "小键盘 +",
        71 => "Clear",
        75 => "小键盘 /",
        76 => "⌤",
        78 => "小键盘 -",
        79 => "F18",
        80 => "F19",
        81 => "小键盘 =",
        82 => "小键盘 0",
        83 => "小键盘 1",
        84 => "小键盘 2",
        85 => "小键盘 3",
        86 => "小键盘 4",
        87 => "小键盘 5",
        88 => "小键盘 6",
        89 => "小键盘 7",
        90 => "F20",
        91 => "小键盘 8",
        92 => "小键盘 9",
        96 => "F5",
        97 => "F6",
        98 => "F7",
        99 => "F3",
        100 => "F8",
        101 => "F9",
        103 => "F11",
        105 => "F13",
        106 => "F16",
        107 => "F14",
        109 => "F10",
        111 => "F12",
        113 => "F15",
        114 => "Help",
        115 => "Home",
        116 => "Page Up",
        117 => "⌦",
        118 => "F4",
        119 => "End",
        120 => "F2",
        121 => "Page Down",
        122 => "F1",
        123 => "←",
        124 => "→",
        125 => "↓",
        126 => "↑",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(key_code: u16, modifiers: u64) -> String {
        name(Some(TalkShortcut {
            key_code,
            modifiers,
        }))
    }

    #[test]
    fn a_shortcut_is_named_with_its_modifiers_in_the_usual_order() {
        assert_eq!(name(None), "不发送");
        assert_eq!(name(Some(TalkShortcut::RIGHT_COMMAND)), "右⌘");
        assert_eq!(name(Some(TalkShortcut::RIGHT_CONTROL)), "右⌃");
        assert_eq!(named(49, FLAG_OPTION | FLAG_CONTROL), "⌃⌥空格");
        assert_eq!(named(2, FLAG_COMMAND | FLAG_SHIFT), "⇧⌘D");
        assert_eq!(named(58, FLAG_CONTROL | FLAG_OPTION), "⌃左⌥");
    }

    /// 功能键和方向键的 fn 标记是系统自带的，用户没有按 fn，名称里不能写出来。
    #[test]
    fn fn_is_named_only_when_it_was_really_held() {
        assert_eq!(named(96, FLAG_FN), "F5");
        assert_eq!(named(123, FLAG_FN | FLAG_CONTROL), "⌃←");
        assert_eq!(named(63, FLAG_FN), "fn");
        assert_eq!(named(49, FLAG_FN), "fn 空格");
    }

    #[test]
    fn a_key_without_a_name_shows_its_code() {
        assert_eq!(named(10, 0), "键码 10");
    }

    #[test]
    fn the_menu_lists_a_recorded_shortcut_after_the_fixed_choices() {
        assert_eq!(choices(None), FIXED);
        assert_eq!(choices(Some(TalkShortcut::RIGHT_CONTROL)), FIXED);
        let recorded = Some(TalkShortcut {
            key_code: 96,
            modifiers: FLAG_FN,
        });
        assert_eq!(choices(recorded), [&FIXED[..], &[recorded]].concat());
    }
}
