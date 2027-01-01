//! 新建工作区时给手机选目录用：列出一个文件夹里的文件夹，并记住用过的目录。

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// 一次最多列出多少个。再多手机上也翻不过来，可以改为输入路径。
const MAX_NAMES: usize = 500;
/// 记住几个用过的目录。
const MAX_RECENT: usize = 10;
/// 等一个文件夹读出来的上限。
///
/// “桌面”“文稿”“下载”这类文件夹第一次读时，系统会在 Mac 上弹框问是否允许，读取一直等到有人点；人多半不在 Mac 旁边。
const READ_LIMIT: Duration = Duration::from_secs(3);

/// 主目录。
pub(crate) fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
}

/// 新建工作区时用过的目录，最近的在前。有路径时每次改动都写回文件。
#[derive(Debug, Default)]
pub(crate) struct RecentFolders {
    path: Option<PathBuf>,
    folders: Vec<String>,
}

impl RecentFolders {
    /// 从文件读取。没有这个文件，或读不懂时从空的开始：只是少了几个快捷的选项。
    pub(crate) fn load(path: PathBuf) -> Self {
        let folders = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            path: Some(path),
            folders,
        }
    }

    pub(crate) fn list(&self) -> &[String] {
        &self.folders
    }

    /// 记下刚用过的一个。
    pub(crate) fn used(&mut self, folder: &str) {
        self.folders.retain(|known| known != folder);
        self.folders.insert(0, folder.to_owned());
        self.folders.truncate(MAX_RECENT);
        if let Some(path) = &self.path
            && let Ok(bytes) = serde_json::to_vec(&self.folders)
        {
            // 记不下来不影响这一次，只是下次启动不记得它。
            let _ = std::fs::write(path, bytes);
        }
    }
}

/// 从哪里开始找：用过的目录多半在的那个文件夹，一样多时取靠前的；都没有时是主目录。
pub(crate) fn start(used: &[String], home: &Path) -> PathBuf {
    let mut places: Vec<(&Path, usize)> = Vec::new();
    for (index, folder) in used.iter().enumerate() {
        if used[..index].contains(folder) {
            continue;
        }
        let folder = Path::new(folder);
        // 主目录的上一级里只有各个用户，从它自己开始。
        let place = match folder.parent() {
            Some(parent) if folder != home => parent,
            _ => folder,
        };
        match places.iter_mut().find(|(known, _)| *known == place) {
            Some((_, times)) => *times += 1,
            None => places.push((place, 1)),
        }
    }
    let most = places.iter().map(|(_, times)| *times).max();
    places
        .iter()
        .find(|(_, times)| Some(*times) == most)
        .map_or(home, |(place, _)| place)
        .to_path_buf()
}

/// `folder` 里的文件夹的名称，不分大小写排序，隐藏的不算；太多时只给前面的，第二项为真。
///
/// # 错误
/// 文件夹不存在，或没有权限读取时返回错误。
fn names(folder: &Path) -> io::Result<(Vec<String>, bool)> {
    let mut names: Vec<String> = std::fs::read_dir(folder)?
        .flatten()
        .filter(|entry| match entry.file_type() {
            // 链接要看它指向的是什么。
            Ok(kind) if kind.is_symlink() => entry.path().is_dir(),
            Ok(kind) => kind.is_dir(),
            Err(_) => false,
        })
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| !name.starts_with('.'))
        .collect();
    names.sort_by_cached_key(|name| (name.to_lowercase(), name.clone()));
    let more = names.len() > MAX_NAMES;
    names.truncate(MAX_NAMES);
    Ok((names, more))
}

/// 在后台线程里做一件可能卡住的读取，不占用网络线程。到时间没有做完返回空，那个线程等到能做完时自己结束。
async fn within<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let work = tokio::task::spawn_blocking(work);
    tokio::time::timeout(READ_LIMIT, work).await.ok()?.ok()
}

/// 读出 `folder` 里的文件夹，见 [`names`]。
///
/// # 错误
/// 除了 [`names`] 的错误，到时间没有读出来时返回 [`io::ErrorKind::TimedOut`]。
pub(crate) async fn read(folder: PathBuf) -> io::Result<(Vec<String>, bool)> {
    within(move || names(&folder))
        .await
        .unwrap_or_else(|| Err(io::ErrorKind::TimedOut.into()))
}

/// 只留下现在还在的目录。
pub(crate) async fn present(folders: Vec<String>) -> Vec<String> {
    let still_there = |folder: &String| Path::new(folder).is_dir();
    within(move || folders.into_iter().filter(still_there).collect())
        .await
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(used: &[&str]) -> String {
        let used: Vec<String> = used.iter().map(|&folder| folder.to_owned()).collect();
        start(&used, Path::new("/Users/demo"))
            .to_string_lossy()
            .into_owned()
    }

    #[test]
    fn starts_where_most_of_the_used_folders_are() {
        assert_eq!(at(&[]), "/Users/demo");
        assert_eq!(at(&["/Users/demo/a/x", "/Users/demo/b/y"]), "/Users/demo/a");
        assert_eq!(
            at(&["/Users/demo/a/x", "/Users/demo/b/y", "/Users/demo/b/z"]),
            "/Users/demo/b"
        );
        // 刚建的工作区既是用过的，又是现有的，只算一次。
        assert_eq!(at(&["/a/x/src", "/a/y", "/a/z", "/a/x/src"]), "/a");
        // 在主目录里开的工作区很常见，它的上一级没有可选的。
        assert_eq!(at(&["/Users/demo"]), "/Users/demo");
        assert_eq!(at(&["/"]), "/");
    }

    #[test]
    fn a_folder_with_too_many_folders_says_so() {
        let dir = tempfile::tempdir().unwrap();
        for index in 0..=MAX_NAMES {
            std::fs::create_dir(dir.path().join(format!("p{index:04}"))).unwrap();
        }

        let (names, more) = names(dir.path()).unwrap();

        assert_eq!(names.len(), MAX_NAMES);
        assert!(more);
    }

    #[test]
    fn only_the_latest_folders_are_remembered() {
        let mut recent = RecentFolders::default();
        for index in 0..MAX_RECENT + 3 {
            recent.used(&format!("/work/p{index}"));
        }
        recent.used("/work/p5");

        assert_eq!(recent.list().len(), MAX_RECENT);
        assert_eq!(recent.list()[..2], ["/work/p5", "/work/p12"]);
    }
}
