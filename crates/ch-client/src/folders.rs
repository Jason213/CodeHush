//! 新建工作区时选目录的规则：列出哪些、怎么搜索、路径怎么显示。目录一律用 Mac 上的绝对路径，只在显示时缩写。

use ch_proto::Snapshot;

/// “最近用过”最多显示几个，多出来的仍然搜得到。
const RECENT_SHOWN: usize = 5;

/// 一个可以选的文件夹。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    /// 绝对路径。
    pub path: String,
    /// 名称，即路径的最后一段。
    pub name: String,
}

impl Folder {
    fn new(path: &str) -> Self {
        let name = path.trim_end_matches('/').rsplit('/').next();
        Self {
            path: path.to_owned(),
            name: name
                .filter(|name| !name.is_empty())
                .unwrap_or(path)
                .to_owned(),
        }
    }
}

/// Mac 列出来的一个文件夹里的文件夹。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    /// 列的是哪一个，绝对路径。
    pub path: String,
    /// 里面的文件夹的名称，已经排好序。
    pub names: Vec<String>,
    /// 太多了，没有列全。
    pub more: bool,
}

impl Listing {
    /// 里面的文件夹。
    pub fn folders(&self) -> Vec<Folder> {
        let place = self.path.trim_end_matches('/');
        let folder = |name: &String| Folder {
            path: format!("{place}/{name}"),
            name: name.clone(),
        };
        self.names.iter().map(folder).collect()
    }

    /// 上一级的路径；已经在最上面时为空。
    pub fn parent(&self) -> Option<&str> {
        match self.path.trim_end_matches('/').rsplit_once('/')? {
            ("", _) => Some("/"),
            (parent, _) => Some(parent),
        }
    }
}

/// 选目录时手上有的材料。Mac 还没有应答，或是不能列文件夹的旧版时是空的，这时只有现有工作区的目录可选。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Folders {
    /// Mac 上的主目录。
    pub home: String,
    /// 之前新建工作区时用过的目录，最近的在前。
    pub recent: Vec<String>,
    /// 正在看的文件夹。
    pub place: Option<Listing>,
}

/// 此刻应当列出来的内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choices {
    /// 输入的是一个路径，直接用它。
    Typed,
    /// 搜索到的。
    Found(Vec<Folder>),
    /// 没有在搜索。
    Browse(Shown),
}

/// 没有在搜索时列出来的两组文件夹。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shown {
    /// 已经选中、但不在下面两组里的那一个。
    pub elsewhere: Option<Folder>,
    /// 最近用过的。
    pub recent: Vec<Folder>,
    /// 正在看的文件夹里的其他文件夹。
    pub nearby: Vec<Folder>,
    /// 正在看的文件夹里还有没放进 `nearby` 的。
    pub more: bool,
}

impl Folders {
    /// 此刻应当列出来的内容。
    ///
    /// `query` 是搜索框里的文字，`picked` 是已经选中的目录，`limit` 是 `nearby` 最多几个。
    pub fn choices(
        &self,
        snapshot: Option<&Snapshot>,
        query: &str,
        picked: Option<&str>,
        limit: usize,
    ) -> Choices {
        if typed_path(query).is_some() {
            return Choices::Typed;
        }
        let used = self.used(snapshot);
        let place = self.place.as_ref().map(Listing::folders);
        let query = query.trim().to_lowercase();
        if !query.is_empty() {
            let mut found: Vec<Folder> = Vec::new();
            for folder in used.into_iter().chain(place.unwrap_or_default()) {
                if folder.name.to_lowercase().contains(&query) && !found.contains(&folder) {
                    found.push(folder);
                }
            }
            // 从头就对上的更可能是要找的。
            found.sort_by_key(|folder| !folder.name.to_lowercase().starts_with(&query));
            return Choices::Found(found);
        }
        let recent: Vec<Folder> = used.into_iter().take(RECENT_SHOWN).collect();
        let mut nearby = place.unwrap_or_default();
        nearby.retain(|folder| !recent.contains(folder));
        let more = nearby.len() > limit || self.place.as_ref().is_some_and(|place| place.more);
        nearby.truncate(limit);
        let elsewhere = picked
            .map(Folder::new)
            .filter(|picked| !recent.contains(picked) && !nearby.contains(picked));
        Choices::Browse(Shown {
            elsewhere,
            recent,
            nearby,
            more,
        })
    }

    /// 用过的目录：先是新建工作区时用过的，再是现有工作区的，去掉重复的。
    fn used(&self, snapshot: Option<&Snapshot>) -> Vec<Folder> {
        let open = snapshot.map(|snapshot| snapshot.workspaces.as_slice());
        let open = open.unwrap_or_default().iter();
        let open = open.map(|workspace| &workspace.directory);
        let mut used: Vec<Folder> = Vec::new();
        for path in self.recent.iter().chain(open) {
            let folder = Folder::new(path);
            if !path.is_empty() && !used.contains(&folder) {
                used.push(folder);
            }
        }
        used
    }
}

/// 搜索框里输入的是路径时给出它：以 `/` 或 `~` 开头的都算。
pub fn typed_path(query: &str) -> Option<&str> {
    let query = query.trim();
    query.starts_with(['/', '~']).then_some(query)
}

/// 新工作区的目录：输入了路径就用输入的，否则用选中的。
pub fn chosen(query: &str, picked: Option<&str>) -> Option<String> {
    typed_path(query).or(picked).map(str::to_owned)
}

