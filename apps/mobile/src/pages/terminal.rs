//! 终端画面怎么在手机上排：先按谁说的分段，再按手机的宽度排版。
//!
//! 电脑上的一屏常有一百多列，手机竖屏一行只放得下五十多列。这里只管显示，画面原文不动。

use ch_client::{
    layout::{self, Block, blocks, cells, numbered, widest},
    screen::Passage,
};
use nsh_base::theme;
use nsh_core::{
    EllipsizeMode, TouchEvent, TouchPhase,
    element::{FontAsset, asset},
    prelude::*,
};

use crate::ui;

/// 终端用的等宽字体，随应用带：英文正好是中文的一半宽，框线、方块和 agent 用的符号都齐，表格才对得齐。
/// 系统自带的等宽字体没有这么配，有的手机还会把横线画得和中文一样宽。
const FONT: FontAsset = asset!("IosevkaFixed-Regular.ttf");
/// 终端文字的字号，两种排版都从它开始，双指可以放大缩小。
pub(super) const TEXT: f32 = 12.0;
/// 最小缩到这么小：360 宽的手机竖着也放得下 142 列，看得到整体的样子。
const SMALLEST: f32 = 4.69;
/// 最大放到这么大。
const LARGEST: f32 = 24.0;
/// 字体里框线的高度是字号的多少倍。
const LEADING: f32 = 1.25;
/// 文字离屏幕左右的留白。
const SIDE: f32 = 12.0;
/// 自己发的话的气泡，离屏幕左右这么远。里外留白加起来和别的行一样，文字才对得齐。
const BUBBLE: f32 = 4.0;

/// `size` 号的字每行多高，`pixels` 是屏幕上每个点有几个像素。不能比框线高，不然竖线上下连不起来。
///
/// 也取整数个像素：不是整数时，文字的位置取整以后，上下两段会重叠不到一个像素，复制时就被当成同一行。
fn line_height(size: f32, pixels: f32) -> f32 {
    ((size * LEADING).floor() * pixels).floor() / pixels
}

/// 双指把 `size` 号的字放大或缩小了 `by` 倍以后是多大，`pixels` 是屏幕上每个点有几个像素。
///
/// 取让英文字宽正好是整数个像素的字号：系统按整像素排字，不然中文和英文的宽度对不上，表格的竖线会歪。
pub(super) fn zoomed(size: f32, by: f32, pixels: f32) -> f32 {
    // 英文字宽是字号的一半，这里按它有几个像素来算。
    let half = pixels / 2.0;
    let (least, most) = ((SMALLEST * half).floor(), (LARGEST * half).floor());
    (size * by * half).round().clamp(least, most) / half
}

/// 用哪种排版，多大的字。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Layout {
    pub(super) as_on_mac: bool,
    pub(super) size: f32,
}

impl Layout {
    /// 画面宽 `width` 时一行放得下多少列；不折行时为空。
    fn columns(self, width: f32) -> Option<usize> {
        let columns = ((width - 2.0 * SIDE) / (self.size / 2.0)).max(1.0) as usize;
        (!self.as_on_mac).then_some(columns)
    }
}

/// 画面中间原来在全部内容的 `place` 处(0 到 1)，由 `before` 换成 `after` 以后，同一行在哪里。
/// `width` 是画面的宽度。
pub(super) fn moved(
    passages: &[Passage],
    place: f32,
    before: Layout,
    after: Layout,
    width: f32,
) -> f32 {
    layout::moved(passages, place, before.columns(width), after.columns(width))
}

/// 双指放大缩小。不用平台自带的手势：Android 上手指下面有能滚动的内容时，它收不到第二根手指。
#[derive(Clone, Copy)]
pub(super) struct Pinch {
    /// 开始时两指隔多远，以及现在是那时的几倍。
    spread: Signal<Option<(f32, f32)>>,
    /// 缩放过程中整个画面放大到几倍，抬手以后回到 1。
    pub(super) scale: AnimatedValue,
}

impl Pinch {
    pub(super) fn new() -> Self {
        Self {
            spread: signal(None),
            scale: animated_value(1.0),
        }
    }

    /// 手指动了。缩放结束时返回一共放大了几倍。
    pub(super) fn touched(self, event: &TouchEvent) -> Option<f32> {
        let before = self.spread.get_untracked();
        let Some(now) = spread(event) else {
            self.spread.set(None);
            self.scale.set(1.0);
            return before.map(|(_, by)| by);
        };
        let from = before.map_or(now, |(from, _)| from);
        let by = now / from;
        self.spread.set(Some((from, by)));
        self.scale.set(by);
        None
    }
}

/// 正好两根手指按着时，它们隔多远。
fn spread(event: &TouchEvent) -> Option<f32> {
    let lifted = matches!(event.phase, TouchPhase::End | TouchPhase::Cancel);
    let mut down = event
        .points
        .iter()
        .filter(|finger| !(lifted && finger.changed))
        .map(|finger| finger.page);
    let (Some(one), Some(other), None) = (down.next(), down.next(), down.next()) else {
        return None;
    };
    let away = other - one;
    Some(away.x.0.hypot(away.y.0).max(1.0))
}

