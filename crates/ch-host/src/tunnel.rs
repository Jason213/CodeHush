//! 把本机的网页服务交给 Tailscale 转发，同一个 Tailscale 网络里的设备才打得开。

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::Deserialize;

/// 网页版没能对外提供的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebProblem {
    /// 没有安装 Tailscale。
    NotInstalled,
    /// Tailscale 没有连上：没登录或关掉了。
    NotConnected,
    /// 没有在 Tailscale 里开启 HTTPS 证书。
    NoHttps,
    /// 要用的端口已经被这台 Mac 上别的 Tailscale 转发占用。
    PortTaken,
    /// 其他原因。
    Failed,
}

/// 把本机的一个端口用 HTTPS 提供给别的设备。真实实现是 Tailscale，测试用替身。两个方法都会等外部程序，不要在网络线程上直接调用。
pub trait Tunnel: Send + Sync {
    /// 开始转发到本机的 `port`，返回对外的来源，形如 `https://主机名:8443`。重复调用没有害处。
    ///
    /// # 错误
    /// 见 [`WebProblem`]。
    fn open(&self, port: u16) -> Result<String, WebProblem>;

    /// 停止转发到本机的 `port`。转发的不是这个端口时不动它，也算成功。
    ///
    /// # 错误
    /// 没能停止，或看不出现在转发到哪里时返回错误。
    fn close(&self, port: u16) -> Result<(), WebProblem>;
}

/// 不经 Tailscale，网址只能在这台 Mac 上打开。联调时用，不动用户的 Tailscale 设置。
pub struct ThisMac;

impl Tunnel for ThisMac {
    fn open(&self, port: u16) -> Result<String, WebProblem> {
        Ok(format!("http://127.0.0.1:{port}"))
    }

    fn close(&self, _port: u16) -> Result<(), WebProblem> {
        Ok(())
    }
}

/// 对外用的端口。443 常被本机的其他网页服务占着(例如 Docker 里的)，两边同时用时连不上，所以不用默认的那个。
const PORT: u16 = 8443;
/// 一条命令最多等多久。
const LIMIT: Duration = Duration::from_secs(15);
/// 命令行可能的位置。应用从访达启动时没有终端里的 `PATH`，只能按位置找；官网版自带的不一定装了命令行的快捷方式。
const PROGRAMS: [&str; 3] = [
    "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
    "/usr/local/bin/tailscale",
    "/opt/homebrew/bin/tailscale",
];

/// 用 Tailscale 的 `serve` 转发。只对自己的 Tailscale 网络开放，不使用对公网开放的 Funnel。
pub struct Tailscale;

/// `tailscale status --json` 里用到的部分。
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Status {
    backend_state: String,
    /// 可以签发证书的主机名。没有开启 HTTPS 证书时为空。
    #[serde(default)]
    cert_domains: Option<Vec<String>>,
}

/// 对外的端口现在转发到哪里。
#[derive(Debug, PartialEq, Eq)]
enum Forward {
    /// 没有在用。
    Free,
    /// 整个端口以 HTTPS 只转发到本机的这个端口，并且没有向公网开放。
    To(u16),
    /// 有别的配置。
    Other,
}

/// 从 `tailscale status --json` 的输出得到这台 Mac 的主机名。
fn host_name(output: &[u8]) -> Result<String, WebProblem> {
    let status: Status = serde_json::from_slice(output).map_err(|_| WebProblem::Failed)?;
    if status.backend_state != "Running" {
        return Err(WebProblem::NotConnected);
    }
    status
        .cert_domains
        .and_then(|domains| domains.into_iter().next())
        .ok_or(WebProblem::NoHttps)
}

/// 从 `tailscale serve status --json` 的输出看对外端口的用途。
fn forward(output: &[u8]) -> Result<Forward, WebProblem> {
    let config: serde_json::Value =
        serde_json::from_slice(output).map_err(|_| WebProblem::Failed)?;
    let port = PORT.to_string();
    let entry = &config["TCP"][&port];
    if entry.is_null() {
        return Ok(Forward::Free);
    }
    let here = |host: &str| host.rsplit_once(':').is_some_and(|(_, at)| at == port);
    let public = config["AllowFunnel"].as_object().into_iter().flatten();
    if entry["HTTPS"] != true
        || public
            .into_iter()
            .any(|(host, on)| here(host) && on == true)
    {
        return Ok(Forward::Other);
    }
    let sites = config["Web"].as_object().into_iter().flatten();
    let mut handlers = sites
        .filter(|(host, _)| here(host))
        .filter_map(|(_, site)| site["Handlers"].as_object())
        .flatten();
    let to = match (handlers.next(), handlers.next()) {
        (Some((path, handler)), None) if path == "/" => handler["Proxy"]
            .as_str()
            .and_then(|to| to.strip_prefix("http://127.0.0.1:")?.parse().ok()),
        _ => None,
    };
    Ok(to.map_or(Forward::Other, Forward::To))
}

/// 运行一条命令，成功时返回它的输出。超过时限就结束它：没有开启 HTTPS 时 `serve` 会一直等用户去网页上确认。
fn run(arguments: &[&str]) -> Result<Vec<u8>, WebProblem> {
    let program = PROGRAMS
        .iter()
        .find(|program| Path::new(program).exists())
        .ok_or(WebProblem::NotInstalled)?;
    let mut child = Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| WebProblem::Failed)?;
    let output = child.stdout.take().map(|mut output| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = output.read_to_end(&mut bytes);
            bytes
        })
    });
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(None) if started.elapsed() < LIMIT => {
                std::thread::sleep(Duration::from_millis(50));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(WebProblem::Failed);
            }
        }
    }
    output
        .and_then(|output| output.join().ok())
        .ok_or(WebProblem::Failed)
}

