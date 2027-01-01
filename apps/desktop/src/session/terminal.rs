//! 终端画面怎么排：平时和那台 Mac 上一样，放不下的左右滚动；也可以按这边的宽度折行。

use ch_client::{
    layout::{self, Block, blocks, cells, numbered, widest},
    screen::Passage,
};
use nsh_base::theme;
use nsh_core::{
    EllipsizeMode,
    element::{FontAsset, asset},
    prelude::*,
};

use crate::ui;

/// 终端用的等宽字体，随应用带，和手机端是同一份：英文正好是中文的一半宽，框线和 agent 用的符号都齐。
const FONT: FontAsset = asset!("IosevkaFixed-Regular.ttf");
/// 终端文字的字号。
const TEXT: f32 = 12.0;
/// 字号最小和最大到多少。
const SIZES: (f32, f32) = (8.0, 24.0);
/// 字体里框线的高度是字号的多少倍。
const LEADING: f32 = 1.25;
/// 文字离左右两边多远。
const SIDE: f32 = 16.0;
/// 自己发的话的底色离左右两边多远。里外留白加起来和别的行一样，文字才对得齐。
const BUBBLE: f32 = 8.0;

/// 放大了 `zoom` 档的字号，`pixels` 是屏幕上每个点有几个像素。
///
/// 一档是英文字宽的一个像素：系统按整像素排字，不然中文和英文的宽度对不上，表格的竖线会歪。
fn text_size(zoom: i32, pixels: f32) -> f32 {
    // 英文字宽是字号的一半，这里按它有几个像素来算。
    let half = pixels / 2.0;
    let (least, most) = ((SIZES.0 * half).ceil(), (SIZES.1 * half).floor());
    ((TEXT * half).round() + zoom as f32).clamp(least, most) / half
}

/// `size` 号的字每行多高，不能比框线高，不然竖线上下连不起来。
///
/// 也取整数个像素：不是整数时，上下两段会重叠不到一个像素，复制时就被当成同一行。
fn line_height(size: f32, pixels: f32) -> f32 {
    ((size * LEADING).floor() * pixels).floor() / pixels
}

/// 用哪种排版，多大的字。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Layout {
    pub(super) wrapped: bool,
    pub(super) size: f32,
}

impl Layout {
    /// 当前屏幕上放大了 `zoom` 档的排版。
    pub(super) fn new(wrapped: bool, zoom: i32) -> Self {
        let size = text_size(zoom, pixel_ratio());
        Self { wrapped, size }
    }

    /// 画面宽 `width` 时一行放得下多少列；不折行时为空。
    pub(super) fn columns(self, width: f32) -> Option<usize> {
        let columns = ((width - 2.0 * SIDE) / (self.size / 2.0)).max(1.0) as usize;
        self.wrapped.then_some(columns)
    }
}

/// 换了排版以后画面中间那一行在哪里，见 [`layout::moved`]。`width` 是画面的宽度。
pub(super) fn moved(
    passages: &[Passage],
    place: f32,
    before: Layout,
    after: Layout,
    width: f32,
) -> f32 {
    layout::moved(passages, place, before.columns(width), after.columns(width))
}

/// 按这边的宽度折行，表格单独左右滚动。
pub(super) fn wrapped(
    passages: impl Fn() -> Vec<Passage> + 'static,
    size: Memo<f32>,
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
                    .child(wrapped_block(block, mine, size))
            },
        );
        said_or_plain(mine, shown)
    };
    each(move || indexed(passages()), key, row)
}

/// 和那台 Mac 上一样的排版：不折行，整屏一起左右滚动。
pub(super) fn as_is(
    passages: impl Fn() -> Vec<Passage> + 'static,
    size: Memo<f32>,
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
    scroll()
        .horizontal()
        .test_id("terminal-wide")
        .child(
            view()
                .min_w(relative(1.0))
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
        .rounded(px(ui::RADIUS_ROW))
        .bg(move || theme().primary)
        .child(content)
        .into_element()
}

/// 一段里的文字离这一段的边多远。
fn side(mine: bool) -> f32 {
    if mine { SIDE - BUBBLE } else { SIDE }
}

/// 终端文字的样式。
fn mono(content: Text, mine: bool, size: Memo<f32>) -> Text {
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
fn columns(count: impl Fn() -> usize + 'static, size: Memo<f32>) -> impl Fn() -> Points {
    move || px(count() as f32 * size.get() / 2.0)
}

/// `count` 行有多高。单独的空行自己不占高度，要这样占住；加在文字上，复制出来才也是这么多行。
fn rows(count: impl Fn() -> usize + 'static, size: Memo<f32>) -> impl Fn() -> Points {
    move || px(count() as f32 * line_height(size.get(), pixel_ratio()))
}

/// 不折行的文字，最宽的一行有 `widest` 列。多留一列，免得取整以后恰好放不下。
fn unwrapped(
    content: Text,
    widest: impl Fn() -> usize + 'static,
    size: Memo<f32>,
) -> impl IntoElement {
    view()
        .min_w(columns(move || widest() + 1, size))
        .child(content.whitespace_nowrap())
}

fn wrapped_block(block: Block, mine: bool, size: Memo<f32>) -> AnyElement {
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
        Block::Hanging { lead, rest } => {
            let indent = cells(&lead);
            row()
                .child(
                    view()
                        .flex_none()
                        .min_w(columns(move || indent, size))
                        .child(mono(lead)),
                )
                .child(mono(rest).continues_text(true).flex_1())
                .into_element()
        }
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
        Block::Table(table) => {
            let widest = widest(&table);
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
                .child(view().px(px(side(mine))).child(unwrapped(
                    mono(table),
                    move || widest,
                    size,
                )))
                .into_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_zoom_step_keeps_the_letters_on_whole_pixels() {
        assert_eq!(text_size(0, 2.0), 12.0);
        assert_eq!(text_size(1, 2.0), 13.0);
        // 普通屏幕上一档是两号，奇数号的英文宽度不是整数个像素。
        assert_eq!(text_size(1, 1.0), 14.0);
        assert_eq!(text_size(-9, 2.0), 8.0);
        assert_eq!(text_size(99, 2.0), 24.0);
        assert_eq!(line_height(13.0, 2.0), 16.0);
    }

    #[test]
    fn only_the_wrapped_layout_counts_columns() {
        let layout = |wrapped| Layout {
            wrapped,
            size: 12.0,
        };
        assert_eq!(layout(true).columns(632.0), Some(100));
        assert_eq!(layout(false).columns(632.0), None);
    }
}
