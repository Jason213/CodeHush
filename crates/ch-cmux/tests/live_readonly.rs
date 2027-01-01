//! 对真实 cmux 的测试。默认忽略，用 `cargo test -p ch-cmux -- --ignored` 运行。
//! 除了最后两个会新建并关闭一个临时工作区，其余都是只读的。

use ch_cmux::{CmuxApi, RpcClient, SocketCmux};

fn live() -> SocketCmux {
    SocketCmux::new(RpcClient::new(RpcClient::default_socket_path()))
}

#[tokio::test]
#[ignore = "需要本机正在运行 cmux"]
async fn live_lists_workspaces_and_surfaces() {
    let api = live();

    let workspaces = api.workspaces().await.unwrap();

    assert!(!workspaces.is_empty(), "至少应有一个工作区");
    let surfaces = api.surfaces(&workspaces[0].id).await.unwrap();
    assert!(!surfaces.is_empty(), "工作区里至少应有一个 surface");
}

#[tokio::test]
#[ignore = "需要本机正在运行 cmux"]
async fn live_reads_input_state_of_first_terminal() {
    let api = live();
    let workspaces = api.workspaces().await.unwrap();
    let mut checked = 0;
    for workspace in &workspaces {
        for surface in api.surfaces(&workspace.id).await.unwrap() {
            if surface.is_terminal {
                api.input_state(&surface.id).await.unwrap();
                checked += 1;
            }
        }
    }

    assert!(checked > 0, "至少应读到一个终端的输入状态");
}

/// 找到真实的 Codex 会话并看有没有提问在等回答，只输出计数和耗时。
#[tokio::test]
#[ignore = "需要本机正在运行 cmux"]
async fn live_looks_for_codex_questions_counting_only() {
    use std::sync::Arc;
    use std::time::Instant;

    use ch_cmux::SessionDirectory;

    let api = Arc::new(live());
    let started = Instant::now();
    let rollouts = api.agents().await.unwrap().rollouts;
    let bytes = |path| std::fs::metadata(path).map_or(0, |file| file.len());
    println!(
        "Codex 会话 {} 个，记录共 {} MiB，定位用了 {:?}",
        rollouts.len(),
        rollouts.values().map(bytes).sum::<u64>() >> 20,
        started.elapsed()
    );
    let directory = SessionDirectory::new(api);
    for round in ["第一次全量刷新", "再次全量刷新"] {
        let started = Instant::now();
        directory.refresh_all().await;
        println!("{round} {:?}", started.elapsed());
    }
    let started = Instant::now();
    directory.refresh_questions().await;
    let snapshot = directory.snapshot();
    let sessions = snapshot.workspaces.iter().flat_map(|w| &w.sessions);
    println!(
        "只看提问 {:?}，在等回答 {} 个",
        started.elapsed(),
        sessions.filter(|session| session.question).count()
    );
    assert!(snapshot.available());
}

/// 对真实会话定位并读取对话记录，只输出计数，不输出任何内容。
#[tokio::test]
#[ignore = "需要本机正在运行 cmux"]
async fn live_reads_a_real_transcript_counting_only() {
    use std::time::Instant;

    use ch_cmux::{Speaker, read_page};

    let api = SocketCmux::new(RpcClient::new(RpcClient::default_socket_path()));
    let mut found = None;
    let mut calls = Vec::new();
    'search: for workspace in api.workspaces().await.unwrap() {
        for surface in api.surfaces(&workspace.id).await.unwrap() {
            if !surface.is_terminal {
                continue;
            }
            let started = Instant::now();
            let transcript = api.transcript(&surface.id).await.unwrap();
            calls.push(started.elapsed().as_millis());
            if let Some(transcript) = transcript {
                found = Some(transcript);
                break 'search;
            }
        }
    }
    println!("定位记录文件的耗时(毫秒)：{calls:?}");
    let transcript = found.expect("没有找到带对话记录的会话");
    let bytes = std::fs::metadata(&transcript.path).unwrap().len();

    let (mut pages, mut users, mut replies, mut tools, mut longest) = (0, 0, 0, 0, 0);
    let mut before = None;
    let started = Instant::now();
    let mut first_page = None;
    loop {
        let page = read_page(&transcript, before).unwrap();
        pages += 1;
        for item in &page.items {
            match item.speaker {
                Speaker::User => users += 1,
                Speaker::Assistant => replies += 1,
                Speaker::Tool => tools += 1,
            }
            longest = longest.max(item.text.chars().count());
        }
        if first_page.is_none() {
            first_page = Some((page.items.len(), started.elapsed().as_millis()));
        }
        before = page.next_before;
        if before.is_none() || pages >= 2000 {
            break;
        }
    }
    println!(
        "文件 {bytes} 字节；共 {pages} 页；用户 {users} 条、回复 {replies} 条、工具 {tools} 条；最长 {longest} 字；首页 {first_page:?}(条数, 毫秒)；全部读完 {} 毫秒",
        started.elapsed().as_millis()
    );
    assert!(users + replies + tools > 0);
}

