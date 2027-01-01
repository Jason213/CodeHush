//! 中继的端到端测试：本机随机端口起中继，用真实的 WebSocket 连接。

use std::time::Duration;

use ch_channel::{
    Auth, AuthDecision, Carrier, CarrierError, DeviceId, Identity, RelayConnection, SecureChannel,
};
use ch_relay::RelayConfig;
use tokio::sync::oneshot;
use tokio::time::timeout;

const CODE: &str = "test-access-code-0001";
const WAIT: Duration = Duration::from_secs(5);

async fn start_with(configure: impl FnOnce(&mut RelayConfig)) -> String {
    let mut config = RelayConfig::new("127.0.0.1:0".parse().unwrap(), CODE);
    configure(&mut config);
    let (ready_tx, ready_rx) = oneshot::channel();
    tokio::spawn(ch_relay::serve(config, ready_tx));
    format!("ws://{}", ready_rx.await.unwrap())
}

async fn start() -> String {
    start_with(|_| {}).await
}

async fn join(url: &str) -> (DeviceId, RelayConnection) {
    let id = DeviceId::random();
    (id, RelayConnection::connect(url, CODE, id).await.unwrap())
}

#[tokio::test]
async fn relay_forwards_frames_between_two_devices() {
    let url = start().await;
    let (a_id, a) = join(&url).await;
    let (b_id, b) = join(&url).await;

    let mut a_to_b = a.carrier_to(b_id);
    a_to_b.send(b"hello".to_vec()).await.unwrap();
    let (from, mut b_to_a) = timeout(WAIT, b.accept()).await.unwrap().unwrap();

    assert_eq!(from, a_id);
    assert_eq!(
        timeout(WAIT, b_to_a.recv()).await.unwrap().unwrap(),
        b"hello"
    );
    b_to_a.send(b"world".to_vec()).await.unwrap();
    assert_eq!(
        timeout(WAIT, a_to_b.recv()).await.unwrap().unwrap(),
        b"world"
    );
}

#[tokio::test]
async fn relay_rejects_wrong_access_code() {
    let url = start().await;

    let error = RelayConnection::connect(&url, "wrong-access-code-xx", DeviceId::random())
        .await
        .err()
        .unwrap();

    assert_eq!(error, CarrierError::Other("中继拒绝了访问码".to_owned()));
}

#[tokio::test]
async fn relay_reports_peer_offline() {
    let url = start().await;
    let (_, a) = join(&url).await;

    let mut to_nobody = a.carrier_to(DeviceId::random());
    to_nobody.send(b"anyone?".to_vec()).await.unwrap();

    assert_eq!(
        timeout(WAIT, to_nobody.recv()).await.unwrap(),
        Err(CarrierError::PeerOffline)
    );
}

#[tokio::test]
async fn relay_drops_oversized_frame_and_keeps_connection() {
    let url = start().await;
    let (_, a) = join(&url).await;
    let (b_id, b) = join(&url).await;
    let mut a_to_b = a.carrier_to(b_id);
    a_to_b.send(b"first".to_vec()).await.unwrap();
    let (_, mut b_to_a) = timeout(WAIT, b.accept()).await.unwrap().unwrap();
    assert_eq!(
        timeout(WAIT, b_to_a.recv()).await.unwrap().unwrap(),
        b"first"
    );

    a_to_b.send(vec![0u8; 80_000]).await.unwrap();
    a_to_b.send(b"after".to_vec()).await.unwrap();

    assert_eq!(
        timeout(WAIT, b_to_a.recv()).await.unwrap().unwrap(),
        b"after"
    );
}

#[tokio::test]
async fn newer_connection_replaces_older_for_same_device() {
    let url = start().await;
    let shared = DeviceId::random();
    let older = RelayConnection::connect(&url, CODE, shared).await.unwrap();
    let newer = RelayConnection::connect(&url, CODE, shared).await.unwrap();
    let (_, b) = join(&url).await;

    assert_eq!(
        timeout(WAIT, older.accept()).await.unwrap().err(),
        Some(CarrierError::Closed)
    );

    let mut b_to_shared = b.carrier_to(shared);
    b_to_shared
        .send(b"to the newer one".to_vec())
        .await
        .unwrap();
    let (_, mut carrier) = timeout(WAIT, newer.accept()).await.unwrap().unwrap();
    assert_eq!(
        timeout(WAIT, carrier.recv()).await.unwrap().unwrap(),
        b"to the newer one"
    );
}

