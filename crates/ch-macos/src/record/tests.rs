//! 录制快捷键的规则，只输入合成的按键状态。

use super::{Recorder, Step};
use crate::keys::{Combo, FLAG_COMMAND, FLAG_CONTROL, FLAG_FN, FLAG_OPTION, FLAG_SHIFT};
use crate::shortcut::Event::{self, Down, Flags, Up};

/// 依次输入按键，返回每一步的结果。
fn steps(events: &[Event]) -> Vec<Option<Step>> {
    let mut recorder = Recorder::default();
    events.iter().map(|event| recorder.handle(*event)).collect()
}

fn combo(key_code: u16, modifiers: u64) -> Combo {
    Combo {
        key_code,
        modifiers,
    }
}

#[test]
fn a_single_modifier_is_recorded_once_it_is_released() {
    let right_option = combo(61, FLAG_OPTION);
    assert_eq!(
        steps(&[Flags(61, FLAG_OPTION), Flags(61, 0)]),
        [
            Some(Step::Pressed(right_option)),
            Some(Step::Recorded(right_option))
        ]
    );
}

#[test]
fn modifiers_pressed_together_are_recorded_once_all_are_released() {
    let both = combo(58, FLAG_CONTROL | FLAG_OPTION);
    assert_eq!(
        steps(&[
            Flags(59, FLAG_CONTROL),
            Flags(58, FLAG_CONTROL | FLAG_OPTION),
            Flags(59, FLAG_OPTION),
            Flags(58, 0),
        ]),
        [
            Some(Step::Pressed(combo(59, FLAG_CONTROL))),
            Some(Step::Pressed(both)),
            None,
            Some(Step::Recorded(both)),
        ]
    );
}

/// 键和修饰键都松开才算录完，这样松开的事件也不会漏给别的应用。
#[test]
fn a_key_with_modifiers_is_recorded_whichever_is_released_first() {
    let wanted = combo(2, FLAG_CONTROL | FLAG_SHIFT);
    let held = FLAG_CONTROL | FLAG_SHIFT;
    let press = [
        Flags(59, FLAG_CONTROL),
        Flags(56, held),
        Down(2, held, false),
        Down(2, held, true),
    ];
    for release in [
        [Up(2), Flags(56, FLAG_CONTROL), Flags(59, 0)],
        [Flags(56, FLAG_CONTROL), Flags(59, 0), Up(2)],
    ] {
        let all: Vec<Event> = press.into_iter().chain(release).collect();
        let got = steps(&all);
        assert_eq!(got[2], Some(Step::Pressed(wanted)));
        assert_eq!(got[3..6], [None, None, None]);
        assert_eq!(got[6], Some(Step::Recorded(wanted)));
    }
}

/// 先按下的键定下结果；同时碰到的其他键也要等它松开，免得它的松开事件漏给别的应用。
#[test]
fn a_second_key_pressed_meanwhile_is_waited_for_but_not_recorded() {
    let first = combo(0, 0);
    let press = [Down(0, 0, false), Down(1, 0, false), Down(1, 0, true)];
    for release in [[Up(0), Up(1)], [Up(1), Up(0)]] {
        let all: Vec<Event> = press.into_iter().chain(release).collect();
        assert_eq!(
            steps(&all),
            [
                Some(Step::Pressed(first)),
                None,
                None,
                None,
                Some(Step::Recorded(first))
            ]
        );
    }
}

/// 功能键的事件自带 fn 标记，松开时也带着，不能因此一直等下去。
#[test]
fn a_function_key_is_recorded_with_the_fn_flag_it_carries() {
    let f5 = combo(96, FLAG_FN);
    assert_eq!(
        steps(&[Down(96, FLAG_FN, false), Up(96)]),
        [Some(Step::Pressed(f5)), Some(Step::Recorded(f5))]
    );
}

#[test]
fn escape_and_the_delete_keys_cancel_unless_modified() {
    for (key, flags) in [(53, 0), (51, 0), (117, FLAG_FN)] {
        assert_eq!(
            steps(&[Down(key, flags, false), Up(key)]),
            [None, Some(Step::Cancelled)]
        );
    }
    let wanted = combo(53, FLAG_COMMAND);
    assert_eq!(
        steps(&[
            Flags(55, FLAG_COMMAND),
            Down(53, FLAG_COMMAND, false),
            Up(53),
            Flags(55, 0),
        ])[3],
        Some(Step::Recorded(wanted))
    );
}

/// 开始录制时还按着的键，松开或自动重复都不算录制。
#[test]
fn keys_held_since_before_recording_are_ignored() {
    assert_eq!(
        steps(&[Down(49, 0, true), Up(49), Flags(55, 0)]),
        [None, None, None]
    );
}
