use std::path::Path;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};

use crate::error::CmuxError;
use crate::rpc::connect;

/// cmux 事件流里的一条事件。负载不解析，只取路由需要的字段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CmuxEvent {
    /// 本次 cmux 进程内递增的序号，用于断点续传。
    pub seq: u64,
    /// 事件名称，如 `agent.hook.Stop`。
    pub name: String,
    /// 粗分类，如 `agent`、`feed`。
    pub category: String,
    /// 相关的 surface，未知时为空。
    pub surface_id: Option<String>,
    /// 相关的工作区，未知时为空。
    pub workspace_id: Option<String>,
}

/// 事件流里的一帧。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventFrame {
    /// 订阅应答，总是第一帧。
    Ack {
        /// 请求的序号已不在 cmux 的保留范围内，需要用完整快照对齐。
        gap: bool,
        /// cmux 当前最新的序号。
        latest_seq: u64,
    },
    /// 一条事件。
    Event(CmuxEvent),
    /// 心跳，没有事件时用来确认连接仍然有效。
    Heartbeat,
}

/// 对 cmux 事件流的一次订阅，占用一条长连接。
pub struct EventStream {
    lines: Lines<BufReader<OwnedReadHalf>>,
    // 写端要一直持有：提前关闭会让 cmux 结束这次订阅。
    _write: OwnedWriteHalf,
}

impl EventStream {
    /// 订阅事件流。
    ///
    /// `after_seq` 为上次处理到的序号，首次订阅传空；`categories` 为空表示不过滤。
    ///
    /// # 错误
    /// cmux 未运行返回 [`CmuxError::NotRunning`]。
    pub async fn connect(
        socket_path: &Path,
        after_seq: Option<u64>,
        categories: &[&str],
    ) -> Result<Self, CmuxError> {
        let (read, mut write) = connect(socket_path).await?.into_split();
        let mut params = json!({"categories": categories});
        if let Some(seq) = after_seq {
            params["after_seq"] = json!(seq);
        }
        let mut line =
            json!({"id": "events", "method": "events.stream", "params": params}).to_string();
        line.push('\n');
        write.write_all(line.as_bytes()).await?;
        Ok(Self {
            lines: BufReader::new(read).lines(),
            _write: write,
        })
    }

    /// 等待下一帧。不认识的帧类型会被跳过。
    ///
    /// # 错误
    /// 连接被关闭返回 [`CmuxError::NotRunning`]。
    pub async fn next(&mut self) -> Result<EventFrame, CmuxError> {
        loop {
            let Some(line) = self.lines.next_line().await? else {
                return Err(CmuxError::NotRunning);
            };
            let frame: Value = serde_json::from_str(&line)
                .map_err(|error| CmuxError::Protocol(error.to_string()))?;
            if let Some(parsed) = parse_frame(&frame)? {
                return Ok(parsed);
            }
        }
    }
}