/// 统计真实 cmux 里各终端会话的状态分布，只输出计数。用来确认“等待确认”在真实数据里长什么样。
#[tokio::test]
#[ignore = "需要本机正在运行 cmux"]
async fn live_counts_session_states() {
    use std::collections::BTreeMap;

    let api = live();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut terminals = 0;
    for workspace in api.workspaces().await.unwrap() {
        for surface in api.surfaces(&workspace.id).await.unwrap() {
            if !surface.is_terminal {
                continue;
            }
            terminals += 1;
            let input = api.input_state(&surface.id).await.unwrap();
            let key = format!(
                "agent={} lifecycle={:?} prompt={:?} blocks_typing={}",
                input.agent, input.lifecycle, input.prompt, input.blocks_typing
            );
            *counts.entry(key).or_default() += 1;
        }
    }
    println!("终端会话 {terminals} 个");
    for (key, count) in &counts {
        println!("{count} 个：{key}");
    }
    assert!(terminals > 0);
}

/// 对每个带 Codex 记录的真实会话：定位到的应是 Codex 进程正在写的那份文件。只输出计数和耗时，不输出内容。
#[tokio::test]
#[ignore = "需要本机正在运行 cmux，且有终端里开着 Codex"]
async fn live_finds_the_rollout_each_codex_process_is_writing() {
    use std::time::{Instant, SystemTime};

    use ch_cmux::{Speaker, TranscriptFormat, read_page};

    let api = live();
    let mut found = 0;
    for workspace in api.workspaces().await.unwrap() {
        for surface in api.surfaces(&workspace.id).await.unwrap() {
            if !surface.is_terminal {
                continue;
            }
            let started = Instant::now();
            let Some(transcript) = api.transcript(&surface.id).await.unwrap() else {
                continue;
            };
            if transcript.format != TranscriptFormat::Codex {
                continue;
            }
            let locate = started.elapsed().as_millis();
            let again = Instant::now();
            assert_eq!(
                api.transcript(&surface.id).await.unwrap(),
                Some(transcript.clone())
            );
            let locate_again = again.elapsed().as_millis();
            found += 1;
            let meta = std::fs::metadata(&transcript.path).unwrap();
            let idle = SystemTime::now()
                .duration_since(meta.modified().unwrap())
                .unwrap_or_default()
                .as_secs();
            let started = Instant::now();
            let page = read_page(&transcript, None).unwrap();
            let read = started.elapsed().as_millis();
            let count = |speaker| {
                page.items
                    .iter()
                    .filter(|item| item.speaker == speaker)
                    .count()
            };
            println!(
                "会话 {}：定位 {locate} 毫秒(再次 {locate_again} 毫秒)；文件 {} 字节，{idle} 秒前写过；最新一页 {} 条(用户 {}、回复 {}、工具 {})，读取 {read} 毫秒，还有更早的 {}",
                &surface.id[..8],
                meta.len(),
                page.items.len(),
                count(Speaker::User),
                count(Speaker::Assistant),
                count(Speaker::Tool),
                page.next_before.is_some(),
            );
            assert!(!page.items.is_empty(), "正在用的 Codex 会话应当读得到对话");
        }
    }
    assert!(found > 0, "没有找到开着 Codex 的会话");
}

