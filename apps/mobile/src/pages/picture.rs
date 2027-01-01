//! 全屏看一张图片：双指放大缩小，点一下关闭。

use ch_client::viewing::fitted;
use nsh_base::{button, dialog};
use nsh_core::{
    element::{Dialog, ImageSrc},
    prelude::*,
};

use crate::ui;

/// 最多放大几倍。长截图缩到一屏时很窄，放到这么大也能看清字。
const MAX_ZOOM: f32 = 8.0;

/// 正在全屏看的图片。
#[derive(Clone, Default, PartialEq)]
pub(super) struct Enlarged {
    /// 可以直接显示的 `data:` 地址。
    pub(super) uri: SharedString,
    /// 宽除以高。
    pub(super) ratio: f32,
}

/// 盖住整个屏幕的图片，`close` 在用户要关掉它时调用。
pub(super) fn picture_viewer(shown: Enlarged, close: impl Fn() + Copy + 'static) -> Dialog {
    let Enlarged { uri, ratio } = shown;
    let screen = signal((0.0f32, 0.0f32));
    let size = computed(move || {
        let (width, height) = screen.get();
        fitted(ratio, width, height)
    });
    dialog()
        .label("图片")
        .animation(ModalAnimation::Fade)
        .status_bar(StatusBarStyle::Light)
        .status_bar_translucent(true)
        .on_cancel(close)
        .flex_1()
        .bg(black())
        .child(
            view()
                .flex_1()
                .role(AccessibilityRole::Button)
                .label("关闭图片")
                .on_press(close)
                .child(
                    scroll()
                        .test_id("picture-screen")
                        .flex_1()
                        .zoom_range(1.0, MAX_ZOOM)
                        .center_content(true)
                        .on_layout(move |bounds: &Bounds<Points>| {
                            screen.set((bounds.size.width.0, bounds.size.height.0));
                        })
                        .child(
                            image(ImageSrc::from(uri))
                                .test_id("picture-full")
                                .w(move || px(size.get().0))
                                .h(move || px(size.get().1)),
                        ),
                ),
        )
        .child(
            button()
                .test_id("picture-close")
                .on_press(close)
                .absolute()
                .top(px(0.0))
                .right(px(0.0))
                .mt_safe_area_plus(px(8.0))
                .mr_safe_area_plus(px(12.0))
                .h(px(ui::TOUCH))
                .px(px(18.0))
                .justify_center()
                .rounded_full()
                .bg(black().opacity(0.6))
                .border_1()
                .border_color(white().opacity(0.35))
                .active(|style| style.opacity(0.5))
                .child(
                    text("关闭")
                        .text_size(px(15.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(white()),
                ),
        )
}
