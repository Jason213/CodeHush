//! 网页版的网页服务：给出打包好的静态文件，并把网页的 WebSocket 连接接到 [`HostService`]。
//!
//! 只在本机回环地址上听，外面的设备要经 Tailscale 转发才到得了。谁都能取到网页本身，
//! 里面没有任何会话内容；看会话要先配对，和手机应用用的是同一套握手和加密。

use std::convert::Infallible;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use ch_channel::WsCarrier;
use ch_cmux::CmuxApi;
use http_body_util::Full;
use hyper::body::{Bytes, Incoming};
use hyper::header::{self, HeaderValue};
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};

use crate::HostService;

/// 网页连接 Mac 用的路径。
const LINK: &str = "/link";
/// 一条 WebSocket 信息的上限，与局域网直连的单帧上限一致。
const MAX_FRAME_BYTES: usize = 70_000;

type Page = Response<Full<Bytes>>;

/// 一个网站：静态文件所在的目录，和它对外的网址。
#[derive(Debug, Clone)]
pub(crate) struct Site {
    /// 静态文件的目录。
    pub(crate) root: PathBuf,
    /// 网页的来源，形如 `https://主机名:8443`。只接受从这里打开的网页发起的连接：
    /// 别的网站也能让浏览器连到本机端口。
    pub(crate) origin: String,
}

/// 在 `listener` 上提供网页，直到返回的 future 被丢弃；那时已经连上的网页也一起断开。
pub(crate) async fn serve<C: CmuxApi + 'static>(
    listener: TcpListener,
    site: Site,
    service: Arc<HostService<C>>,
) {
    let site = Arc::new(site);
    // 没有人往里写，只看它还在不在：随这个 future 一起丢弃，网页的连接据此结束。
    let open = watch::channel(()).0;
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            tokio::time::sleep(crate::runtime::ACCEPT_RETRY).await;
            continue;
        };
        let (site, service, open) = (site.clone(), service.clone(), open.subscribe());
        tokio::spawn(async move {
            let answer = hyper::service::service_fn(move |request| {
                let (site, service, open) = (site.clone(), service.clone(), open.clone());
                async move { Ok::<_, Infallible>(answer(request, &site, service, open).await) }
            });
            // 连接出错只影响这一条，浏览器会自己重试。
            let _ = hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(stream), answer)
                .with_upgrades()
                .await;
        });
    }
}

async fn answer<C: CmuxApi + 'static>(
    request: Request<Incoming>,
    site: &Site,
    service: Arc<HostService<C>>,
    open: watch::Receiver<()>,
) -> Page {
    if request.uri().path() == LINK {
        return link(request, site, service, open);
    }
    if request.method() != Method::GET {
        return empty(StatusCode::METHOD_NOT_ALLOWED);
    }
    let packed = request
        .headers()
        .get(header::ACCEPT_ENCODING)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.contains("br"));
    match file(&site.root, request.uri().path()) {
        Some(path) => {
            // 文件都在本机、最大几 MB，但读盘仍然不占用网络线程。
            let read = tokio::task::spawn_blocking(move || read(&path, packed)).await;
            read.ok()
                .flatten()
                .unwrap_or_else(|| empty(StatusCode::NOT_FOUND))
        }
        None => empty(StatusCode::NOT_FOUND),
    }
}

fn empty(status: StatusCode) -> Page {
    let mut page = Response::new(Full::default());
    *page.status_mut() = status;
    page
}

/// 网址里的路径对应的文件。跳出网站目录或带隐藏文件的路径返回空。
fn file(root: &Path, path: &str) -> Option<PathBuf> {
    let path = match path.strip_prefix('/')? {
        "" => "index.html",
        path => path,
    };
    // 打包出来的文件名都是普通字符，不用处理百分号转义：带转义的直接当作没有。
    let plain = Path::new(path).components().all(|part| {
        matches!(part, Component::Normal(name) if name.to_str().is_some_and(|name| !name.starts_with('.')))
    });
    plain.then(|| root.join(path))
}

