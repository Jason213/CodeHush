use std::process::ExitCode;

use ch_relay::RelayConfig;
use tokio::sync::oneshot;

#[tokio::main]
async fn main() -> ExitCode {
    let config = match RelayConfig::from_env(|name| std::env::var(name).ok()) {
        Ok(config) => config,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };
    let (ready_tx, ready_rx) = oneshot::channel();
    let server = tokio::spawn(ch_relay::serve(config, ready_tx));
    if let Ok(address) = ready_rx.await {
        // 只打印端口，不打印地址和访问码。
        eprintln!("轻码中继已启动，监听端口 {}", address.port());
    }
    match server.await {
        Ok(Ok(())) => ExitCode::SUCCESS,
        Ok(Err(error)) => {
            eprintln!("轻码中继退出：{}", error.kind());
            ExitCode::FAILURE
        }
        Err(_) => ExitCode::FAILURE,
    }
}
