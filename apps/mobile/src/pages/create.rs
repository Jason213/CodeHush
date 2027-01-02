//! 新建会话：放进已有的工作区，或连同一个新的工作区。

use ch_client::folders::{Folders, chosen, short};
use ch_proto::{Launch, Place, Request, Response};
use nsh_base::{button, input, nav_page, theme};
use nsh_core::{element::NavPage, prelude::*};

use super::folders;
use crate::{
    nav, state,
    ui::{self, Icon},
};

/// 单选列表里的一项。
#[derive(Clone, PartialEq)]
struct Choice {
    /// 选中后交给 Mac 的值：工作区标识。
    value: String,
    title: String,
    detail: String,
}

impl Choice {
    fn key(&self) -> String {
        format!("{}:{}:{}", self.value, self.title, self.detail)
    }
}

/// 路径的最后几段，前面省掉的部分用省略号代替。手机上一行放不下完整路径，要紧的是结尾。
pub(super) fn path_tail(path: &str) -> String {
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    match parts.len() {
        0..=3 => path.to_owned(),
        count => format!("…/{}", parts[count - 3..].join("/")),
    }
}

/// 现有的工作区，按 Mac 上的顺序。
fn workspaces() -> Vec<Choice> {
    let Some(snapshot) = state::snapshot() else {
        return Vec::new();
    };
    snapshot
        .workspaces
        .iter()
        .map(|workspace| Choice {
            value: workspace.id.clone(),
            title: workspace.title.clone(),
            detail: path_tail(&workspace.directory),
        })
        .collect()
}

/// 启动项在界面上的名字，也用作新会话页面的标题。
fn launch_label(launch: Launch) -> &'static str {
    match launch {
        Launch::ClaudeCode => "Claude Code",
        Launch::Codex => "Codex",
        Launch::Terminal => "终端",
    }
}

/// 分组上面的标题。
pub(super) fn group_title(title: &'static str) -> impl IntoElement {
    view().px_1().pt(px(20.0)).pb_2().child(ui::section(title))
}

/// 单选列表里的一行：标题，下面一行说明，选中时右边一个对勾。
fn option_row(
    test_id: String,
    choice: Choice,
    selected: impl Fn() -> bool + Clone + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let checked = selected.clone();
    button()
        .test_id(&test_id)
        .selected(selected)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .gap_3()
        .px_4()
        .py_3()
        .min_h(px(52.0))
        .active(|style| style.bg(move || theme().accent))
        .child(
            view()
                .flex_1()
                .gap(px(2.0))
                .child(
                    text(choice.title)
                        .number_of_lines(1)
                        .text_size(px(16.0))
                        .text_color(move || theme().foreground),
                )
                .child(
                    (!choice.detail.is_empty()).then(|| ui::hint(choice.detail).number_of_lines(1)),
                ),
        )
        .child(when(checked, || ui::glyph(Icon::Check, 18.0, ui::mint)))
}

/// 一个单行输入框。
pub(super) fn field(
    test_id: &'static str,
    placeholder: &'static str,
    value: Signal<String>,
    on_change: impl Fn(&str) + 'static,
) -> impl IntoElement {
    input()
        .test_id(test_id)
        .value(move || value.get())
        .on_change(on_change)
        .placeholder(placeholder)
        .placeholder_color(ui::placeholder)
        .px(px(14.0))
        .min_h(px(ui::TOUCH))
        .bg(move || theme().card)
        .border_1()
        .border_color(move || theme().border)
        .rounded(px(ui::RADIUS_CARD))
        .text_size(px(16.0))
        .text_color(move || theme().foreground)
}

