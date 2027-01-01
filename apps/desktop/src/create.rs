//! 新建会话：放进已有的工作区，或连同一个新的工作区。

use ch_client::folders::{Folders, chosen, short};
use ch_proto::{Launch, Place, Request, Response};
use nsh_base::{button, dialog, theme};
use nsh_core::{element::Dialog, prelude::*};

use crate::{
    folders, state,
    ui::{self, Icon},
};

/// 单选列表里的一项。
#[derive(Clone, PartialEq)]
struct Choice {
    /// 选中后交给对方的值：工作区标识。
    value: String,
    title: String,
    detail: String,
}

impl Choice {
    fn key(&self) -> String {
        format!("{}:{}:{}", self.value, self.title, self.detail)
    }
}

/// 现有的工作区，按 cmux 里的顺序。
fn workspaces() -> Vec<Choice> {
    let Some(snapshot) = state::snapshot() else {
        return Vec::new();
    };
    let choice = |workspace: &ch_proto::Workspace| Choice {
        value: workspace.id.clone(),
        title: workspace.title.clone(),
        detail: workspace.directory.clone(),
    };
    snapshot.workspaces.iter().map(choice).collect()
}

/// 启动项的名字，也用作新会话的标题。
fn launch_label(launch: Launch) -> &'static str {
    match launch {
        Launch::ClaudeCode => "Claude Code",
        Launch::Codex => "Codex",
        Launch::Terminal => "终端",
    }
}

/// 一组选项上面的标题。
fn group(title: &'static str) -> Text {
    ui::hint(title).font_weight(FontWeight::SEMIBOLD)
}

/// 列表里的一行：标题，后面一段说明，选中时右边一个对勾。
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
        .gap(px(8.0))
        .px(px(10.0))
        .h(px(32.0))
        .rounded(px(6.0))
        .hover(|style| style.bg(move || theme().secondary))
        .active(|style| style.opacity(0.7))
        .child(ui::body(choice.title).number_of_lines(1))
        .child(
            view()
                .flex_1()
                .child(ui::hint(choice.detail).number_of_lines(1)),
        )
        .child(when(checked, || ui::glyph(Icon::Check, 14.0, ui::mint)))
}

/// 放选项的框，长了在里面滚动。
fn list(rows: impl IntoElement) -> impl IntoElement {
    scroll()
        .max_h(px(172.0))
        .rounded(px(ui::RADIUS_ROW))
        .border_1()
        .border_color(move || theme().border)
        .bg(move || theme().card)
        .child(view().p(px(4.0)).child(rows))
}

