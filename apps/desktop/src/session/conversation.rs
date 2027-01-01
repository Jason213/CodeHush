//! “对话”里的每一行，以及对话里的图片。

use std::collections::BTreeMap;

use ch_client::ConversationRow;
use ch_proto::Speaker;
use nsh_base::{button, text_view, theme};
use nsh_core::{element::ImageSrc, prelude::*};

use super::picture::Enlarged;
use crate::ui::{self, Icon};

/// 对话里点开过的一张图片。
#[derive(Clone, PartialEq)]
pub(super) enum Picture {
    /// 正在向对方要。
    Loading,
    /// 没要到，附原因。
    Failed(String),
    /// 要到了：可以直接显示的 `data:` 地址。
    Ready(SharedString),
}

/// 点开过的图片，按标识。
pub(super) type Pictures = Signal<BTreeMap<String, Picture>>;

/// 对话里的一行。内容变化时整行重建，所以行内不需要绑定信号。
pub(super) fn conversation_row(
    item: ConversationRow,
    pictures: Pictures,
    enlarged: Signal<Option<Enlarged>>,
    view_picture: impl Fn(String) + Clone + 'static,
) -> AnyElement {
    let images = item.images.clone();
    let row = spoken_row(item);
    if images.is_empty() {
        return row;
    }
    view()
        .gap(px(6.0))
        .child(row)
        .child(picture_list(images, pictures, enlarged, view_picture))
        .into_element()
}

/// 一行的文字部分。
fn spoken_row(item: ConversationRow) -> AnyElement {
    match item.speaker {
        Speaker::User => view()
            .pl(px(96.0))
            .child(
                view()
                    .self_end()
                    // 靠右的气泡按内容定宽，不设上限的话，一长串没有空格的文字会把它撑出画面。
                    .max_w_full()
                    .px(px(14.0))
                    .py(px(8.0))
                    .rounded(px(ui::RADIUS_CARD))
                    .bg(move || theme().primary)
                    .child(
                        text(item.text)
                            .text_size(px(14.0))
                            .line_height(px(21.0))
                            .text_color(move || theme().primary_foreground)
                            .selection_color(ui::selection_on_dark()),
                    ),
            )
            .into_element(),
        Speaker::Assistant => view().child(text_view().markdown(item.text)).into_element(),
        Speaker::Tool | Speaker::Unknown => view()
            .flex_row()
            .gap(px(6.0))
            .child(
                view()
                    .pt(px(3.0))
                    .child(ui::glyph(Icon::Right, 11.0, || theme().muted_foreground)),
            )
            .child(
                view()
                    .flex_1()
                    .child(ui::hint(item.text).number_of_lines(3)),
            )
            .into_element(),
    }
}

/// 一行对话下面的图片，点了才去要：一张几百 KB，不在同一个 Wi-Fi 下会花流量。
fn picture_list(
    ids: Vec<String>,
    pictures: Pictures,
    enlarged: Signal<Option<Enlarged>>,
    view_picture: impl Fn(String) + Clone + 'static,
) -> impl IntoElement {
    let several = ids.len() > 1;
    view()
        .gap(px(6.0))
        .children(ids.into_iter().enumerate().map(move |(index, id)| {
            let name = if several {
                format!("查看图片 {}", index + 1)
            } else {
                "查看图片".to_owned()
            };
            picture(name, id, pictures, enlarged, view_picture.clone())
        }))
}

fn picture(
    name: String,
    id: String,
    pictures: Pictures,
    enlarged: Signal<Option<Enlarged>>,
    view_picture: impl Fn(String) + Clone + 'static,
) -> impl IntoElement {
    let ready = {
        let id = id.clone();
        move || {
            pictures.with(|pictures| match pictures.get(&id) {
                Some(Picture::Ready(uri)) => Some(uri.clone()),
                _ => None,
            })
        }
    };
    let loaded = ready.clone();
    // 图片显示出来之前不知道宽高，先按常见的横图占位。
    let ratio = signal(16.0f32 / 9.0);
    when(
        move || loaded().is_some(),
        move || {
            let (ready, tapped) = (ready.clone(), ready.clone());
            button()
                .accessibility_label("全屏看图片")
                .on_press(move || {
                    let uri = untracked(&tapped).unwrap_or_default();
                    let ratio = ratio.get_untracked();
                    enlarged.set(Some(Enlarged { uri, ratio }));
                })
                .w_full()
                .child(
                    image(move || ImageSrc::from(ready().unwrap_or_default()))
                        .test_id("picture")
                        .on_load(move |size: &Size<DevicePixels>| {
                            if size.height.0 > 0 {
                                ratio.set(size.width.0 as f32 / size.height.0 as f32);
                            }
                        })
                        .w_full()
                        .aspect_ratio(move || ratio.get())
                        .rounded(px(ui::RADIUS_ROW))
                        .border_1()
                        .border_color(move || theme().border),
                )
        },
    )
    .otherwise(move || {
        let (label_id, name) = (id.clone(), name.clone());
        let (id, view_picture) = (id.clone(), view_picture.clone());
        ui::text_button(
            move || {
                pictures.with(|pictures| match pictures.get(&label_id) {
                    Some(Picture::Loading) => "正在读取图片…".to_owned(),
                    Some(Picture::Failed(reason)) => format!("{reason}，点这里重试"),
                    _ => name.clone(),
                })
            },
            ui::mint,
            move || view_picture(id.clone()),
        )
        .test_id("view-picture")
        .self_start()
        // 按钮自己有内边距，往左让出来，文字才和正文对齐。
        .ml(px(-8.0))
    })
}

/// 会话正在等确认时，对话下面的提示，点了转到终端。
pub(super) fn waiting_banner(on_press: impl Fn() + 'static) -> impl IntoElement {
    button()
        .test_id("go-terminal")
        .on_press(on_press)
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .px(px(14.0))
        .py(px(10.0))
        .rounded(px(ui::RADIUS_CARD))
        .bg(ui::waiting_surface)
        .border_1()
        .border_color(move || ui::waiting().opacity(0.35))
        .active(|style| style.opacity(0.7))
        .child(ui::glyph(Icon::Terminal, 18.0, ui::waiting))
        .child(
            view()
                .flex_1()
                .child(ui::body("这个会话正在等你确认，点这里到“终端”查看并答复。")),
        )
}
