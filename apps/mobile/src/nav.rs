//! 导航栈的路由，是页面栈的唯一依据。

use nsh_core::prelude::*;

/// 会话列表之上可以打开的页面。
#[derive(Clone, PartialEq)]
pub(crate) enum Route {
    /// 一个会话的内容。
    Session {
        surface_id: String,
        workspace_id: String,
        title: String,
    },
    /// 给会话改名、关闭会话。
    Manage { surface_id: String },
    /// 设置。
    Settings,
    /// 新建会话。
    Create,
    /// 新建工作区时逐级找目录。
    Folders {
        /// 从哪个文件夹开始；空表示由 Mac 决定。
        start: Option<String>,
    },
    /// 从设置里再看一遍使用说明。
    Guide,
    /// 从设置里换一台 Mac 配对。
    ChangeMac,
}

impl Route {
    /// 页面的身份：同一个会话只打开一次。
    pub(crate) fn key(&self) -> String {
        match self {
            Self::Session { surface_id, .. } => format!("session:{surface_id}"),
            Self::Manage { surface_id } => format!("manage:{surface_id}"),
            Self::Settings => "settings".to_owned(),
            Self::Create => "create".to_owned(),
            Self::Folders { .. } => "folders".to_owned(),
            Self::Guide => "guide".to_owned(),
            Self::ChangeMac => "change-mac".to_owned(),
        }
    }
}

#[derive(Clone, Default)]
struct Routes(Vec<Route>);

fn stack() -> Signal<Routes> {
    global::<Routes>()
}

/// 当前打开的页面，自底向上。在绑定里调用会被跟踪。
pub(crate) fn routes() -> Vec<Route> {
    stack().with(|routes| routes.0.clone())
}

/// 是否有可以返回的页面。
pub(crate) fn can_go_back() -> bool {
    stack().with(|routes| !routes.0.is_empty())
}

/// 打开一个页面；已经打开的不重复打开。
pub(crate) fn push(route: Route) {
    stack().update(|routes| {
        if !routes.0.iter().any(|open| open.key() == route.key()) {
            routes.0.push(route);
        }
    });
}

/// 把最上面的页面换成另一个。新建完成后用新会话顶掉表单，返回时直接回到列表。
pub(crate) fn replace_top(route: Route) {
    stack().update(|routes| {
        routes.0.pop();
        routes.0.push(route);
    });
}

/// 关闭最上面的页面。
pub(crate) fn pop() {
    stack().update(|routes| {
        routes.0.pop();
    });
}

/// 只保留底部的 `depth` 个页面：用户用系统手势返回之后调用。
pub(crate) fn truncate(depth: usize) {
    stack().update(|routes| routes.0.truncate(depth));
}

/// 会话 `surface_id` 关掉了：退到打开它之前的页面，连同它上面的页面一起关闭。没有打开它时什么都不做。
pub(crate) fn leave_session(surface_id: &str) {
    let depth = stack().with_untracked(|routes| {
        routes.0.iter().position(|route| {
            matches!(
                route,
                Route::Session { surface_id: open, .. } | Route::Manage { surface_id: open }
                    if open == surface_id
            )
        })
    });
    if let Some(depth) = depth {
        truncate(depth);
    }
}

/// 回到会话列表。
pub(crate) fn reset() {
    truncate(0);
}