pub(crate) fn create() -> NavPage {
    let launch = signal(Launch::ClaudeCode);
    // 放进现有的工作区，还是新建一个。有工作区时先按前一种，这是更常用的。
    let existing = signal(!workspaces().is_empty());
    let workspace = signal(None::<String>);
    // 选目录的搜索框。输入的是路径时以它为准，不看选中的。
    let query = signal(String::new());
    let folders = signal(Folders::default());
    folders::pick(None);
    let name = signal(String::new());
    let busy = signal(false);
    let notice = signal(None::<String>);

    let directory = move || query.with(|query| chosen(query, folders::picked().as_deref()));
    // 还差哪一步才能新建；都齐了为空。
    let missing = move || {
        if existing.get() {
            workspace
                .with(Option::is_none)
                .then_some("先选一个工作区。")
        } else {
            directory()
                .is_none()
                .then_some("先选一个目录，或输入路径。")
        }
    };
    // 新工作区会放在哪里。选中的那一行可能滚到看不见的地方，所以在按钮上面写明。
    let destination = move || {
        let path = directory().filter(|_| !existing.get())?;
        let path = folders.with(|folders| short(&path, &folders.home));
        Some(format!("新工作区放在 {}。", path_tail(&path)))
    };
    let blocked = move || busy.get() || !state::input_allowed() || missing().is_some();
    let submit = move || {
        let place = if existing.get_untracked() {
            Place::Workspace {
                workspace_id: workspace.get_untracked().unwrap_or_default(),
            }
        } else {
            Place::NewWorkspace {
                directory: untracked(directory).unwrap_or_default(),
                title: name.get_untracked().trim().to_owned(),
            }
        };
        let launch = launch.get_untracked();
        busy.set(true);
        notice.set(None);
        state::call(Request::CreateSession { place, launch }, move |result| {
            busy.set(false);
            match result {
                Ok(Response::Created {
                    workspace_id,
                    surface_id,
                }) => nav::replace_top(nav::Route::Session {
                    surface_id,
                    workspace_id,
                    title: launch_label(launch).to_owned(),
                }),
                Ok(Response::Error { message, .. }) => notice.set(Some(message)),
                Ok(_) => notice.set(Some("Mac 返回了无法识别的应答".to_owned())),
                Err(reason) => notice.set(Some(reason)),
            }
        });
    };
    let launch_segment = move |this: Launch, test_id: &'static str| {
        ui::plain_segment(
            launch_label(this),
            test_id,
            move || launch.get() == this,
            move || launch.set(this),
        )
    };
    let place_segment = move |into: bool, test_id: &'static str, label: &'static str| {
        ui::plain_segment(
            label,
            test_id,
            move || existing.get() == into,
            move || existing.set(into),
        )
    };

    let content = view()
        .px_4()
        .pb_4()
        .child(
            // 横屏时两组选项并排。
            view()
                .style_when(ui::landscape, |style| style.flex_row().gap_4())
                .child(
                    view()
                        .style_when(ui::landscape, |style| style.flex_1())
                        .child(group_title("启动什么"))
                        .child(
                            ui::segments()
                                .child(launch_segment(Launch::ClaudeCode, "launch-claude"))
                                .child(launch_segment(Launch::Codex, "launch-codex"))
                                .child(launch_segment(Launch::Terminal, "launch-terminal")),
                        ),
                )
                .child(
                    view()
                        .style_when(ui::landscape, |style| style.flex_1())
                        .child(group_title("放在哪里"))
                        .child(
                            ui::segments()
                                .child(place_segment(true, "place-existing", "现有的工作区"))
                                .child(place_segment(false, "place-new", "新工作区")),
                        ),
                ),
        )
        .child(
            when(
                move || existing.get(),
                move || {
                    view()
                        .child(group_title("工作区"))
                        .child(ui::card().child(each(
                            workspaces,
                            Choice::key,
                            move |choice, index| {
                                let choice = choice.get_untracked();
                                let (id, target) = (choice.value.clone(), choice.value.clone());
                                view()
                                    .child((index.get_untracked() > 0).then(ui::divider))
                                    .child(option_row(
                                        format!("place-{}", choice.value),
                                        choice,
                                        move || {
                                            workspace.with(|chosen| {
                                                chosen.as_deref() == Some(id.as_str())
                                            })
                                        },
                                        move || workspace.set(Some(target.clone())),
                                    ))
                            },
                        )))
                        .child(when(
                            || workspaces().is_empty(),
                            || view().pt_2().px_1().child(ui::hint("Mac 上还没有工作区。")),
                        ))
                },
            )
            .otherwise(move || {
                view()
                    .child(group_title("目录"))
                    .child(folders::picker(query, folders))
                    .child(group_title("名称"))
                    .child(field(
                        "workspace-name",
                        "工作区名称，可不填",
                        name,
                        move |text: &str| name.set(text.to_owned()),
                    ))
            }),
        );

    nav_page()
        .title("新建会话")
        .header(ui::header("新建会话"))
        .header_style_with(ui::header_colors)
        .header_shadow_visible(false)
        .child(
            view()
                .flex_1()
                .bg(move || theme().background)
                .px_safe_area()
                .pb_keyboard()
                .child(
                    // 键盘开着时，点一下选项就生效，不用先点一下收起键盘。
                    scroll()
                        .flex_1()
                        .keyboard_taps(KeyboardTaps::Handled)
                        .child(content),
                )
                .child(ui::footer(
                    view()
                        .child(when(
                            move || notice.with(Option::is_some) || !state::input_allowed(),
                            move || {
                                view().px_4().pt_2().child(
                                    text(move || {
                                        notice
                                            .get()
                                            .unwrap_or_else(|| "Mac 已关闭手机输入".to_owned())
                                    })
                                    .text_size(px(13.0))
                                    .text_color(move || theme().destructive),
                                )
                            },
                        ))
                        .child(when(
                            move || state::input_allowed() && !busy.get() && missing().is_some(),
                            move || {
                                view().px_4().pt_2().child(
                                    ui::hint(move || missing().unwrap_or_default().to_owned())
                                        .test_id("create-missing"),
                                )
                            },
                        ))
                        .child(when(
                            move || state::input_allowed() && destination().is_some(),
                            move || {
                                view().px_4().pt_2().child(
                                    ui::hint(move || destination().unwrap_or_default())
                                        .test_id("create-where")
                                        .number_of_lines(1),
                                )
                            },
                        )),
                    ui::primary_button(Icon::Plus, "新建", blocked, submit),
                )),
        )
}