/// 在真实 cmux 里新建一个临时工作区，再往里加一个终端，核对后关闭。只开终端，不启动任何 agent。
#[tokio::test]
#[ignore = "需要本机正在运行 cmux；会新建并关闭一个临时工作区"]
async fn live_creates_a_workspace_and_a_terminal_then_closes_them() {
    const TITLE: &str = "轻码新建实测(临时)";
    let api = live();
    let before = api.workspaces().await.unwrap().len();

    let created = api.create_workspace("/tmp", TITLE, "").await.unwrap();
    let terminal = api.create_terminal(&created.workspace_id, "").await;

    // 清单比新建的应答晚几十毫秒，等它跟上。
    let started = std::time::Instant::now();
    let mut after = api.workspaces().await.unwrap();
    while after.len() == before && started.elapsed().as_secs() < 2 {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        after = api.workspaces().await.unwrap();
    }
    let lag = started.elapsed().as_millis();
    let surfaces = api.surfaces(&created.workspace_id).await.unwrap();
    // 先关掉再核对：核对失败时也不留下临时工作区。
    let closed = RpcClient::new(RpcClient::default_socket_path())
        .call(
            "workspace.close",
            serde_json::json!({"workspace_id": created.workspace_id}),
        )
        .await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let left = api.workspaces().await.unwrap().len();
    println!(
        "新建前 {before} 个工作区，新建后 {} 个(清单 {lag} 毫秒后跟上)，关闭后 {left} 个；新工作区里 {} 个终端",
        after.len(),
        surfaces.len()
    );
    assert!(closed.is_ok(), "关闭临时工作区失败：{closed:?}");
    let terminal = terminal.unwrap();
    assert_eq!(left, before);
    let workspace = after
        .iter()
        .find(|workspace| workspace.id == created.workspace_id)
        .expect("清单里应有新工作区");
    assert_eq!(workspace.title, TITLE);
    assert_eq!(workspace.directory, "/tmp");
    assert_eq!(terminal.workspace_id, created.workspace_id);
    let ids: Vec<&str> = surfaces.iter().map(|surface| surface.id.as_str()).collect();
    assert_eq!(surfaces.len(), 2);
    assert!(ids.contains(&created.surface_id.as_str()));
    assert!(ids.contains(&terminal.surface_id.as_str()));
    assert!(surfaces.iter().all(|surface| surface.is_terminal));
}

/// 在真实 cmux 的一个临时工作区里改名、清空名称，再逐个关掉里面的终端，关最后一个时工作区一起关闭。
#[tokio::test]
#[ignore = "需要本机正在运行 cmux；会新建并关闭一个临时工作区"]
async fn live_renames_and_closes_sessions() {
    let api = live();
    let before = api.workspaces().await.unwrap().len();
    let created = api
        .create_workspace("/tmp", "轻码改名实测(临时)", "")
        .await
        .unwrap();
    let workspace = created.workspace_id.as_str();

    // 改完以后清单过几十毫秒才跟上，而且 cmux 会缓存它。
    let listed = async || {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        api.expire_surfaces();
        api.surfaces(workspace).await
    };
    let steps = async {
        let other = api.create_terminal(workspace, "").await?.surface_id;
        api.rename_session(workspace, &other, "临时会话").await?;
        api.rename_workspace(workspace, "临时工作区").await?;
        let named = listed().await?;
        let titled = api.workspaces().await?;
        api.rename_session(workspace, &other, "").await?;
        let cleared = listed().await?;
        api.close_session(workspace, &other).await?;
        let left = listed().await?;
        api.close_session(workspace, &created.surface_id).await?;
        Ok::<_, ch_cmux::CmuxError>((other, named, titled, cleared, left))
    }
    .await;
    // 先确认关掉了再核对：核对失败时也不留下临时工作区。已经关掉时这一步会报错，不用管。
    let _ = RpcClient::new(RpcClient::default_socket_path())
        .call(
            "workspace.close",
            serde_json::json!({"workspace_id": workspace, "force": true}),
        )
        .await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(api.workspaces().await.unwrap().len(), before);

    let (other, named, titled, cleared, left) = steps.unwrap();
    let title = |surfaces: &[ch_cmux::SurfaceInfo]| {
        let mut surfaces = surfaces.iter();
        surfaces
            .find(|surface| surface.id == other)
            .map(|surface| surface.title.clone())
    };
    assert_eq!(title(&named).as_deref(), Some("临时会话"));
    assert!(
        titled
            .iter()
            .any(|one| one.id == workspace && one.title == "临时工作区")
    );
    let cleared = title(&cleared).expect("清空名称不会关掉会话");
    assert!(!cleared.is_empty() && cleared != "临时会话");
    assert_eq!(left.len(), 1);
}

