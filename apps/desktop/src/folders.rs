//! 新建工作区时选目录：最近用过的和它们旁边的文件夹，可以就地逐级看，也可以搜索或输入路径。规则与手机端相同。

use ch_client::folders::{Choices, Folder, Folders, Listing, Shown, short};
use ch_proto::{Request, Response};
use nsh_base::{button, theme};
use nsh_core::prelude::*;

use crate::{
    state,
    ui::{self, Icon},
};

/// 列表里的一段说明。
fn caption(label: impl IntoReactive<SharedString>) -> Text {
    ui::hint(label).number_of_lines(1).px(px(10.0))
}

/// 选目录的那一组控件。`query` 是搜索框里的文字，`picked` 是选中的目录，`folders` 放对方列出来的内容。
pub(crate) fn picker(
    query: Signal<String>,
    picked: Signal<Option<String>>,
    folders: Signal<Folders>,
) -> impl IntoElement {
    // 正在等第几次读取的结果。接连点几下时只认最后一次。
    let asked = signal(0_u32);
    let notice = signal(None::<String>);
    // 看 `path` 里面的文件夹；空表示由对方决定从哪里开始。
    let enter = move |path: Option<String>| {
        let turn = asked.get_untracked() + 1;
        asked.set(turn);
        notice.set(None);
        let first = path.is_none();
        state::call(Request::ListFolders { path }, move |result| {
            if asked.get_untracked() != turn {
                return;
            }
            let reason = match result {
                Ok(Response::Folders {
                    path,
                    names,
                    more,
                    home,
                    recent,
                }) => {
                    return folders.update(|folders| {
                        folders.home = home;
                        folders.place = Some(Listing { path, names, more });
                        // 只有第一次会给用过的目录，往里看时保留它们。
                        if first {
                            folders.recent = recent;
                        }
                    });
                }
                Ok(Response::Error { message, .. }) => message,
                Ok(_) => "对方返回了无法识别的应答".to_owned(),
                Err(reason) => reason,
            };
            // 一开始就问不到时还有现有工作区的目录可选，也可以输入路径，不用报错。
            if !first {
                notice.set(Some(reason));
            }
        });
    };
    let browsable = untracked(state::folders_supported);
    if browsable {
        enter(None);
    }

    let choices = move || {
        let snapshot = state::snapshot();
        let picked = picked.get();
        folders.with(|folders| {
            query.with(|query| {
                folders.choices(snapshot.as_deref(), query, picked.as_deref(), usize::MAX)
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

    // 一个文件夹：点一下选中。`located` 是名称后面写不写路径，`enter` 是右边有没有往里看的箭头。
    let row = move |test_id: String, folder: Folder, located: bool, enterable: bool| {
        let Folder { path, name } = folder;
        let selected = {
            let path = path.clone();
            move || picked.with(|picked| picked.as_deref() == Some(path.as_str()))
        };
        let (checked, tinted) = (selected.clone(), selected.clone());
        let (target, full, next) = (path.clone(), path.clone(), path);
        view()
            .flex_row()
            .items_center()
            .child(
                button()
                    .test_id(&test_id)
                    .selected(selected)
                    .on_press(move || picked.set(Some(target.clone())))
                    .flex_1()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(10.0))
                    .h(px(30.0))
                    .rounded(px(6.0))
                    .hover(|style| style.bg(move || theme().secondary))
                    .active(|style| style.opacity(0.7))
                    .child(ui::glyph(Icon::Folder, 14.0, move || {
                        if tinted() {
                            ui::mint()
                        } else {
                            theme().muted_foreground
                        }
                    }))
                    .child(ui::body(name).number_of_lines(1))
                    .child(view().flex_1().child(located.then(|| {
                        ui::hint(move || folders.with(|folders| short(&full, &folders.home)))
                            .number_of_lines(1)
                    })))
                    .child(when(checked, || ui::glyph(Icon::Check, 14.0, ui::mint))),
            )
            .child(enterable.then(|| {
                ui::icon_button(Icon::Right, 14.0, "看里面的文件夹", move || {
                    enter(Some(next.clone()));
                })
                .test_id(&format!("enter-{test_id}"))
            }))
    };
    let rows = move |source: Box<dyn Fn() -> Vec<Folder>>,
                     test_id: fn(&Folder) -> String,
                     located: bool,
                     enterable: bool| {
        each(
            source,
            |folder: &Folder| folder.path.clone(),
            move |folder, _| {
                let folder = folder.get_untracked();
                row(test_id(&folder), folder, located, enterable)
            },
        )
    };

    let parent = move || {
        folders.with(|folders| {
            let place = folders.place.as_ref()?;
            place.parent().map(str::to_owned)
        })
    };
    let beside = move || {
        folders.with(|folders| {
            folders.place.as_ref().map_or_else(String::new, |place| {
                format!("{} 里的其他文件夹", short(&place.path, &folders.home))
            })
        })
    };
    let results = move || {
        view()
            .child(rows(
                Box::new(move || found().unwrap_or_default()),
                |folder| format!("found-{}", folder.name),
                true,
                false,
            ))
            .child(when(
                move || found().is_some_and(|found| found.is_empty()),
                || caption("没有找到。可以输入完整的路径，如 ~/project/demo。").py(px(6.0)),
            ))
    };
    let browse = move || {
        view()
            .child(when(
                move || !elsewhere().is_empty(),
                move || {
                    view().child(caption("已选").pt(px(6.0))).child(rows(
                        Box::new(elsewhere),
                        |_| "picked-folder".to_owned(),
                        true,
                        browsable,
                    ))
                },
            ))
            .child(when(
                move || !recent().is_empty(),
                move || {
                    view().child(caption("最近用过").pt(px(6.0))).child(rows(
                        Box::new(recent),
                        |folder| format!("dir-{}", folder.name),
                        true,
                        browsable,
                    ))
                },
            ))
            .child(when(
                move || folders.with(|folders| folders.place.is_some()),
                move || {
                    view()
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .pt(px(4.0))
                                .child(caption(beside).test_id("folder-here").flex_1())
                                .child(when(
                                    move || parent().is_some(),
                                    move || {
                                        ui::icon_button(Icon::Up, 14.0, "上一级", move || {
                                            enter(parent());
                                        })
                                        .test_id("folder-up")
                                    },
                                )),
                        )
                        .child(rows(
                            Box::new(nearby),
                            |folder| format!("near-{}", folder.name),
                            false,
                            true,
                        ))
                        .child(when(
                            move || nearby().is_empty(),
                            || caption("里面没有别的文件夹。").py(px(6.0)),
                        ))
                        .child(when(
                            move || shown().is_some_and(|shown| shown.more),
                            || {
                                caption("文件夹太多，没有列全。没有要找的，就在上面输入路径。")
                                    .py(px(6.0))
                            },
                        ))
                },
            ))
    };
    view()
        .gap(px(8.0))
        .child(
            ui::field("typed-directory", "搜索，或输入那台 Mac 上的路径", query).on_change(
                move |text: &str| {
                    query.set(text.to_owned());
                    if !text.trim().is_empty() {
                        picked.set(None);
                    }
                },
            ),
        )
        .child(when(
            move || choices() != Choices::Typed,
            move || {
                scroll()
                    .max_h(px(236.0))
                    .rounded(px(ui::RADIUS_ROW))
                    .border_1()
                    .border_color(move || theme().border)
                    .bg(move || theme().card)
                    .child(
                        view()
                            .p(px(4.0))
                            .child(when(move || found().is_some(), results))
                            .child(when(move || shown().is_some(), browse)),
                    )
            },
        ))
        .child(when(
            move || notice.with(Option::is_some),
            move || ui::problem(move || notice.get().unwrap_or_default()).test_id("folder-notice"),
        ))
}