/// 两根手指落下时认领触摸，外面的滚动就不会跟着动。每一层滚动里面的内容都要认领。
pub(super) fn two_fingers() -> TouchClaim {
    TouchClaim::on_start().ask(|request: &ClaimRequest| {
        if request.event.gesture.active_touches == 2 {
            request.claim();
        }
    })
}

/// 适合手机宽度的排版：正文折行，表格单独左右滑。
pub(super) fn fitted(
    passages: impl Fn() -> Vec<Passage> + 'static,
    size: Signal<f32>,
) -> impl IntoElement {
    let row = move |row: ReadSignal<(usize, Passage)>, _| {
        let mine = row.with_untracked(|(_, passage)| passage.mine);
        let shown = each(
            move || row.with(|(_, passage)| numbered(blocks(&passage.text))),
            |(nth, block): &(usize, Block)| (*nth, block.clone()),
            move |row, _| {
                let (_, block) = row.get_untracked();
                // 和下一段隔开一个像素：正好相接时，复制出来会用制表符把上下两行连成一行。
                view()
                    .pb(px(1.0 / pixel_ratio()))
                    .child(fitted_block(block, mine, size))
            },
        );
        said_or_plain(mine, shown)
    };
    each(move || indexed(passages()), key, row)
}

/// 和 Mac 上一样的排版：不折行，整屏一起左右滑。
pub(super) fn as_on_mac(
    passages: impl Fn() -> Vec<Passage> + 'static,
    size: Signal<f32>,
) -> impl IntoElement {
    let row = move |row: ReadSignal<(usize, Passage)>, _| {
        let mine = row.with_untracked(|(_, passage)| passage.mine);
        let content = text(move || row.with(|(_, passage)| passage.text.clone()));
        let widest = move || row.with(|(_, passage)| widest(&passage.text));
        let count = move || row.with(|(_, passage)| passage.text.split('\n').count());
        let content = mono(content, mine, size).min_h(rows(count, size));
        let content = unwrapped(content, widest, size);
        said_or_plain(mine, view().px(px(side(mine))).child(content))
    };
    // 左右滑到了哪里、按多大的字排的：换了字号以后，屏幕中间还是原来那几列。
    let area = element_ref();
    let seen = signal(ScrollEvent::default());
    let laid_out = signal(size.get_untracked());
    scroll()
        .horizontal()
        .element_ref(&area)
        .test_id("terminal-wide")
        .on_scroll(move |event: &ScrollEvent| seen.set(*event))
        .child(
            view()
                .min_w(relative(1.0))
                .claim_touches(two_fingers())
                .on_layout(move |_: &Bounds<Points>| {
                    let by = size.get_untracked() / laid_out.get_untracked();
                    laid_out.set(size.get_untracked());
                    if by != 1.0 {
                        let seen = seen.get_untracked();
                        let half = seen.size.width / 2.0;
                        let left = (seen.offset.x + half) * by - half;
                        area.scroll_to(point(left, px(0.0)), false);
                    }
                })
                .child(each(move || indexed(passages()), key, row)),
        )
}

/// 从最后一段往前编号：往上翻时新的一页接在上面，下面的几段还是原来的编号，不用重新排。
fn indexed(passages: Vec<Passage>) -> Vec<(usize, Passage)> {
    let count = passages.len();
    let numbers = (0..count).rev();
    numbers.zip(passages).collect()
}

fn key((index, passage): &(usize, Passage)) -> (usize, bool) {
    (*index, passage.mine)
}

/// 用户发的话和“对话”里的气泡同一个颜色，一眼能找到。
fn said_or_plain(mine: bool, content: impl IntoElement) -> AnyElement {
    if !mine {
        return view().child(content).into_element();
    }
    view()
        .test_id("said")
        .mx(px(BUBBLE))
        .py(px(4.0))
        .rounded(px(8.0))
        .bg(move || theme().primary)
        .child(content)
        .into_element()
}

/// 一段里的文字离这一段的边多远。
fn side(mine: bool) -> f32 {
    if mine { SIDE - BUBBLE } else { SIDE }
}

/// 终端文字的样式。
fn mono(content: Text, mine: bool, size: Signal<f32>) -> Text {
    content
        .font_family(FONT.family)
        .text_size(move || px(size.get()))
        .line_height(move || px(line_height(size.get(), pixel_ratio())))
        .text_color(move || {
            if mine {
                theme().primary_foreground
            } else {
                ui::terminal_foreground()
            }
        })
}

/// `count` 列有多宽。
fn columns(count: impl Fn() -> usize + 'static, size: Signal<f32>) -> impl Fn() -> Points {
    move || px(count() as f32 * size.get() / 2.0)
}