/// 往真实 cmux 的一个临时工作区里整段提交文字、翻页、退格，核对里面的程序实际收到的字节。
///
/// `terminal.paste` 不在 cmux 的公开文档里，升级 cmux 以后要靠这条测试确认它还是这样工作。
#[tokio::test]
#[ignore = "需要本机正在运行 cmux；会新建并关闭一个临时工作区"]
async fn live_pastes_as_one_piece_and_submits_after_a_pause() {
    use std::time::Duration;

    use ch_cmux::TerminalKey;

    /// 像 agent 一样打开括号粘贴，把收到的每一段输入连同时刻(毫秒)记下来。
    const READER: &str = r#"
import os, sys, termios, time, tty
log = open(sys.argv[1], "ab", buffering=0)
old = termios.tcgetattr(0)
tty.setraw(0)
sys.stdout.write("\x1b[?2004h")
sys.stdout.flush()
log.write(b"ready\n")
while True:
    data = os.read(0, 4096)
    log.write(f"{time.time() * 1000:.0f} {data.hex()}\n".encode())
"#;
    let dir = tempfile::tempdir().unwrap();
    let (script, log) = (dir.path().join("reader.py"), dir.path().join("log"));
    std::fs::write(&script, READER).unwrap();
    let start = format!("python3 -I {} {}\r", script.display(), log.display());
    let api = live();
    let created = api
        .create_workspace("/tmp", "轻码发送实测(临时)", &start)
        .await
        .unwrap();
    let surface = created.surface_id.as_str();
    for _ in 0..100 {
        if std::fs::read_to_string(&log).is_ok_and(|text| text.starts_with("ready")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let submitted = api.paste_text(surface, "第一行\n第二行", true).await;
    let kept = api.paste_text(surface, "先放着", false).await;
    let up = api.send_key(surface, TerminalKey::PageUp).await;
    let down = api.send_key(surface, TerminalKey::PageDown).await;
    let back = api.send_key(surface, TerminalKey::Backspace).await;
    tokio::time::sleep(Duration::from_millis(300)).await;

    let seen = std::fs::read_to_string(&log).unwrap_or_default();
    // 先关掉再核对：核对失败时也不留下临时工作区。
    let closed = RpcClient::new(RpcClient::default_socket_path())
        .call(
            "workspace.close",
            serde_json::json!({"workspace_id": created.workspace_id, "force": true}),
        )
        .await;
    assert!(closed.is_ok(), "关闭临时工作区失败：{closed:?}");
    let input: Vec<(u64, &str)> = seen
        .lines()
        .skip(1)
        .filter_map(|line| line.split_once(' '))
        .map(|(at, hex)| (at.parse().unwrap(), hex))
        .collect();
    let hex = |text: &str| -> String { text.bytes().map(|byte| format!("{byte:02x}")).collect() };
    let enter = input.iter().position(|(_, data)| *data == "0d");
    let enter = enter.unwrap_or_else(|| panic!("没有单独到达的回车：{input:?}"));
    let before: String = input[..enter].iter().map(|(_, data)| *data).collect();
    let after: String = input[enter + 1..].iter().map(|(_, data)| *data).collect();
    let pause = input[enter].0 - input[enter - 1].0;
    println!("回车比文字晚 {pause} 毫秒");
    assert!(submitted.unwrap());
    assert!(!kept.unwrap());
    up.unwrap();
    down.unwrap();
    back.unwrap();
    assert_eq!(before, hex("\x1b[200~第一行\n第二行\x1b[201~"));
    assert_eq!(after, hex("\x1b[200~先放着\x1b[201~\x1b[5~\x1b[6~\x7f"));
    // Codex 把粘贴之后 120 毫秒内到达的回车当成文字里的换行。
    assert!(pause > 120, "回车只晚了 {pause} 毫秒");
}
