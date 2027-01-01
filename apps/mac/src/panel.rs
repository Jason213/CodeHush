//! 主窗口：左边选分类，右边一次只显示一类。每一类的内容在各自的文件里，外观见 `ui`。

use nsh_base::{button, theme, title_bar};
use nsh_core::{element::AdaptiveColor, prelude::*};

use crate::{
    general,
    microphone::{self, Readiness},
    phones::{self, Pairing},
    sessions, state,
    ui::{self, Icon},
    web,
};

/// 左边一栏的宽度。
const SIDEBAR: f32 = 168.0;
/// 顶上一条的高度，系统的窗口按钮和每一页的标题都在这里。
pub(crate) const HEADER: f32 = 52.0;

/// 左边的一个分类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Page {
    /// 已配对的手机、配对和手机的权限。
    Phones,
    /// cmux 和新建会话用的命令。
    Sessions,
    /// 虚拟麦克风和说话快捷键。
    Microphone,
    /// 给浏览器用的网页版。
    Web,
    /// 开机和休眠。
    General,
}

impl Page {
    const ALL: [Self; 5] = [
        Self::Phones,
        Self::Sessions,
        Self::Microphone,
        Self::Web,
        Self::General,
    ];

    fn title(self) -> &'static str {
        match self {
            Self::Phones => "手机",
            Self::Sessions => "会话",
            Self::Microphone => "麦克风",
            Self::Web => "网页版",
            Self::General => "通用",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Phones => Icon::Phone,
            Self::Sessions => Icon::Terminal,
            Self::Microphone => Icon::Mic,
            Self::Web => Icon::Globe,
            Self::General => Icon::Gear,
        }
    }

    fn test_id(self) -> &'static str {
        match self {
            Self::Phones => "page-phones",
            Self::Sessions => "page-sessions",
            Self::Microphone => "page-microphone",
            Self::Web => "page-web",
            Self::General => "page-general",
        }
    }

    /// 这一类里有没有要用户处理的事。
    fn needs_attention(self, ready: Readiness) -> bool {
        match self {
            Self::Phones | Self::General => false,
            Self::Sessions => !sessions::cmux_ready(),
            Self::Microphone => !ready.complete(),
            Self::Web => web::blocked(),
        }
    }
}

