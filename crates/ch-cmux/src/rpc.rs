use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

use crate::error::CmuxError;

/// cmux 本地接口的请求应答客户端。每次调用新建一条连接。
pub struct RpcClient {
    socket_path: PathBuf,
    timeout: Duration,
    next_id: AtomicU64,
}

impl RpcClient {
    /// 用指定的接口路径创建客户端，默认超时 10 秒。
    pub fn new(socket_path: impl Into<PathBuf>) -> Self {
        Self {
            socket_path: socket_path.into(),
            timeout: Duration::from_secs(10),
            next_id: AtomicU64::new(1),
        }
    }

    /// 修改单次调用的超时时间。
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// cmux 接口的默认路径：`$HOME/.local/state/cmux/cmux.sock`。
    pub fn default_socket_path() -> PathBuf {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        home.join(".local/state/cmux/cmux.sock")
    }

    /// 接口路径。
    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// 调用一个方法并等待应答。
    ///
    /// # 错误
    /// cmux 未运行返回 [`CmuxError::NotRunning`]；不让我们连接返回 [`CmuxError::Refused`]；
    /// cmux 报错返回 [`CmuxError::Rpc`]；超时返回 [`CmuxError::Timeout`]；应答格式不符返回 [`CmuxError::Protocol`]。
    pub async fn call(&self, method: &str, params: Value) -> Result<Value, CmuxError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed).to_string();
        match tokio::time::timeout(self.timeout, self.exchange(&id, method, params)).await {
            Ok(result) => result,
            Err(_) => Err(CmuxError::Timeout),
        }
    }

    async fn exchange(&self, id: &str, method: &str, params: Value) -> Result<Value, CmuxError> {
        let stream = connect(&self.socket_path).await?;
        let (read, mut write) = stream.into_split();
        let mut line = json!({"id": id, "method": method, "params": params}).to_string();
        line.push('\n');
        // 不让我们连接时，cmux 不等请求就回一句话并断开：写不进去也要先看它说了什么。
        let sent = write.write_all(line.as_bytes()).await;
        let mut reply = String::new();
        if BufReader::new(read).read_line(&mut reply).await? == 0 {
            sent?;
            return Err(CmuxError::NotRunning);
        }
        parse_reply(id, &reply)
    }
}

/// 连接 cmux 接口。接口文件不存在或拒绝连接都视为 cmux 未运行。
pub(crate) async fn connect(path: &Path) -> Result<UnixStream, CmuxError> {
    match UnixStream::connect(path).await {
        Ok(stream) => Ok(stream),
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::NotFound | ErrorKind::ConnectionRefused
            ) =>
        {
            Err(CmuxError::NotRunning)
        }
        Err(error) => Err(CmuxError::Io(error)),
    }
}

fn parse_reply(id: &str, line: &str) -> Result<Value, CmuxError> {
    // 正常的应答都是 JSON。这句话的其余部分跟随系统语言，不能用来判断。
    if line.starts_with("ERROR:") {
        return Err(CmuxError::Refused);
    }
    let mut reply: Value = serde_json::from_str(line.trim_end())
        .map_err(|error| CmuxError::Protocol(error.to_string()))?;
    if reply.get("id").and_then(Value::as_str) != Some(id) {
        return Err(CmuxError::Protocol("应答的 id 与请求不符".to_owned()));
    }
    if reply.get("ok").and_then(Value::as_bool) == Some(true) {
        return Ok(reply
            .get_mut("result")
            .map(Value::take)
            .unwrap_or(Value::Null));
    }
    let field = |name: &str| {
        reply
            .get("error")
            .and_then(|error| error.get(name))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    Err(CmuxError::Rpc {
        code: field("code"),
        message: field("message"),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::testing::{FakeCmuxServer, FakeReply};

    #[tokio::test]
    async fn call_returns_result_on_ok() {
        let server = FakeCmuxServer::start(|_, _| FakeReply::Ok(json!({"pong": true})));
        let client = RpcClient::new(server.socket_path());

        let result = client.call("system.ping", json!({})).await.unwrap();

        assert_eq!(result, json!({"pong": true}));
        assert_eq!(server.requests()[0]["method"], "system.ping");
    }

    #[tokio::test]
    async fn call_maps_rpc_error() {
        let server = FakeCmuxServer::start(|_, _| FakeReply::Err {
            code: "method_not_found".to_owned(),
            message: "Unknown method".to_owned(),
        });
        let client = RpcClient::new(server.socket_path());

        let error = client.call("no.such", json!({})).await.unwrap_err();

        assert!(
            matches!(error, CmuxError::Rpc { ref code, .. } if code == "method_not_found"),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn call_reports_not_running_when_socket_missing() {
        let dir = tempfile::tempdir().unwrap();
        let client = RpcClient::new(dir.path().join("missing"));

        let error = client.call("system.ping", json!({})).await.unwrap_err();

        assert!(matches!(error, CmuxError::NotRunning), "{error:?}");
    }

    /// 没有放开权限时，cmux 不看请求，回一句话就断开。这句话跟随系统语言，只有开头不变。
    #[tokio::test]
    async fn call_tells_a_cmux_that_refuses_us_from_one_that_is_not_running() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cmux.sock");
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let _ = stream.write_all("ERROR: 拒绝访问\n".as_bytes()).await;
            }
        });
        let client = RpcClient::new(&path);

        // 断开可能早于也可能晚于我们写请求，两种顺序都要认得出来。
        for _ in 0..50 {
            let error = client.call("system.ping", json!({})).await.unwrap_err();
            assert!(matches!(error, CmuxError::Refused), "{error:?}");
        }
    }

    #[tokio::test]
    async fn call_times_out() {
        let server = FakeCmuxServer::start(|_, _| FakeReply::Hang);
        let client = RpcClient::new(server.socket_path()).with_timeout(Duration::from_millis(100));

        let error = client.call("system.ping", json!({})).await.unwrap_err();

        assert!(matches!(error, CmuxError::Timeout), "{error:?}");
    }

    #[tokio::test]
    async fn call_rejects_mismatched_id() {
        let server = FakeCmuxServer::start(|_, _| {
            FakeReply::Raw(json!({"id": "someone-else", "ok": true, "result": {}}).to_string())
        });
        let client = RpcClient::new(server.socket_path());

        let error = client.call("system.ping", json!({})).await.unwrap_err();

        assert!(
            matches!(error, CmuxError::Protocol(ref text) if text.contains("id")),
            "{error:?}"
        );
    }
}
