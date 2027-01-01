//! 量一量：每 10 毫秒一条 965 字节的信息(一帧音频的大小)经本机 TCP 上的加密通道传过去，到达的节奏有多稳。
//!
//! 只说明通道自身(分帧、加密、任务切换)不会把帧攒在一起；真实 Wi-Fi 下的表现要用真机量。

use std::time::{Duration, Instant};

use ch_channel::{Auth, AuthDecision, Identity, SecureChannel, TcpCarrier};
use tokio::net::TcpListener;

const FRAMES: usize = 500;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (phone, mac) = (Identity::generate()?, Identity::generate()?);
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?.to_string();
    let (dialed, accepted) = tokio::join!(
        TcpCarrier::connect(&address, Duration::from_secs(2)),
        listener.accept()
    );
    let (phone_side, mac_side) = tokio::join!(
        SecureChannel::connect(dialed?, &phone, mac.public_key, Auth::Resume),
        SecureChannel::accept(TcpCarrier::new(accepted?.0), &mac, |_| AuthDecision::Accept),
    );
    let (sender, _keep_phone) = phone_side?.split();
    let (_keep_mac, mut receiver) = mac_side?.0.split();

    let receiving = tokio::spawn(async move {
        let mut arrivals = Vec::with_capacity(FRAMES);
        while arrivals.len() < FRAMES {
            if receiver.recv().await.is_err() {
                break;
            }
            arrivals.push(Instant::now());
        }
        arrivals
    });
    let started = Instant::now();
    let mut tick = tokio::time::interval(Duration::from_millis(10));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Burst);
    for _ in 0..FRAMES {
        tick.tick().await;
        sender.send(vec![1u8; 965]).await?;
    }
    let arrivals = receiving.await?;
    let mut gaps: Vec<f64> = arrivals
        .windows(2)
        .map(|pair| pair[1].duration_since(pair[0]).as_secs_f64() * 1000.0)
        .collect();
    gaps.sort_by(f64::total_cmp);
    println!(
        "收到 {}/{FRAMES} 帧，发送用时 {} 毫秒；相邻两帧到达的间隔(毫秒)：中位 {:.2}，99% {:.2}，最大 {:.2}",
        arrivals.len(),
        started.elapsed().as_millis(),
        gaps[gaps.len() / 2],
        gaps[gaps.len() * 99 / 100],
        gaps[gaps.len() - 1],
    );
    Ok(())
}
