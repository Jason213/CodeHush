//! cmux 本地接口客户端：直连 cmux 的 Unix socket，按“每行一个 JSON”的约定收发。
//!
//! 所有对 cmux 的访问都收在这个 crate 里，接口变化时只改这里。

mod api;
mod directory;
mod error;
mod events;
mod model;
mod questions;
mod rpc;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
mod transcript;

pub use api::{CmuxApi, SocketCmux};
pub use directory::{
    CmuxLink, DirectorySnapshot, SessionDirectory, SessionEntry, SessionState, WorkspaceEntry,
    run_event_loop, should_refresh_all,
};
pub use error::CmuxError;
pub use events::{CmuxEvent, EventFrame, EventStream};
pub use model::{
    AgentKind, Agents, CreatedTerminal, InputState, Lifecycle, PromptState, SurfaceInfo,
    TerminalKey, WorkspaceInfo,
};
pub use rpc::RpcClient;
pub use transcript::{
    Speaker, Transcript, TranscriptFormat, TranscriptImage, TranscriptItem, TranscriptPage,
    read_image, read_page,
};
