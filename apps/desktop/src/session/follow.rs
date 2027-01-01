//! 画面跟不跟着新内容走：停在最下面时跟着，往上翻着看的时候不动，上面多出内容时也停在原处。

use ch_client::viewing::still_at_end;
use nsh_core::prelude::*;

/// 离最下面不到这么远就算停在最下面。
const END_SLACK: f32 = 48.0;

/// 一块能滚动的内容。这里记的都不直接画出来，所以不用信号。
#[derive(Clone, Copy)]
pub(super) struct Follow {
    pub(super) area: ElementRef,
    /// 用户停在最下面。
    pub(super) at_end: Stored<bool>,
    /// 画面上沿离内容顶部多远。
    pub(super) offset: Stored<Points>,
    /// 内容上次排版的高度。
    height: Stored<Points>,
    /// 画面的大小。
    viewport: Stored<Size<Points>>,
    /// 下一次高度变化是因为上面多了内容。
    pub(super) grew: Stored<bool>,
    /// 用户正选着一段文字。
    pub(super) selecting: Stored<bool>,
    /// 内容排好以后，画面中间要对着全部内容的几分之几。用户自己滚动以后就不算了。
    place: Stored<Option<f32>>,
}

impl Follow {
    pub(super) fn new() -> Self {
        Self {
            area: element_ref(),
            at_end: stored(true),
            offset: stored(px(0.0)),
            height: stored(px(0.0)),
            viewport: stored(Size::default()),
            grew: stored(false),
            selecting: stored(false),
            place: stored(None),
        }
    }

    /// 换了一种内容来看，从最新的看起。
    pub(super) fn restart(self) {
        self.at_end.replace(true);
        self.offset.replace(px(0.0));
        self.height.replace(px(0.0));
        self.grew.replace(false);
        self.selecting.replace(false);
        self.place.replace(None);
    }

    /// 要换一种排版了，内容会变高或变矮：排好以后仍然停在眼前这几行。
    ///
    /// `moved` 由画面中间现在的位置和画面的宽度，算出同一行换了排版以后的位置，都是全部内容的几分之几。
    pub(super) fn reflow(self, moved: impl FnOnce(f32, f32) -> f32) {
        let (height, viewport) = (self.height.get(), self.viewport.get());
        let middle = self.offset.get() + viewport.height / 2.0;
        let seen = height > px(0.0) && !self.at_end.get();
        self.place
            .replace(seen.then(|| moved(middle / height, viewport.width.0)));
    }

    /// 用户自己滚动了，不用再回到换排版之前看的地方。两种排版一样高时不会重新排，记着的位置还在。
    pub(super) fn moved_by_hand(self) {
        self.place.replace(None);
    }

    /// 选区变了，没有选中的文字时是取消了选择。
    pub(super) fn selected(self, event: &TextSelectionEvent) {
        self.selecting.replace(!event.text.is_empty());
    }

    /// 放掉选区，画面接着更新。
    pub(super) fn deselect(self) {
        self.selecting.replace(false);
        self.area.clear_selection();
    }

    /// 画面的大小变了(拖动窗口、输入框变高)：原来停在最下面的，仍然停在最下面。
    pub(super) fn resized(self, bounds: &Bounds<Points>) {
        let before = self.viewport.get();
        self.viewport.replace(bounds.size);
        if before.height != bounds.size.height && self.at_end.get() {
            self.to_end();
        }
    }

    /// 内容的高度变了，已经排好版。`joined` 是屏幕上接着几页：下面的都不变，变高总是因为上面接了内容，
    /// 而且要分几次排完，所以每次都按差值挪，眼前的几行不动。
    pub(super) fn laid_out(self, bounds: &Bounds<Points>, joined: bool) {
        let added = bounds.size.height - self.height.get();
        self.height.replace(bounds.size.height);
        // 内容变短时画面会被带回来，这不算滚动，没有通知。
        let furthest = (bounds.size.height - self.viewport.get().height).max(px(0.0));
        self.offset.replace(self.offset.get().min(furthest));
        if let Some(place) = self.place.get() {
            self.place.replace(None);
            let half = self.viewport.get().height / 2.0;
            let top = bounds.size.height * place - half;
            self.area.scroll_to(point(px(0.0), top.max(px(0.0))), false);
        } else if joined || self.grew.get() {
            self.grew.replace(false);
            // 按差值挪，不打断正在进行的滚动和惯性。
            self.area.scroll_by(point(px(0.0), added));
        } else if self.at_end.get() && !self.selecting.get() {
            self.to_end();
        }
    }

    /// 是不是没法再往上滚、因而等不到“滚近顶部”：内容不满一屏，或已经在最上面。
    ///
    /// 还没排版时不算；跟着最新内容走时位置可能还没更新，只看高度。
    pub(super) fn stuck_at_top(self) -> bool {
        let (height, viewport) = (self.height.get(), self.viewport.get().height);
        let on_top = !self.at_end.get() && self.offset.get() <= px(0.0);
        height > px(0.0) && viewport > px(0.0) && (height <= viewport || on_top)
    }

    /// 立刻滚到最下面，之后继续跟着走。
    pub(super) fn to_end(self) {
        self.place.replace(None);
        self.at_end.replace(true);
        self.area.scroll_to_end(false);
    }

    /// 往上或往下翻将近一屏，留几行接得上。返回翻之前是不是已经在最上面。
    pub(super) fn page(self, up: bool) -> bool {
        let step = self.viewport.get().height * 0.9;
        let on_top = self.offset.get() <= px(0.0);
        self.area
            .scroll_by(point(px(0.0), if up { -step } else { step }));
        on_top
    }

    /// 画面滚动了；返回是不是该加载更早的内容了：正在往上滚，并且离顶部不到一屏。
    pub(super) fn scrolled(self, event: &ScrollEvent) -> bool {
        let before = self.offset.get();
        self.offset.replace(event.offset.y);
        self.at_end.replace(still_at_end(
            self.at_end.get(),
            near_end(event),
            before.0,
            event.offset.y.0,
        ));
        event.offset.y < before && event.offset.y <= event.size.height && !near_end(event)
    }
}

/// 画面是不是停在最下面。
pub(super) fn near_end(event: &ScrollEvent) -> bool {
    let left = event.content_size.height - event.size.height - event.offset.y;
    left <= px(END_SLACK)
}