/// 读一个文件，浏览器支持时给预先压缩好的那份。没有这个文件返回空。
fn read(path: &Path, packed: bool) -> Option<Page> {
    let name = path.file_name()?.to_str()?;
    let kind = match path.extension()?.to_str()? {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "wasm" => "application/wasm",
        "png" => "image/png",
        "svg" => "image/svg+xml",
        "ttf" => "font/ttf",
        "webmanifest" => "application/manifest+json",
        _ => "application/octet-stream",
    };
    let brotli = packed
        .then(|| std::fs::read(path.with_file_name(format!("{name}.br"))).ok())
        .flatten();
    let encoded = brotli.is_some();
    let body = match brotli {
        Some(body) => body,
        None => std::fs::read(path).ok()?,
    };
    let mut page = Response::new(Full::new(Bytes::from(body)));
    let headers = page.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
    headers.insert(header::VARY, HeaderValue::from_static("accept-encoding"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    // 不让别的网站把它嵌进去骗点击。
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("frame-ancestors 'none'"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(if has_digest(path) {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        }),
    );
    if encoded {
        headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static("br"));
    }
    Some(page)
}

/// 路径里有没有内容摘要(`名称.十位十六进制.扩展名`，目录也可以带)。带摘要的文件内容一变名字就变，可以一直缓存。
fn has_digest(path: &Path) -> bool {
    path.iter().filter_map(|part| part.to_str()).any(|part| {
        part.split('.').skip(1).any(|piece| {
            piece.len() == 10
                && piece
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        })
    })
}

/// 把网页的 WebSocket 连接接到服务。来源不对或不是 WebSocket 请求时拒绝。
fn link<C: CmuxApi + 'static>(
    request: Request<Incoming>,
    site: &Site,
    service: Arc<HostService<C>>,
    mut open: watch::Receiver<()>,
) -> Page {
    let given = |name: header::HeaderName| request.headers().get(name).map(HeaderValue::as_bytes);
    if given(header::ORIGIN) != Some(site.origin.as_bytes()) {
        return empty(StatusCode::FORBIDDEN);
    }
    let upgrade =
        given(header::UPGRADE).is_some_and(|value| value.eq_ignore_ascii_case(b"websocket"));
    let Some(key) = given(header::SEC_WEBSOCKET_KEY).filter(|_| upgrade) else {
        return empty(StatusCode::BAD_REQUEST);
    };
    let Ok(accept) = HeaderValue::from_str(&derive_accept_key(key)) else {
        return empty(StatusCode::BAD_REQUEST);
    };
    tokio::spawn(async move {
        if let Ok(upgraded) = hyper::upgrade::on(request).await {
            let config = WebSocketConfig::default()
                .max_message_size(Some(MAX_FRAME_BYTES))
                .max_frame_size(Some(MAX_FRAME_BYTES));
            let socket = WebSocketStream::from_raw_socket(
                TokioIo::new(upgraded),
                Role::Server,
                Some(config),
            )
            .await;
            tokio::select! {
                () = service.serve(WsCarrier::new(socket)) => {}
                _ = open.changed() => {}
            }
        }
    });
    let mut page = empty(StatusCode::SWITCHING_PROTOCOLS);
    let headers = page.headers_mut();
    headers.insert(header::CONNECTION, HeaderValue::from_static("upgrade"));
    headers.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
    headers.insert(header::SEC_WEBSOCKET_ACCEPT, accept);
    page
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_paths_inside_the_site_are_served() {
        let root = Path::new("/site");

        assert_eq!(file(root, "/"), Some(root.join("index.html")));
        assert_eq!(
            file(root, "/assets/a.0589b72e43.svg"),
            Some(root.join("assets/a.0589b72e43.svg"))
        );
        for path in [
            "/../identity.bin",
            "/a/../../b",
            "//etc/hosts",
            "/.env",
            "/a/.git/config",
            "x",
        ] {
            assert_eq!(file(root, path), None, "{path}");
        }
    }

    #[test]
    fn only_files_named_after_their_content_are_cached_for_good() {
        assert!(has_digest(Path::new("nsh.0589b72e43.wasm")));
        assert!(has_digest(Path::new("snippets.facee5d43c/a/inline0.js")));
        assert!(!has_digest(Path::new("index.html")));
        assert!(!has_digest(Path::new("sw.js")));
        assert!(!has_digest(Path::new("manifest.webmanifest")));
    }
}
