//! 一台只会配对的“手机”，给 Mac 端的界面流程测试用：经局域网地址配对，保持在线一段时间后退出。
//!
//! 用法：`lan_phone <数据目录> <配对文本> [保持在线的秒数]`

use std::time::Duration;

use ch_client::{NetDialer, PhoneSession, PhoneStore};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let dir = args.next().ok_or("缺少数据目录")?;
    let text = args.next().ok_or("缺少配对文本")?;
    let seconds = args.next().map_or(Ok(30), |value| value.parse())?;
    let session = PhoneSession::start(PhoneStore::new(dir), NetDialer, "测试手机")?;
    session.pair(&text, "").await?;
    println!("已配对");
    tokio::time::sleep(Duration::from_secs(seconds)).await;
    Ok(())
}
