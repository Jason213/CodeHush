//! 新建工作区时选目录：先给最近用过的和它们旁边的文件夹，也可以搜索、输入路径，或到“选择目录”页逐级找。

use ch_client::folders::{Choices, Folder, Folders, Listing, Shown, short};
use ch_proto::{Request, Response};
use nsh_base::{button, input, nav_page, theme};
use nsh_core::{element::NavPage, prelude::*};

use super::create::path_tail;
use crate::{
    nav, state,
    ui::{self, Icon},
};

/// 新建页上最多列出几个旁边的文件夹。再多就看不到下面的“名称”了，其余的到“选择目录”页看。
const NEARBY_SHOWN: usize = 8;

/// 选中的目录。“选择目录”页选好以后要交回新建页，所以放在两个页面之外。
#[derive(Clone, Default, PartialEq)]
struct Picked(Option<String>);

/// 选中的目录，绝对路径。
pub(super) fn picked() -> Option<String> {
    global::<Picked>().with(|picked| picked.0.clone())
}

/// 换掉选中的目录；空表示没有选。
pub(super) fn pick(path: Option<String>) {
    global::<Picked>().set(Picked(path));
}

/// 向 Mac 要一个文件夹里的内容，结果交给 `done`；失败时给出可以直接显示的原因。
fn read(path: Option<String>, done: impl FnOnce(Result<Folders, String>) + 'static) {
    state::call(Request::ListFolders { path }, move |result| {
        done(match result {
            Ok(Response::Folders {
                path,
                names,
                more,
                home,
                recent,
            }) => Ok(Folders {
                home,
                recent,
                place: Some(Listing { path, names, more }),
            }),
            Ok(Response::Error { message, .. }) => Err(message),
            Ok(_) => Err("Mac 返回了无法识别的应答".to_owned()),
            Err(reason) => Err(reason),
        });
    });
}

/// 一组文件夹上面的说明。
fn caption(label: impl IntoReactive<SharedString>) -> impl IntoElement {
    view()
        .px_1()
        .pt_3()
        .pb(px(6.0))
        .child(ui::hint(label).number_of_lines(1))
}

/// 一个文件夹：点一下选中，选中的带对勾。`detail` 是名称下面的路径，`enter` 是要不要带“进去看里面”的箭头。
fn folder_row(
    test_id: String,
    folder: Folder,
    detail: Option<impl Fn() -> String + 'static>,
    enter: bool,
) -> impl IntoElement {
    let Folder { path, name } = folder;
    let selected = {
        let path = path.clone();
        move || picked().as_deref() == Some(path.as_str())
    };
    let (checked, tinted) = (selected.clone(), selected.clone());
    let (target, inside) = (path.clone(), path);
    let label = format!("进入 {name}");
    view()
        .flex_row()
        .items_center()
        .child(
            button()
                .test_id(&test_id)
                .selected(selected)
                .on_press(move || pick(Some(target.clone())))
                .flex_1()
                .flex_row()
                .items_center()
                .gap_3()
                .px_4()
                .py_2()
                .min_h(px(48.0))
                .active(|style| style.bg(move || theme().accent))
                .child(ui::glyph(Icon::Folder, 20.0, move || {
                    if tinted() {
                        ui::mint()
                    } else {
                        theme().muted_foreground
                    }
                }))
                .child(
                    view()
                        .flex_1()
                        .gap(px(1.0))
                        .child(
                            text(name)
                                .number_of_lines(1)
                                .text_size(px(16.0))
                                .text_color(move || theme().foreground),
                        )
                        .child(detail.map(|detail| ui::hint(detail).number_of_lines(1))),
                )
                .child(when(checked, || ui::glyph(Icon::Check, 18.0, ui::mint))),
        )
        .child(enter.then(|| {
            button()
                .accessibility_label(label)
                .test_id(&format!("enter-{test_id}"))
                .on_press(move || {
                    nav::push(nav::Route::Folders {
                        start: Some(inside.clone()),
                    });
                })
                .w(px(52.0))
                .min_h(px(48.0))
                .items_center()
                .justify_center()
                .border_l_1()
                .border_color(move || theme().border)
                .active(|style| style.bg(move || theme().accent))
                .child(ui::glyph(Icon::Right, 18.0, || theme().muted_foreground))
        }))
}

/// 一组带路径的文件夹。`test_id` 给出每一行的测试标识。
fn folder_card(
    folders: Signal<Folders>,
    rows: impl Fn() -> Vec<Folder> + 'static,
    test_id: fn(&Folder) -> String,
) -> impl IntoElement {
    ui::card().child(each(
        rows,
        |folder: &Folder| folder.path.clone(),
        move |folder, index| {
            let folder = folder.get_untracked();
            let path = folder.path.clone();
            let detail = move || path_tail(&folders.with(|folders| short(&path, &folders.home)));
            view()
                .child(when(move || index.get() > 0, ui::divider))
                .child(folder_row(test_id(&folder), folder, Some(detail), false))
        },
    ))
}