/// 左边的一行。要处理的事用橙点提示，读屏时说出来。
fn page_row(page: Page, shown: Signal<Page>, ready: Readiness) -> impl IntoElement {
    let selected = move || shown.get() == page;
    let ink = move || {
        if selected() {
            theme().primary_foreground
        } else {
            theme().foreground
        }
    };
    button()
        .test_id(page.test_id())
        .accessibility_label(move || {
            let title = page.title();
            SharedString::from(if page.needs_attention(ready) {
                format!("{title}，需要处理")
            } else {
                title.to_owned()
            })
        })
        .selected(selected)
        .on_press(move || shown.set(page))
        .flex_row()
        .items_center()
        .gap(px(9.0))
        .mx(px(8.0))
        .px(px(10.0))
        .h(px(34.0))
        .rounded(px(9.0))
        .bg(move || {
            if selected() {
                theme().primary
            } else {
                AdaptiveColor::TRANSPARENT
            }
        })
        .hover(move |style| {
            style.bg(move || {
                if selected() {
                    theme().primary
                } else {
                    theme().accent
                }
            })
        })
        .active(|style| style.opacity(0.7))
        .child(ui::glyph(page.icon(), 16.0, ink))
        .child(
            text(page.title())
                .flex_1()
                .text_size(px(14.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(ink),
        )
        .child(when(
            move || page.needs_attention(ready),
            // 选中时底色变深，橙点外面留一圈浅色才看得清。
            move || {
                view()
                    .test_id(&format!("{}-attention", page.test_id()))
                    .p(px(2.0))
                    .rounded(px(6.0))
                    .bg(move || {
                        if selected() {
                            theme().primary_foreground
                        } else {
                            AdaptiveColor::TRANSPARENT
                        }
                    })
                    .child(ui::dot(ui::attention))
            },
        ))
}

/// 左边最下面的一行：现在有几台手机连着。
fn summary() -> impl IntoElement {
    let online = || {
        phones::devices()
            .iter()
            .filter(|device| device.online)
            .count()
    };
    let label = move || match (phones::devices().len(), online()) {
        (0, _) => "还没有配对手机".to_owned(),
        (_, 0) => "手机不在线".to_owned(),
        (_, online) => format!("{online} 台手机在线"),
    };
    view()
        .flex_row()
        .items_center()
        .gap(px(7.0))
        .px(px(18.0))
        .pb(px(16.0))
        .child(ui::dot(move || {
            if online() > 0 {
                ui::mint()
            } else {
                theme().muted_foreground
            }
        }))
        .child(ui::hint(label).test_id("summary"))
}

fn sidebar(shown: Signal<Page>, ready: Readiness) -> impl IntoElement {
    view()
        .w(px(SIDEBAR))
        .bg(move || theme().secondary)
        .border_r_1()
        .border_color(move || theme().border)
        .child(title_bar().h(px(HEADER)))
        .child(
            text("轻码")
                .px(px(18.0))
                .pb(px(10.0))
                .text_size(px(18.0))
                .font_weight(FontWeight::BOLD)
                .text_color(move || theme().foreground),
        )
        .child(view().gap(px(2.0)).child(each(
            || {
                Page::ALL
                    .into_iter()
                    .filter(|page| *page != Page::Web || web::included())
                    .collect::<Vec<_>>()
            },
            |page: &Page| *page as u8,
            move |page, _| page_row(page.get_untracked(), shown, ready),
        )))
        .child(view().flex_1())
        .child(summary())
}

/// 右边：标题和选中的那一类。换分类时整块重建，没录完的快捷键随之停下，没保存的输入随之保存。
fn detail(shown: Signal<Page>, pairing: Signal<Pairing>, ready: Readiness) -> impl IntoElement {
    let window = Owner::current();
    let failure = signal(None::<String>);
    view().flex_1().child(each(
        move || [shown.get()],
        |page: &Page| *page as u8,
        move |page, _| {
            let page = page.get_untracked();
            view()
                .flex_1()
                .child(
                    title_bar()
                        .h(px(HEADER))
                        .items_center()
                        .px(px(24.0))
                        .child(
                            text(page.title())
                                .flex_1()
                                .text_size(px(17.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(move || theme().foreground),
                        )
                        .child(when(
                            move || page == Page::Phones && !phones::devices().is_empty(),
                            move || phones::pair_button(pairing),
                        )),
                )
                .child(scroll().flex_1().child(match page {
                    Page::Phones => phones::page(window, pairing, failure).into_element(),
                    Page::Sessions => sessions::page().into_element(),
                    Page::Microphone => microphone::page(ready).into_element(),
                    Page::Web => web::page().into_element(),
                    Page::General => general::page().into_element(),
                }))
        },
    ))
}

/// 还没有内容可显示时，窗口中间的一句话。
fn notice(message: impl IntoReactive<SharedString>) -> impl IntoElement {
    view().flex_1().child(title_bar().h(px(HEADER))).child(
        view()
            .flex_1()
            .items_center()
            .justify_center()
            .child(ui::hint(message)),
    )
}

/// 主窗口的内容。`shown` 是选中的分类，菜单栏里的入口也会改它。
pub(crate) fn panel(shown: Signal<Page>, pairing: Signal<Pairing>) -> impl IntoElement {
    // 关窗口时开着的配对对话框，重新打开窗口后不再出现。
    cleanup(move || pairing.set(Pairing::Hidden));
    view()
        .flex_1()
        .bg(move || theme().background)
        .child(
            when(
                || state::fatal().is_some(),
                || notice(|| state::fatal().unwrap_or_default()),
            )
            .otherwise(move || {
                when(
                    || state::host().is_some(),
                    move || {
                        let ready = Readiness::watch();
                        view()
                            .flex_1()
                            .flex_row()
                            .child(sidebar(shown, ready))
                            .child(detail(shown, pairing, ready))
                    },
                )
                .otherwise(|| notice("正在启动…"))
            }),
        )
        .child(when(
            move || matches!(pairing.get(), Pairing::Ready { .. }),
            move || phones::pairing_dialog(pairing),
        ))
}