#[tokio::test]
async fn reopening_closes_the_previous_session_on_both_sides() {
    let url = start().await;
    let (_, a) = join(&url).await;
    let (b_id, b) = join(&url).await;
    let mut first = a.carrier_to(b_id);
    first.send(b"one".to_vec()).await.unwrap();
    let (_, mut first_at_b) = timeout(WAIT, b.accept()).await.unwrap().unwrap();
    assert_eq!(
        timeout(WAIT, first_at_b.recv()).await.unwrap().unwrap(),
        b"one"
    );

    let mut second = a.carrier_to(b_id);
    second.send(b"two".to_vec()).await.unwrap();
    let (_, mut second_at_b) = timeout(WAIT, b.accept()).await.unwrap().unwrap();

    assert_eq!(
        timeout(WAIT, second_at_b.recv()).await.unwrap().unwrap(),
        b"two"
    );
    assert_eq!(
        timeout(WAIT, first.recv()).await.unwrap(),
        Err(CarrierError::Closed)
    );
    assert_eq!(
        timeout(WAIT, first_at_b.recv()).await.unwrap(),
        Err(CarrierError::Closed)
    );
}

#[tokio::test]
async fn relay_disconnects_sender_over_rate_limit() {
    let url = start_with(|config| config.max_bytes_per_window = 50_000).await;
    let (_, a) = join(&url).await;
    let (b_id, _b) = join(&url).await;
    let mut a_to_b = a.carrier_to(b_id);

    for _ in 0..3 {
        let _ = a_to_b.send(vec![0u8; 30_000]).await;
    }

    assert_eq!(
        timeout(WAIT, a_to_b.recv()).await.unwrap(),
        Err(CarrierError::Closed)
    );
}

#[tokio::test]
async fn secure_channel_works_over_relay() {
    let url = start().await;
    let phone = Identity::generate().unwrap();
    let mac = Identity::generate().unwrap();
    let phone_link = RelayConnection::connect(&url, CODE, phone.device_id)
        .await
        .unwrap();
    let mac_link = RelayConnection::connect(&url, CODE, mac.device_id)
        .await
        .unwrap();
    let big: Vec<u8> = (0..100_000).map(|i| (i % 251) as u8).collect();

    let mac_side = async {
        let (_, carrier) = mac_link.accept().await.unwrap();
        SecureChannel::accept(carrier, &mac, |_| AuthDecision::Accept)
            .await
            .unwrap()
    };
    let phone_side = SecureChannel::connect(
        phone_link.carrier_to(mac.device_id),
        &phone,
        mac.public_key,
        Auth::Resume,
    );
    let ((mut mac_channel, hello), phone_channel) =
        timeout(WAIT, async { tokio::join!(mac_side, phone_side) })
            .await
            .unwrap();
    let mut phone_channel = phone_channel.unwrap();

    assert_eq!(hello.device_id, phone.device_id);
    phone_channel.send(&big).await.unwrap();
    assert_eq!(
        timeout(WAIT, mac_channel.recv()).await.unwrap().unwrap(),
        big
    );
    mac_channel.send("收到".as_bytes()).await.unwrap();
    assert_eq!(
        timeout(WAIT, phone_channel.recv()).await.unwrap().unwrap(),
        "收到".as_bytes()
    );
}

#[tokio::test]
async fn relay_drops_connection_that_never_finishes_handshake() {
    use tokio::io::AsyncReadExt;
    let url = start_with(|config| config.handshake_timeout = Duration::from_millis(200)).await;
    let mut socket = tokio::net::TcpStream::connect(url.trim_start_matches("ws://"))
        .await
        .unwrap();

    let mut buffer = [0u8; 16];
    let read = timeout(Duration::from_secs(3), socket.read(&mut buffer)).await;

    assert_eq!(read.expect("中继应主动断开").unwrap(), 0);
}