/// 选目录的那一组控件：搜索框，下面是可以选的文件夹。`query` 是搜索框里的文字，`folders` 放 Mac 列出来的内容。
pub(super) fn picker(query: Signal<String>, folders: Signal<Folders>) -> impl IntoElement {
    if untracked(state::folders_supported) {
        // 问不到时还有现有工作区的目录可选，也可以输入路径，不用报错。
        read(None, move |listed| {
            if let Ok(listed) = listed {
                folders.set(listed);
            }
        });
    }
    let choices = move || {
        let snapshot = state::snapshot();
        folders.with(|folders| {
            query.with(|query| {
                folders.choices(
                    snapshot.as_deref(),
                    query,
                    picked().as_deref(),
                    NEARBY_SHOWN,
                )
            })
        })
    };
    let found = move || match choices() {
        Choices::Found(found) => Some(found),
        _ => None,
    };
    let shown = move || match choices() {
        Choices::Browse(shown) => Some(shown),
        _ => None,
    };
    let group = move |rows: fn(Shown) -> Vec<Folder>| move || shown().map(rows).unwrap_or_default();
    let elsewhere = group(|shown| shown.elsewhere.into_iter().collect());
    let recent = group(|shown| shown.recent);
    let nearby = group(|shown| shown.nearby);

    let search = view()
        .flex_row()
        .items_center()
        .gap_2()
        .px(px(14.0))
        .bg(move || theme().card)
        .border_1()
        .border_color(move || theme().border)
        .rounded(px(ui::RADIUS_CARD))
        .child(ui::glyph(Icon::Search, 18.0, || theme().muted_foreground))
        .child(
            input()
                .test_id("typed-directory")
                .value(move || query.get())
                .on_change(move |text: &str| {
                    query.set(text.to_owned());
                    if !text.trim().is_empty() {
                        pick(None);
                    }
                })
                .placeholder("搜索，或输入路径")
                .placeholder_color(ui::placeholder)
                .flex_1()
                .min_h(px(ui::TOUCH))
                .text_size(px(16.0))
                .text_color(move || theme().foreground),
        );
    let results = move || {
        view()
            .pt_3()
            .child(folder_card(
                folders,
                move || found().unwrap_or_default(),
                |folder| format!("found-{}", folder.name),
            ))
            .child(when(
                move || found().is_some_and(|found| found.is_empty()),
                || {
                    view().px_1().child(ui::hint(
                        "没有找到。可以输入完整的路径，如 ~/project/demo。",
                    ))
                },
            ))
    };
    let beside = move || {
        folders.with(|folders| {
            folders.place.as_ref().map_or_else(String::new, |place| {
                format!(
                    "{} 里的其他文件夹",
                    path_tail(&short(&place.path, &folders.home))
                )
            })
        })
    };
    let nearby_card = move || {
        ui::card()
            .child(each(
                nearby,
                |folder: &Folder| folder.path.clone(),
                move |folder, _| {
                    let folder = folder.get_untracked();
                    let test_id = format!("near-{}", folder.name);
                    view()
                        .child(folder_row(test_id, folder, None::<fn() -> String>, true))
                        .child(ui::divider())
                },
            ))
            .child(
                button()
                    .test_id("browse-folders")
                    .on_press(move || {
                        let start = folders.with_untracked(|folders| {
                            folders.place.as_ref().map(|place| place.path.clone())
                        });
                        nav::push(nav::Route::Folders { start });
                    })
                    .flex_row()
                    .items_center()
                    .px_4()
                    .min_h(px(48.0))
                    .active(|style| style.bg(move || theme().accent))
                    .child(
                        text(move || {
                            if shown().is_some_and(|shown| shown.more) {
                                "查看更多，或浏览其他位置…"
                            } else {
                                "浏览其他位置…"
                            }
                        })
                        .flex_1()
                        .text_size(px(15.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(ui::mint),
                    )
                    .child(ui::glyph(Icon::Right, 18.0, || theme().muted_foreground)),
            )
    };
    let browse = move || {
        view()
            .child(when(
                move || !elsewhere().is_empty(),
                move || {
                    view()
                        .child(caption("已选"))
                        .child(folder_card(folders, elsewhere, |_| {
                            "picked-folder".to_owned()
                        }))
                },
            ))
            .child(when(
                move || !recent().is_empty(),
                move || {
                    view()
                        .test_id("recent-folders")
                        .child(caption("最近用过"))
                        .child(folder_card(folders, recent, |folder| {
                            format!("dir-{}", folder.name)
                        }))
                },
            ))
            .child(when(state::folders_supported, move || {
                view()
                    .child(
                        when(move || !nearby().is_empty(), move || caption(beside))
                            .otherwise(|| view().h(px(12.0))),
                    )
                    .child(nearby_card())
            }))
    };
    view()
        .child(search)
        .child(when(move || found().is_some(), results))
        .child(when(move || shown().is_some(), browse))
}

/// “选择目录”页：从 `start` 开始逐级找，选好后回到新建页。
pub(crate) fn folders(start: Option<String>) -> NavPage {
    let shown = signal(Folders::default());
    // 正在等第几次读取的结果。接连点几下时只认最后一次。
    let asked = signal(0_u32);
    let waiting = signal(false);
    let notice = signal(None::<String>);
    let enter = move |path: Option<String>| {
        let turn = asked.get_untracked() + 1;
        asked.set(turn);
        waiting.set(true);
        notice.set(None);
        read(path, move |listed| {
            if asked.get_untracked() != turn {
                return;
            }
            waiting.set(false);
            match listed {
                Ok(listed) => shown.set(listed),
                Err(reason) => notice.set(Some(reason)),
            }
        });
    };
    enter(start);

    let place = move || shown.with(|shown| shown.place.clone());
    let parent = move || place().and_then(|place| place.parent().map(str::to_owned));
    let here = move || {
        shown.with(|shown| {
            let place = shown.place.as_ref();
            place.map_or_else(String::new, |place| short(&place.path, &shown.home))
        })
    };
    let top = view()
        .flex_row()
        .items_center()
        .gap_3()
        .px_4()
        .min_h(px(ui::TOUCH))
        .child(when(
            move || parent().is_some(),
            move || {
                button()
                    .test_id("folder-up")
                    .on_press(move || enter(parent()))
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .min_h(px(ui::TOUCH))
                    .active(|style| style.opacity(0.5))
                    .child(ui::glyph(Icon::Up, 18.0, ui::mint))
                    .child(
                        text("上一级")
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ui::mint),
                    )
            },
        ))
        .child(
            text(move || {
                if waiting.get() {
                    "正在读取…".to_owned()
                } else {
                    path_tail(&here())
                }
            })
            .test_id("folder-here")
            .flex_1()
            .number_of_lines(1)
            .text_size(px(14.0))
            .text_right()
            .text_color(move || theme().foreground),
        );
    // 按所在的文件夹重建：进到另一个文件夹时从头看起，不留在上一个滚到的地方。
    let list = each(
        move || place().into_iter().collect::<Vec<_>>(),
        |place: &Listing| place.path.clone(),
        move |place, _| {
            let place = place.get_untracked();
            let (empty, more) = (place.names.is_empty(), place.more);
            let rows = place.folders();
            // 搜索时键盘开着，点一下文件夹就要生效。
            scroll()
                .flex_1()
                .keyboard_taps(KeyboardTaps::Handled)
                .child(
                    view()
                        .px_4()
                        .pb_4()
                        .child(ui::card().child(each(
                            move || rows.clone(),
                            |folder: &Folder| folder.path.clone(),
                            move |folder, index| {
                                let Folder { path, name } = folder.get_untracked();
                                view()
                                    .child((index.get_untracked() > 0).then(ui::divider))
                                    .child(
                                        button()
                                            .test_id(&format!("folder-{name}"))
                                            .on_press(move || enter(Some(path.clone())))
                                            .flex_row()
                                            .items_center()
                                            .gap_3()
                                            .px_4()
                                            .min_h(px(48.0))
                                            .active(|style| style.bg(move || theme().accent))
                                            .child(ui::glyph(Icon::Folder, 20.0, || {
                                                theme().muted_foreground
                                            }))
                                            .child(
                                                text(name)
                                                    .flex_1()
                                                    .number_of_lines(1)
                                                    .text_size(px(16.0))
                                                    .text_color(move || theme().foreground),
                                            )
                                            .child(ui::glyph(Icon::Right, 18.0, || {
                                                theme().muted_foreground
                                            })),
                                    )
                            },
                        )))
                        .child(empty.then(|| view().px_1().child(ui::hint("里面没有别的文件夹。"))))
                        .child(more.then(|| {
                            view().px_1().pt_2().child(ui::hint(
                                "文件夹太多，没有列全。没有要找的，就返回上一页输入路径。",
                            ))
                        })),
                )
        },
    );
    let choose = move || {
        pick(place().map(|place| place.path));
        nav::pop();
    };
    let label = move || {
        let here = here();
        let name = here.rsplit('/').next().filter(|name| !name.is_empty());
        SharedString::from(match name {
            Some(name) => format!("用 {name} 这个目录"),
            None => "用这个目录".to_owned(),
        })
    };

    nav_page()
        .title("选择目录")
        .header(ui::header("选择目录"))
        .header_style_with(ui::header_colors)
        .header_shadow_visible(false)
        .child(
            view()
                .flex_1()
                .bg(move || theme().background)
                .child(top)
                .child(view().flex_1().child(list))
                .child(when(
                    move || notice.with(Option::is_some),
                    move || {
                        view().px_4().pt_2().child(
                            text(move || notice.get().unwrap_or_default())
                                .test_id("folder-notice")
                                .text_size(px(13.0))
                                .text_color(move || theme().destructive),
                        )
                    },
                ))
                .child(
                    view()
                        .px_4()
                        .pt_3()
                        .pb_safe_area_plus(px(8.0))
                        .child(ui::primary_button(
                            None,
                            label,
                            // 还在读的时候，按钮上写的仍是上一个文件夹。
                            move || waiting.get() || place().is_none(),
                            choose,
                        )),
                ),
        )
}