/// `count` 行有多高。单独的空行和 iOS 上末尾的空行，文字自己不占高度，要这样占住；
/// 加在文字上，复制出来才也是这么多行。
fn rows(count: impl Fn() -> usize + 'static, size: Signal<f32>) -> impl Fn() -> Points {
    move || px(count() as f32 * line_height(size.get(), pixel_ratio()))
}

/// 不折行的文字，最宽的一行有 `widest` 列。多留一列：有的行恰好和框一样宽时，iOS 会把它往左挪。
fn unwrapped(
    content: Text,
    widest: impl Fn() -> usize + 'static,
    size: Signal<f32>,
) -> impl IntoElement {
    view()
        .min_w(columns(move || widest() + 1, size))
        .child(content.whitespace_nowrap())
}

fn fitted_block(block: Block, mine: bool, size: Signal<f32>) -> AnyElement {
    let mono = move |content: String| mono(text(content), mine, size);
    let row = || view().flex_row().px(px(side(mine)));
    match block {
        Block::Lines(lines) => {
            let count = lines.split('\n').count();
            view()
                .px(px(side(mine)))
                .child(mono(lines).min_h(rows(move || count, size)))
                .into_element()
        }
        // 拆成两段只是为了对齐，复制出来仍是一整行。
        Block::Hanging { lead, rest } => row()
            // 按列数定宽：iOS 量宽度时不算末尾的空格，正文会贴上来。
            .child(
                view()
                    .flex_none()
                    .min_w(columns(
                        {
                            let lead = cells(&lead);
                            move || lead
                        },
                        size,
                    ))
                    .child(mono(lead)),
            )
            .child(mono(rest).continues_text(true).flex_1())
            .into_element(),
        Block::Rule {
            before,
            line,
            after,
        } => {
            // 没有标题就不放空的文字：复制时它会和下一行连成一行。
            let titled = !before.is_empty();
            row()
                .children(titled.then(|| mono(before)))
                .child(
                    mono(line)
                        .continues_text(titled)
                        .flex_1()
                        .number_of_lines(1u32)
                        .text_overflow(EllipsizeMode::Clip),
                )
                .children((!after.is_empty()).then(|| mono(after).continues_text(true)))
                .into_element()
        }
        Block::Table(rows) => {
            let widest = widest(&rows);
            scroll()
                .horizontal()
                .test_id("terminal-table")
                .bg(move || {
                    if mine {
                        theme().primary
                    } else {
                        ui::terminal_raised()
                    }
                })
                .child(
                    view()
                        .px(px(side(mine)))
                        .claim_touches(two_fingers())
                        .child(unwrapped(mono(rows), move || widest, size)),
                )
                .into_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_layout_stays_on_the_line_being_read() {
        // 前一百行折成三行，后一百行各一行。
        let text = [vec!["x".repeat(140); 100], vec!["短行".to_owned(); 100]]
            .concat()
            .join("\n");
        let screen = [Passage { mine: false, text }];
        let layout = |as_on_mac: bool, size: f32| Layout { as_on_mac, size };
        let moved = |place: f32, before: Layout, after: Layout| {
            (moved(&screen, place, before, after, 360.0) * 1000.0).round()
        };
        let (fitted, as_on_mac) = (layout(false, TEXT), layout(true, TEXT));
        assert_eq!(moved(0.75, fitted, as_on_mac), 500.0);
        assert_eq!(moved(0.5, as_on_mac, fitted), 750.0);
        assert_eq!(moved(0.375, fitted, as_on_mac), 250.0);
        // 折行时缩小到长行也放得下，和原样一样高。
        assert_eq!(moved(0.75, fitted, layout(false, 4.0)), 500.0);
        assert_eq!(moved(1.0, fitted, as_on_mac), 1000.0);
        assert_eq!(moved(0.0, fitted, as_on_mac), 0.0);
    }

    #[test]
    fn pinching_stops_at_a_readable_and_a_useful_size() {
        assert_eq!(zoomed(TEXT, 1.5, 2.0), 18.0);
        assert_eq!(zoomed(TEXT, 9.0, 2.0), LARGEST);
        // 对齐到整像素以后也不能出界：缩到最小时，360 宽的手机放得下 142 列。
        for pixels in [2.0, 2.625, 2.75, 3.0, 3.5, 4.0] {
            let smallest = zoomed(TEXT, 0.1, pixels);
            assert!(143.0 * smallest / 2.0 + 2.0 * SIDE <= 360.0, "{pixels}");
            assert!(smallest >= 4.0, "{pixels}");
            assert!(zoomed(TEXT, 9.0, pixels) <= LARGEST, "{pixels}");
        }
        // 三倍屏上 14.5 号的英文是 21.75 个像素宽，改成 22 个。
        assert_eq!(zoomed(14.5, 1.0, 3.0), 44.0 / 3.0);
        assert_eq!(line_height(TEXT, 3.0), 15.0);
        // 15 点是 39.375 像素，取 39 像素。
        assert_eq!(line_height(TEXT, 2.625) * 2.625, 39.0);
    }
}