/// 新建会话的对话框。新建好以后直接打开那个会话。
pub(crate) fn create(open: Signal<bool>) -> Dialog {
    let launch = signal(Launch::ClaudeCode);
    // 放进现有的工作区，还是新建一个。有工作区时先按前一种，这是更常用的；先选中正在看的那一个。
    let existing = signal(untracked(|| !workspaces().is_empty()));
    let current = untracked(state::selected).map(|selected| selected.workspace_id);
    let workspace = signal(current);
    // 新工作区的目录：选中的，或在搜索框里输入的路径(输入了就以输入为准)。
    let picked = signal(None::<String>);
    let query = signal(String::new());
    let folders = signal(Folders::default());
    let name = signal(String::new());
    let busy = signal(false);
    let notice = signal(None::<String>);
    let close = move || open.set(false);

    let place = move || {
        if existing.get() {
            let workspace_id = workspace.get()?;
            return Some(Place::Workspace { workspace_id });
        }
        let directory = query.with(|query| chosen(query, picked.get().as_deref()))?;
        let title = name.with(|name| name.trim().to_owned());
        Some(Place::NewWorkspace { directory, title })
    };
    // 还不能新建时说明缺什么。
    let missing = move || {
        if !existing.get() {
            return place().is_none().then_some("先选一个目录，或输入路径。");
        }
        if workspaces().is_empty() {
            return Some("那台 Mac 上还没有工作区，请选“新工作区”。");
        }
        place().is_none().then_some("先选一个工作区。")
    };
    // 新工作区会放在哪里。选中的那一行可能滚到看不见的地方，所以在按钮上面写明。
    let destination = move || match place()? {
        Place::NewWorkspace { directory, .. } => {
            let path = folders.with(|folders| short(&directory, &folders.home));
            Some(format!("新工作区放在 {path}。"))
        }
        Place::Workspace { .. } => None,
    };
    let problem = move || notice.get().or_else(state::input_refusal);
    let blocked = move || busy.get() || !state::input_allowed() || place().is_none();
    let submit = move || {
        let Some(place) = untracked(place).filter(|_| !busy.get_untracked()) else {
            return;
        };
        let launch = launch.get_untracked();
        busy.set(true);
        notice.set(None);
        state::call(Request::CreateSession { place, launch }, move |result| {
            busy.set(false);
            notice.set(Some(match result {
                Ok(Response::Created {
                    workspace_id,
                    surface_id,
                }) => {
                    state::select(state::Selected {
                        surface_id,
                        workspace_id,
                        title: launch_label(launch).to_owned(),
                    });
                    return close();
                }
                Ok(Response::Error { message, .. }) => message,
                Ok(_) => "对方返回了无法识别的应答".to_owned(),
                Err(reason) => reason,
            }));
        });
    };
    let label = move || {
        SharedString::from(if busy.get() {
            "正在新建…"
        } else {
            "新建"
        })
    };
    let launch_segment = move |this: Launch, id: &'static str| {
        ui::segment(
            launch_label(this),
            id,
            move || launch.get() == this,
            move || launch.set(this),
        )
        .flex_1()
    };
    let place_segment = move |into: bool, id: &'static str, label: &'static str| {
        ui::segment(
            label,
            id,
            move || existing.get() == into,
            move || existing.set(into),
        )
        .flex_1()
    };
    let into_existing = move || {
        list(each(workspaces, Choice::key, move |choice, _| {
            let choice = choice.get_untracked();
            let (id, target) = (choice.value.clone(), choice.value.clone());
            option_row(
                format!("place-{}", choice.value),
                choice,
                move || workspace.with(|chosen| chosen.as_deref() == Some(id.as_str())),
                move || workspace.set(Some(target.clone())),
            )
        }))
    };
    let into_new = move || {
        view()
            .gap(px(8.0))
            .child(folders::picker(query, picked, folders))
            .child(ui::field("workspace-name", "工作区名称，可不填", name))
    };

    dialog()
        .label("新建会话")
        .on_cancel(close)
        .flex_1()
        .items_center()
        .justify_center()
        .bg(black().opacity(0.35))
        .child(
            view()
                .test_id("create")
                .w(px(460.0))
                .gap(px(8.0))
                .p(px(20.0))
                .rounded(px(ui::RADIUS_CARD))
                .bg(move || theme().background)
                .child(
                    text("新建会话")
                        .text_size(px(16.0))
                        .line_height(px(22.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(move || theme().foreground),
                )
                .child(group("启动什么").mt(px(6.0)))
                .child(
                    ui::segments()
                        .child(launch_segment(Launch::ClaudeCode, "launch-claude"))
                        .child(launch_segment(Launch::Codex, "launch-codex"))
                        .child(launch_segment(Launch::Terminal, "launch-terminal")),
                )
                .child(group("放在哪里").mt(px(6.0)))
                .child(
                    ui::segments()
                        .child(place_segment(true, "place-existing", "现有的工作区"))
                        .child(place_segment(false, "place-new", "新工作区")),
                )
                .child(when(move || existing.get(), into_existing).otherwise(into_new))
                .child(when(
                    move || problem().is_some(),
                    move || {
                        ui::problem(move || problem().unwrap_or_default()).test_id("create-failure")
                    },
                ))
                .child(when(
                    move || state::input_allowed() && !busy.get() && missing().is_some(),
                    move || {
                        ui::hint(move || missing().unwrap_or_default().to_owned())
                            .test_id("create-missing")
                    },
                ))
                .child(when(
                    move || state::input_allowed() && destination().is_some(),
                    move || {
                        ui::hint(move || destination().unwrap_or_default())
                            .test_id("create-where")
                            .number_of_lines(1)
                    },
                ))
                .child(
                    view()
                        .flex_row()
                        .justify_end()
                        .gap(px(8.0))
                        .mt(px(8.0))
                        .child(ui::secondary_button("取消", close))
                        .child(ui::primary_button(label, blocked, submit).test_id("create-submit")),
                ),
        )
}