/// 显示用的路径：主目录缩写成 `~`。
pub fn short(path: &str, home: &str) -> String {
    match path.strip_prefix(home) {
        Some(rest) if !home.is_empty() && (rest.is_empty() || rest.starts_with('/')) => {
            format!("~{rest}")
        }
        _ => path.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use ch_proto::Workspace;

    use super::*;

    fn open(directories: &[&str]) -> Snapshot {
        let workspace = |(index, directory): (usize, &&str)| Workspace {
            id: format!("W{index}"),
            title: String::new(),
            directory: (*directory).to_owned(),
            sessions: Vec::new(),
        };
        Snapshot {
            revision: 1,
            cmux_available: true,
            cmux_refused: false,
            input_allowed: true,
            mic_supported: false,
            folders_supported: true,
            manage_supported: true,
            workspaces: directories.iter().enumerate().map(workspace).collect(),
        }
    }

    fn work(names: &[&str]) -> Folders {
        Folders {
            home: "/Users/demo".to_owned(),
            recent: vec!["/Users/demo/work/export".to_owned()],
            place: Some(Listing {
                path: "/Users/demo/work".to_owned(),
                names: names.iter().map(|&name| name.to_owned()).collect(),
                more: false,
            }),
        }
    }

    fn paths(folders: &[Folder]) -> Vec<&str> {
        folders.iter().map(|folder| folder.path.as_str()).collect()
    }

    #[test]
    fn recent_folders_come_first_and_are_not_repeated_below() {
        let open = open(&["/Users/demo/work/login", "", "/Users/demo/work/export"]);

        let choices = work(&["billing", "export", "login"]).choices(Some(&open), " ", None, 8);

        let Choices::Browse(Shown {
            elsewhere,
            recent,
            nearby,
            more,
        }) = choices
        else {
            panic!("没有在搜索：{choices:?}");
        };
        assert_eq!(elsewhere, None);
        assert_eq!(
            paths(&recent),
            ["/Users/demo/work/export", "/Users/demo/work/login"]
        );
        assert_eq!(paths(&nearby), ["/Users/demo/work/billing"]);
        assert!(!more);
    }

    #[test]
    fn a_picked_folder_that_is_not_in_the_lists_is_shown_on_its_own() {
        let folders = work(&["a", "b", "c"]);
        let elsewhere = |picked: &str| match folders.choices(None, "", Some(picked), 2) {
            Choices::Browse(shown) => {
                assert!(shown.more);
                shown.elsewhere.map(|folder| folder.name)
            }
            other => panic!("没有在搜索：{other:?}"),
        };

        assert_eq!(elsewhere("/Users/demo/work/b"), None);
        assert_eq!(elsewhere("/Users/demo/work/export"), None);
        // 排在后面没有列出来的，和别处的，都要让人看得到选了什么。
        assert_eq!(elsewhere("/Users/demo/work/c").as_deref(), Some("c"));
        assert_eq!(elsewhere("/Volumes/disk/x").as_deref(), Some("x"));
    }

    #[test]
    fn searching_looks_at_both_groups_and_puts_names_that_start_with_it_first() {
        let open = open(&["/Users/demo/personal/blog"]);
        let found = |query: &str| {
            let folders = work(&["catalog", "export", "Login", "log-tools"]);
            match folders.choices(Some(&open), query, None, 1) {
                Choices::Found(found) => found.into_iter().map(|folder| folder.name).collect(),
                other => panic!("应当是搜索结果：{other:?}"),
            }
        };

        let names: Vec<String> = found(" LOG ");
        assert_eq!(names, ["Login", "log-tools", "blog", "catalog"]);
        assert_eq!(found("export"), ["export"]);
        assert!(found("nothing").is_empty());
    }

    #[test]
    fn a_path_typed_by_hand_wins_over_the_picked_folder() {
        let folders = work(&["a"]);

        assert_eq!(folders.choices(None, " ~/x", None, 8), Choices::Typed);
        assert_eq!(chosen(" ~/x ", Some("/a")).as_deref(), Some("~/x"));
        assert_eq!(chosen("/b", None).as_deref(), Some("/b"));
        // 搜索用的几个字不是路径。
        assert_eq!(chosen("log", Some("/a")).as_deref(), Some("/a"));
        assert_eq!(chosen("log", None), None);
    }

    #[test]
    fn a_mac_that_cannot_list_folders_still_offers_the_open_ones() {
        let open = open(&["/Users/demo/work/login"]);

        let choices = Folders::default().choices(Some(&open), "", None, 8);

        let Choices::Browse(Shown { recent, nearby, .. }) = choices else {
            panic!("没有在搜索：{choices:?}");
        };
        assert_eq!(paths(&recent), ["/Users/demo/work/login"]);
        assert!(nearby.is_empty());
    }

    #[test]
    fn going_up_stops_at_the_top() {
        let up = |path: &str| {
            let listing = Listing {
                path: path.to_owned(),
                names: vec!["x".to_owned()],
                more: false,
            };
            (
                listing.parent().map(str::to_owned),
                listing.folders()[0].path.clone(),
            )
        };

        assert_eq!(up("/a/b"), (Some("/a".to_owned()), "/a/b/x".to_owned()));
        assert_eq!(up("/a"), (Some("/".to_owned()), "/a/x".to_owned()));
        assert_eq!(up("/"), (None, "/x".to_owned()));
    }

    #[test]
    fn only_the_home_folder_itself_is_shortened() {
        assert_eq!(short("/Users/demo/work", "/Users/demo"), "~/work");
        assert_eq!(short("/Users/demo", "/Users/demo"), "~");
        assert_eq!(
            short("/Users/demo2/work", "/Users/demo"),
            "/Users/demo2/work"
        );
        assert_eq!(short("/work", ""), "/work");
    }
}