impl Tunnel for Tailscale {
    fn open(&self, port: u16) -> Result<String, WebProblem> {
        let host = host_name(&run(&["status", "--json", "--peers=false"])?)?;
        match forward(&run(&["serve", "status", "--json"])?)? {
            Forward::To(current) if current == port => {}
            // 用户自己配的转发，不覆盖。
            Forward::To(_) | Forward::Other => return Err(WebProblem::PortTaken),
            Forward::Free => {
                run(&[
                    "serve",
                    "--bg",
                    "--yes",
                    &format!("--https={PORT}"),
                    &format!("http://127.0.0.1:{port}"),
                ])?;
            }
        }
        Ok(format!("https://{host}:{PORT}"))
    }

    fn close(&self, port: u16) -> Result<(), WebProblem> {
        if forward(&run(&["serve", "status", "--json"])?)? == Forward::To(port) {
            run(&["serve", &format!("--https={PORT}"), "off"])?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn bytes(value: serde_json::Value) -> Vec<u8> {
        value.to_string().into_bytes()
    }

    #[test]
    fn the_host_name_is_known_only_when_connected_with_https_enabled() {
        let status = |state: &str, domains: serde_json::Value| {
            host_name(&bytes(
                json!({"BackendState": state, "CertDomains": domains, "Self": {"DNSName": "mac.demo.ts.net."}}),
            ))
        };

        assert_eq!(
            status("Running", json!(["mac.demo.ts.net"])),
            Ok("mac.demo.ts.net".to_owned())
        );
        assert_eq!(status("Running", json!(null)), Err(WebProblem::NoHttps));
        assert_eq!(status("Running", json!([])), Err(WebProblem::NoHttps));
        assert_eq!(
            status("Stopped", json!(null)),
            Err(WebProblem::NotConnected)
        );
        assert_eq!(
            status("NeedsLogin", json!(null)),
            Err(WebProblem::NotConnected)
        );
        assert_eq!(host_name(b"not json"), Err(WebProblem::Failed));
    }

    #[test]
    fn a_forward_set_up_by_someone_else_is_told_apart() {
        let site = |handlers: serde_json::Value| {
            forward(&bytes(json!({
                "TCP": {"8443": {"HTTPS": true}, "443": {"HTTPS": true}},
                "Web": {
                    "mac.demo.ts.net:443": {"Handlers": {"/": {"Proxy": "http://127.0.0.1:3000"}}},
                    "mac.demo.ts.net:8443": {"Handlers": handlers},
                },
            })))
        };

        // 不加密，或者向公网开放的，不是我们设的，不能沿用。
        let same = |tcp: serde_json::Value, funnel: bool| {
            forward(&bytes(json!({
                "TCP": {"8443": tcp},
                "Web": {"mac.demo.ts.net:8443": {"Handlers": {"/": {"Proxy": "http://127.0.0.1:51234"}}}},
                "AllowFunnel": {"mac.demo.ts.net:8443": funnel},
            })))
        };
        assert_eq!(same(json!({"HTTPS": true}), false), Ok(Forward::To(51234)));
        assert_eq!(same(json!({"HTTPS": true}), true), Ok(Forward::Other));
        assert_eq!(same(json!({"HTTP": true}), false), Ok(Forward::Other));

        assert_eq!(forward(b"{}"), Ok(Forward::Free));
        assert_eq!(
            forward(&bytes(json!({"TCP": {"443": {"HTTPS": true}}}))),
            Ok(Forward::Free)
        );
        assert_eq!(
            site(json!({"/": {"Proxy": "http://127.0.0.1:51234"}})),
            Ok(Forward::To(51234))
        );
        assert_eq!(site(json!({"/": {"Path": "/srv"}})), Ok(Forward::Other));
        assert_eq!(
            site(
                json!({"/": {"Proxy": "http://127.0.0.1:1"}, "/b": {"Proxy": "http://127.0.0.1:2"}})
            ),
            Ok(Forward::Other)
        );
        assert_eq!(
            forward(&bytes(
                json!({"TCP": {"8443": {"TCPForward": "127.0.0.1:22"}}})
            )),
            Ok(Forward::Other)
        );
    }

    /// 会真的改这台 Mac 的 Tailscale 设置，结束时改回去；8443 端口已有别的转发时不动它，直接失败。
    #[test]
    #[ignore = "需要连着 Tailscale，并开启了 HTTPS 证书"]
    fn live_forwards_a_port_and_takes_it_back() {
        let state = || forward(&run(&["serve", "status", "--json"]).unwrap());
        assert_eq!(state(), Ok(Forward::Free));
        let address = Tailscale.open(1).unwrap();
        assert!(address.starts_with("https://") && address.ends_with(":8443"));
        assert_eq!(state(), Ok(Forward::To(1)));
        // 应用重启后端口没变，直接沿用；端口变了就不覆盖。
        assert_eq!(Tailscale.open(1), Ok(address));
        assert_eq!(Tailscale.open(2), Err(WebProblem::PortTaken));
        Tailscale.close(2).unwrap();
        assert_eq!(state(), Ok(Forward::To(1)));
        Tailscale.close(1).unwrap();
        assert_eq!(state(), Ok(Forward::Free));
    }
}