/// 解析一帧。不认识的帧类型返回空，由调用方跳过。
fn parse_frame(frame: &Value) -> Result<Option<EventFrame>, CmuxError> {
    let text = |name: &str| frame.get(name).and_then(Value::as_str).map(str::to_owned);
    if frame.get("ok").and_then(Value::as_bool) == Some(false) {
        let field = |name: &str| {
            frame
                .get("error")
                .and_then(|error| error.get(name))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        return Err(CmuxError::Rpc {
            code: field("code"),
            message: field("message"),
        });
    }
    Ok(match frame.get("type").and_then(Value::as_str) {
        Some("ack") => {
            let resume = frame.get("resume");
            Some(EventFrame::Ack {
                gap: resume
                    .and_then(|r| r.get("gap"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                latest_seq: resume
                    .and_then(|r| r.get("latest_seq"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
            })
        }
        Some("event") => {
            let seq = frame
                .get("seq")
                .and_then(Value::as_u64)
                .ok_or_else(|| CmuxError::Protocol("事件缺少序号".to_owned()))?;
            Some(EventFrame::Event(CmuxEvent {
                seq,
                name: text("name").unwrap_or_default(),
                category: text("category").unwrap_or_default(),
                surface_id: text("surface_id"),
                workspace_id: text("workspace_id"),
            }))
        }
        Some("heartbeat") => Some(EventFrame::Heartbeat),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::testing::{FakeCmuxServer, FakeReply};

    fn ack(gap: bool) -> String {
        json!({"type": "ack", "protocol": "cmux-events", "resume": {"gap": gap, "latest_seq": 125}})
            .to_string()
    }

    fn event() -> String {
        json!({
            "type": "event", "seq": 126, "name": "agent.hook.Stop", "category": "agent",
            "surface_id": "S1", "workspace_id": "W1", "pane_id": null,
            "payload": {"hook_event_name": "Stop"}
        })
        .to_string()
    }

    fn heartbeat() -> String {
        json!({"type": "heartbeat", "latest_seq": 126}).to_string()
    }

    fn serve(frames: Vec<String>) -> FakeCmuxServer {
        FakeCmuxServer::start(move |_, _| FakeReply::Stream(frames.clone()))
    }

    #[tokio::test]
    async fn parses_ack_event_and_heartbeat() {
        let server = serve(vec![ack(false), event(), heartbeat()]);
        let mut stream = EventStream::connect(server.socket_path(), None, &[])
            .await
            .unwrap();

        assert_eq!(
            stream.next().await.unwrap(),
            EventFrame::Ack {
                gap: false,
                latest_seq: 125
            }
        );
        assert_eq!(
            stream.next().await.unwrap(),
            EventFrame::Event(CmuxEvent {
                seq: 126,
                name: "agent.hook.Stop".into(),
                category: "agent".into(),
                surface_id: Some("S1".into()),
                workspace_id: Some("W1".into()),
            })
        );
        assert_eq!(stream.next().await.unwrap(), EventFrame::Heartbeat);
    }

    #[tokio::test]
    async fn ack_reports_gap() {
        let server = serve(vec![ack(true)]);
        let mut stream = EventStream::connect(server.socket_path(), Some(7), &[])
            .await
            .unwrap();

        assert_eq!(
            stream.next().await.unwrap(),
            EventFrame::Ack {
                gap: true,
                latest_seq: 125
            }
        );
    }

    #[tokio::test]
    async fn request_carries_after_seq_and_categories() {
        let server = serve(vec![ack(false)]);
        let mut stream = EventStream::connect(server.socket_path(), Some(42), &["feed", "agent"])
            .await
            .unwrap();
        stream.next().await.unwrap();

        let request = &server.requests()[0];
        assert_eq!(request["method"], "events.stream");
        assert_eq!(
            request["params"],
            json!({"after_seq": 42, "categories": ["feed", "agent"]})
        );
    }

    #[tokio::test]
    async fn first_subscription_omits_after_seq() {
        let server = serve(vec![ack(false)]);
        let mut stream = EventStream::connect(server.socket_path(), None, &[])
            .await
            .unwrap();
        stream.next().await.unwrap();

        assert_eq!(server.requests()[0]["params"], json!({"categories": []}));
    }

    #[tokio::test]
    async fn closed_stream_is_not_running() {
        let server = serve(vec![ack(false)]);
        let mut stream = EventStream::connect(server.socket_path(), None, &[])
            .await
            .unwrap();
        stream.next().await.unwrap();

        let error = stream.next().await.unwrap_err();

        assert!(matches!(error, CmuxError::NotRunning), "{error:?}");
    }

    #[tokio::test]
    async fn unknown_frame_type_is_skipped() {
        let server = serve(vec![json!({"type": "mystery"}).to_string(), heartbeat()]);
        let mut stream = EventStream::connect(server.socket_path(), None, &[])
            .await
            .unwrap();

        assert_eq!(stream.next().await.unwrap(), EventFrame::Heartbeat);
    }

    #[tokio::test]
    async fn rejected_subscription_is_rpc_error() {
        let server = FakeCmuxServer::start(|_, _| FakeReply::Err {
            code: "unauthorized".to_owned(),
            message: "需要口令".to_owned(),
        });
        let mut stream = EventStream::connect(server.socket_path(), None, &[])
            .await
            .unwrap();

        let error = stream.next().await.unwrap_err();

        assert!(
            matches!(error, CmuxError::Rpc { ref code, .. } if code == "unauthorized"),
            "{error:?}"
        );
    }
}
