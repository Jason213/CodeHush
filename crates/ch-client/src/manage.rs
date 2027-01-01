//! 关闭会话和改名：关之前怎么问，改名时要发哪些请求。

use ch_proto::{Request, Session, Snapshot, Workspace};

/// 要改名的会话和它所在的工作区。
///
/// 名称和编号取自同一份清单：会话可能在 Mac 上被移到了别的工作区，用打开会话时记下的编号，会改到原来那个。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Managed {
    surface_id: String,
    workspace_id: String,
    /// 会话现在的名称。
    pub session: String,
    /// 工作区现在的名称。
    pub workspace: String,
}

/// 关闭之前问用户的话，以及用户同意以后要发的请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Closing {
    /// 问的是哪个会话。
    pub title: String,
    /// 关闭以后会怎样。
    pub detail: String,
    /// 用户同意以后发给 Mac 的请求。
    pub request: Request,
}

fn find<'a>(snapshot: &'a Snapshot, surface_id: &str) -> Option<(&'a Workspace, &'a Session)> {
    snapshot.workspaces.iter().find_map(|workspace| {
        let mut sessions = workspace.sessions.iter();
        let session = sessions.find(|session| session.surface_id == surface_id)?;
        Some((workspace, session))
    })
}

impl Managed {
    /// 在清单里找到会话 `surface_id`。它不在清单里时为空。
    pub fn of(snapshot: &Snapshot, surface_id: &str) -> Option<Self> {
        let (workspace, session) = find(snapshot, surface_id)?;
        Some(Self {
            surface_id: session.surface_id.clone(),
            workspace_id: workspace.id.clone(),
            session: session.title.clone(),
            workspace: workspace.title.clone(),
        })
    }

    /// 用户把两个名称改成 `session` 和 `workspace` 以后要发的请求，没有改过的不发。
    /// 清空的照样发，Mac 会恢复成自动取的名称。
    pub fn changes(&self, session: &str, workspace: &str) -> Vec<Request> {
        let changed =
            |before: &str, now: &str| (before.trim() != now.trim()).then(|| now.trim().to_owned());
        let session = changed(&self.session, session).map(|title| Request::RenameSession {
            surface_id: self.surface_id.clone(),
            workspace_id: self.workspace_id.clone(),
            title,
        });
        let workspace = changed(&self.workspace, workspace).map(|title| Request::RenameWorkspace {
            workspace_id: self.workspace_id.clone(),
            title,
        });
        session.into_iter().chain(workspace).collect()
    }
}

/// 关闭一个会话之前要问的话。会话不在清单里时为空。
pub fn closing(snapshot: &Snapshot, surface_id: &str) -> Option<Closing> {
    let (workspace, session) = find(snapshot, surface_id)?;
    let mut detail = "里面正在运行的程序会结束。".to_owned();
    if workspace.sessions.len() == 1 {
        // 清单里只有终端。另外开着网页之类的标签时，Mac 只关这一个会话。
        detail.push_str("工作区里没有别的会话了，要是也没有开着网页，工作区会一起关闭。");
    }
    Some(Closing {
        title: format!("关闭“{}”？", session.title),
        detail,
        request: Request::CloseSession {
            surface_id: session.surface_id.clone(),
            workspace_id: workspace.id.clone(),
        },
    })
}

#[cfg(test)]
mod tests {
    use ch_proto::SessionState;

    use super::*;

    fn snapshot() -> Snapshot {
        let session = |id: &str, title: &str| Session {
            surface_id: id.to_owned(),
            workspace_id: String::new(),
            title: title.to_owned(),
            is_agent: false,
            agent: None,
            state: SessionState::Unknown,
            question: false,
        };
        let workspace = |id: &str, title: &str, sessions| Workspace {
            id: id.to_owned(),
            title: title.to_owned(),
            directory: String::new(),
            sessions,
        };
        Snapshot {
            revision: 1,
            cmux_available: true,
            cmux_refused: false,
            input_allowed: true,
            mic_supported: false,
            folders_supported: true,
            manage_supported: true,
            workspaces: vec![
                workspace(
                    "W1",
                    "限流",
                    vec![session("S1", "方案"), session("S2", "终端")],
                ),
                workspace("W2", "导出", vec![session("S3", "排查")]),
            ],
        }
    }

    #[test]
    fn closing_the_only_session_says_the_workspace_goes_too() {
        let shared = closing(&snapshot(), "S1").unwrap();
        let only = closing(&snapshot(), "S3").unwrap();

        assert_eq!(shared.title, "关闭“方案”？");
        assert_eq!(shared.detail, "里面正在运行的程序会结束。");
        assert!(only.detail.ends_with("工作区会一起关闭。"), "{only:?}");
        assert_eq!(closing(&snapshot(), "gone"), None);
        assert_eq!(
            only.request,
            Request::CloseSession {
                surface_id: "S3".to_owned(),
                workspace_id: "W2".to_owned(),
            }
        );
    }

    #[test]
    fn only_the_names_that_changed_are_sent() {
        let before = Managed::of(&snapshot(), "S1").unwrap();
        assert_eq!(
            (before.session.as_str(), before.workspace.as_str()),
            ("方案", "限流")
        );

        assert_eq!(before.changes(" 方案 ", "限流"), []);
        assert_eq!(
            before.changes("方案二 ", "限流"),
            [Request::RenameSession {
                surface_id: "S1".to_owned(),
                workspace_id: "W1".to_owned(),
                title: "方案二".to_owned(),
            }]
        );
        // 清空也是改，由 Mac 换回自动取的名称。
        assert_eq!(
            before.changes("方案", ""),
            [Request::RenameWorkspace {
                workspace_id: "W1".to_owned(),
                title: String::new(),
            }]
        );
    }

    #[test]
    fn a_session_moved_on_the_mac_renames_the_workspace_it_is_in_now() {
        let mut moved = snapshot();
        let session = moved.workspaces[0].sessions.remove(0);
        moved.workspaces[1].sessions.push(session);

        let now = Managed::of(&moved, "S1").unwrap();

        assert_eq!(now.workspace, "导出");
        assert_eq!(
            now.changes("方案", "导出二期"),
            [Request::RenameWorkspace {
                workspace_id: "W2".to_owned(),
                title: "导出二期".to_owned(),
            }]
        );
    }
}
