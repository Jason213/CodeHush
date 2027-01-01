//! 网页版的锁屏提醒。
//!
//! 网页退到后台就不再运行，角标和提醒只能靠推送：有会话等用户确认、网页又没有显示着时，
//! Mac 往浏览器给的推送地址发一条，浏览器收到后唤醒网页里的一小段脚本来显示。
//! 推送只带等待的数量，不带会话的任何内容，并且按标准加密，推送服务看不到。

use std::collections::{HashMap, HashSet};
use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ch_channel::DeviceId;
use ch_cmux::CmuxApi;
use ch_proto::WebPushTarget;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use p256::elliptic_curve::Generate;
use serde_json::json;
use tokio::time::Instant;
use web_push_native::{Auth, WebPushBuilder};

use crate::HostService;

/// 会话等了这么久才推送：在电脑上马上就处理掉的不打扰。
const SETTLE: Duration = Duration::from_secs(2);
/// 没发出去时隔多久再试。
const RETRY: Duration = Duration::from_secs(60);
/// 手机不在线时，推送服务替我们保留多久。太久以前的提醒没有意义。
const KEEP: Duration = Duration::from_secs(4 * 60 * 60);
/// 标准要求留一个联系方式，推送服务用它联系滥发的人。这里不放任何人的真实地址。
const CONTACT: &str = "mailto:qingma@example.com";

/// 把一条推送送到推送服务。真实实现走网络，测试用替身。会等网络，不要在网络线程上直接调用。
pub trait Courier: Send + Sync {
    /// 发出请求，返回对方答复的状态码；连不上时返回空。
    fn deliver(&self, parcel: Parcel) -> Option<u16>;
}

/// 一条加密并签好名的推送。
#[derive(Debug, Clone)]
pub struct Parcel {
    /// 推送服务的网址。
    pub endpoint: String,
    /// 请求头。
    pub headers: Vec<(String, String)>,
    /// 加密后的内容。
    pub body: Vec<u8>,
}

/// 经网络发送。
pub struct HttpCourier;

impl Courier for HttpCourier {
    fn deliver(&self, parcel: Parcel) -> Option<u16> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .http_status_as_error(false)
            .max_redirects(0)
            .build()
            .into();
        let mut request = agent.post(&parcel.endpoint);
        for (name, value) in &parcel.headers {
            request = request.header(name, value);
        }
        let answer = request.send(&parcel.body[..]).ok()?;
        Some(answer.status().as_u16())
    }
}

/// 签名用的密钥。浏览器只接受用登记时那把公钥签名的推送，所以要一直用同一把。
pub(crate) struct PushKey(SigningKey);

impl PushKey {
    /// 读取保存的密钥，没有就生成一把并存下来，权限为仅本人可读写。
    ///
    /// # 错误
    /// 文件读写失败，或内容损坏时返回错误。
    pub(crate) fn load_or_create(path: &Path) -> io::Result<Self> {
        let broken = |_| io::Error::new(io::ErrorKind::InvalidData, "推送密钥已损坏");
        match std::fs::read(path) {
            Ok(bytes) => SigningKey::from_slice(&bytes).map(Self).map_err(broken),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let key = SigningKey::generate();
                let mut options = std::fs::OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.mode(0o600);
                }
                options.open(path)?.write_all(&key.to_bytes())?;
                Ok(Self(key))
            }
            Err(error) => Err(error),
        }
    }

    /// 给浏览器登记用的公钥。
    pub(crate) fn public(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.0.verifying_key().to_sec1_point(false).as_bytes())
    }

    /// 证明推送是我们发的(VAPID，RFC 8292)：一份说明发给谁、到什么时候有效的 JWT，用 ES256 签名。
    fn authorization(&self, endpoint: &hyper::Uri) -> Option<String> {
        let audience = format!("{}://{}", endpoint.scheme_str()?, endpoint.authority()?);
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
        let part = |value: serde_json::Value| URL_SAFE_NO_PAD.encode(value.to_string());
        let claims = format!(
            "{}.{}",
            part(json!({"typ": "JWT", "alg": "ES256"})),
            part(json!({"aud": audience, "exp": (now + KEEP).as_secs(), "sub": CONTACT})),
        );
        let signature: Signature = self.0.sign(claims.as_bytes());
        let signature = URL_SAFE_NO_PAD.encode(signature.to_bytes());
        Some(format!("vapid t={claims}.{signature}, k={}", self.public()))
    }

    /// 做一条告诉网页“有 `count` 个会话在等”的推送。地址不合规时返回空。
    fn parcel(&self, target: &WebPushTarget, count: usize) -> Option<Parcel> {
        let (public, auth) = keys(target)?;
        let endpoint: hyper::Uri = target.endpoint.parse().ok()?;
        let authorization = self.authorization(&endpoint)?;
        let request = WebPushBuilder::new(endpoint, public, auth)
            .with_valid_duration(KEEP)
            .build(format!(r#"{{"count":{count}}}"#))
            .ok()?;
        let mut headers: Vec<_> = request
            .headers()
            .iter()
            .filter_map(|(name, value)| Some((name.to_string(), value.to_str().ok()?.to_owned())))
            .collect();
        headers.push(("authorization".into(), authorization));
        headers.push(("urgency".into(), "high".into()));
        // 手机还没收到的旧提醒换成新的，不攒着一起弹。
        headers.push(("topic".into(), "waiting".into()));
        Some(Parcel {
            endpoint: target.endpoint.clone(),
            headers,
            body: request.into_body(),
        })
    }
}

fn keys(target: &WebPushTarget) -> Option<(p256::PublicKey, Auth)> {
    let decode = |text: &str| URL_SAFE_NO_PAD.decode(text).ok();
    Some((
        p256::PublicKey::from_sec1_bytes(&decode(&target.p256dh)?).ok()?,
        Auth::try_from(decode(&target.auth)?).ok()?,
    ))
}

/// 网页给的推送地址能不能用。
pub(crate) fn is_usable(target: &WebPushTarget) -> bool {
    target.endpoint.starts_with("https://") && keys(target).is_some()
}

/// 一个网页最近有没有显示在用户面前。
#[derive(Debug, Clone, Copy)]
pub(crate) struct Look {
    /// 说这句话的连接。
    pub(crate) conn: u64,
    /// 此刻是否显示着。
    pub(crate) visible: bool,
    /// 最后一次确知它显示着是什么时候。
    pub(crate) last: Instant,
}

/// 决定什么时候该提醒哪台设备。
#[derive(Default)]
struct Reminders {
    /// 第一份会话清单收到了没有。
    started: bool,
    /// 在等用户的会话，和从什么时候开始等。启动时就在等的为空：多半早就提醒过，不再提醒一遍。
    waiting: HashMap<String, Option<Instant>>,
    /// 每台设备提醒过哪些还在等的会话。
    told: HashMap<DeviceId, HashSet<String>>,
}

impl Reminders {
    /// 会话清单变了。
    fn observe(&mut self, waiting: HashSet<String>, now: Instant) {
        let since = self.started.then_some(now);
        self.started = true;
        self.waiting.retain(|session, _| waiting.contains(session));
        for told in self.told.values_mut() {
            told.retain(|session| waiting.contains(session));
        }
        for session in waiting {
            self.waiting.entry(session).or_insert(since);
        }
    }

    /// 这台设备最早什么时候该提醒；没有要提醒的时为空。
    fn due(&self, device: DeviceId, look: Option<Look>) -> Option<Instant> {
        if look.is_some_and(|look| look.visible) {
            return None;
        }
        let told = self.told.get(&device);
        self.waiting
            .iter()
            .filter(|(session, _)| !told.is_some_and(|told| told.contains(*session)))
            .filter_map(|(_, since)| *since)
            // 开始等了以后还显示过，用户已经看到了。
            .filter(|since| look.is_none_or(|look| look.last < *since))
            .map(|since| since + SETTLE)
            .min()
    }

    /// 已经提醒过这台设备现在在等的全部会话。
    fn tell(&mut self, device: DeviceId) {
        self.told
            .insert(device, self.waiting.keys().cloned().collect());
    }
}

/// 一直看着会话和网页的动静，该提醒时推送。
pub(crate) async fn run<C: CmuxApi + 'static>(
    service: &HostService<C>,
    key: &PushKey,
    courier: &Arc<dyn Courier>,
) {
    let mut reminders = Reminders::default();
    let mut snapshots = service.directory.subscribe();
    // 没发出去的设备，到这个时候才再试。
    let mut postponed: HashMap<DeviceId, Instant> = HashMap::new();
    loop {
        snapshots.borrow_and_update();
        let snapshot = service.snapshot();
        // cmux 暂时读不到时清单是空的，不等于用户都处理完了。
        if snapshot.cmux_available {
            let waiting = snapshot
                .waiting()
                .map(|(_, session)| session.surface_id.clone())
                .collect();
            reminders.observe(waiting, Instant::now());
        }
        let mut wake = None;
        for device in service.paired_devices() {
            let id = device.device_id;
            // 给前一台发的时候可能等了很久，这一台的配对和地址都以此刻的为准。
            let Some(target) = service.devices().web_push(id).cloned() else {
                continue;
            };
            let Some(due) = reminders.due(id, service.look(id)) else {
                continue;
            };
            let due = postponed.get(&id).map_or(due, |later| due.max(*later));
            if due > Instant::now() {
                wake = Some(wake.map_or(due, |wake: Instant| wake.min(due)));
                continue;
            }
            postponed.remove(&id);
            let answer = match key.parcel(&target, reminders.waiting.len()) {
                Some(parcel) => {
                    let courier = courier.clone();
                    tokio::task::spawn_blocking(move || courier.deliver(parcel))
                        .await
                        .unwrap_or(None)
                }
                None => None,
            };
            match answer {
                Some(200..=299) => reminders.tell(id),
                // 用户关掉了提醒，或把网页从主屏幕上删了。
                Some(404 | 410) => {
                    let mut devices = service.devices();
                    // 等答复的时候登记了新地址的话，作废的是旧的那个。
                    if devices.web_push(id) == Some(&target) {
                        let _ = devices.set_web_push(id, None);
                    }
                }
                _ => {
                    let later = Instant::now() + RETRY;
                    postponed.insert(id, later);
                    wake = Some(wake.map_or(later, |wake: Instant| wake.min(later)));
                }
            }
        }
        let sleep = async {
            match wake {
                Some(wake) => tokio::time::sleep_until(wake).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            changed = snapshots.changed() => if changed.is_err() { return },
            () = service.looked.notified() => {}
            () = sleep => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use p256::ecdsa::signature::Verifier;

    use super::*;

    fn set(sessions: &[&str]) -> HashSet<String> {
        sessions
            .iter()
            .map(|session| (*session).to_owned())
            .collect()
    }

    fn look(visible: bool, last: Instant) -> Option<Look> {
        Some(Look {
            conn: 1,
            visible,
            last,
        })
    }

    #[test]
    fn a_session_that_starts_waiting_while_the_page_is_hidden_is_told_once() {
        let (start, phone) = (Instant::now(), DeviceId::random());
        let hidden = look(false, start);
        let mut reminders = Reminders::default();
        reminders.observe(set(&[]), start);
        assert_eq!(reminders.due(phone, hidden), None);

        let later = start + Duration::from_secs(10);
        reminders.observe(set(&["S1"]), later);
        assert_eq!(reminders.due(phone, hidden), Some(later + SETTLE));

        reminders.tell(phone);
        assert_eq!(reminders.due(phone, hidden), None);

        // 又多了一个，再提醒；处理掉以后重新等，也再提醒。
        let more = later + Duration::from_secs(10);
        reminders.observe(set(&["S1", "S2"]), more);
        assert_eq!(reminders.due(phone, hidden), Some(more + SETTLE));
        reminders.tell(phone);
        reminders.observe(set(&["S2"]), more);
        let again = more + Duration::from_secs(10);
        reminders.observe(set(&["S1", "S2"]), again);
        assert_eq!(reminders.due(phone, hidden), Some(again + SETTLE));
    }

    #[test]
    fn what_the_user_has_seen_on_the_page_is_not_told_again() {
        let (start, phone) = (Instant::now(), DeviceId::random());
        let mut reminders = Reminders::default();
        reminders.observe(set(&[]), start);
        let waits = start + Duration::from_secs(10);
        reminders.observe(set(&["S1"]), waits);

        let seen = waits + Duration::from_secs(1);
        assert_eq!(reminders.due(phone, look(true, seen)), None);
        assert_eq!(reminders.due(phone, look(false, seen)), None);
        assert_eq!(
            reminders.due(phone, look(false, waits - Duration::from_secs(1))),
            Some(waits + SETTLE),
            "开始等之前就收起来了，没有看到"
        );
    }

    #[test]
    fn sessions_already_waiting_when_the_mac_starts_are_not_told_again() {
        let (start, phone) = (Instant::now(), DeviceId::random());
        let mut reminders = Reminders::default();

        reminders.observe(set(&["S1"]), start);

        assert_eq!(reminders.due(phone, None), None);
    }

    #[test]
    fn the_browser_can_read_the_push_and_it_only_carries_the_count() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("key");
        let key = PushKey::load_or_create(&path).unwrap();
        assert_eq!(
            PushKey::load_or_create(&path).unwrap().public(),
            key.public(),
            "密钥要一直用同一把"
        );
        let browser = SigningKey::generate();
        let secret = p256::SecretKey::from_slice(&browser.to_bytes()).unwrap();
        let auth = [7_u8; 16];
        let target = WebPushTarget {
            endpoint: "https://web.push.apple.com/demo".into(),
            p256dh: PushKey(browser).public(),
            auth: URL_SAFE_NO_PAD.encode(auth),
        };
        assert!(is_usable(&target));

        let parcel = key.parcel(&target, 3).unwrap();

        let opened = web_push_native::decrypt(parcel.body, &secret, &auth).unwrap();
        assert_eq!(opened, br#"{"count":3}"#);
        let header = |name: &str| {
            parcel
                .headers
                .iter()
                .find(|(header, _)| header == name)
                .map(|(_, value)| value.as_str())
        };
        assert_eq!(header("ttl"), Some("14400"));
        assert_eq!(header("content-encoding"), Some("aes128gcm"));

        // 签名对得上，并且只对这个推送服务有效。
        let authorization = header("authorization").unwrap();
        let token = authorization.strip_prefix("vapid t=").unwrap();
        let (token, public) = token.split_once(", k=").unwrap();
        assert_eq!(public, key.public());
        let (claims, signature) = token.rsplit_once('.').unwrap();
        let signature = URL_SAFE_NO_PAD.decode(signature).unwrap();
        key.0
            .verifying_key()
            .verify(
                claims.as_bytes(),
                &Signature::from_slice(&signature).unwrap(),
            )
            .unwrap();
        let claims = URL_SAFE_NO_PAD
            .decode(claims.split_once('.').unwrap().1)
            .unwrap();
        let claims: serde_json::Value = serde_json::from_slice(&claims).unwrap();
        assert_eq!(claims["aud"], "https://web.push.apple.com");
    }

    #[test]
    fn a_push_address_that_is_not_https_or_is_malformed_is_refused() {
        let good = WebPushTarget {
            endpoint: "https://web.push.apple.com/demo".into(),
            p256dh: PushKey(SigningKey::generate()).public(),
            auth: URL_SAFE_NO_PAD.encode([7_u8; 16]),
        };
        assert!(is_usable(&good));
        for bad in [
            WebPushTarget {
                endpoint: "http://127.0.0.1/".into(),
                ..good.clone()
            },
            WebPushTarget {
                p256dh: "AAAA".into(),
                ..good.clone()
            },
            WebPushTarget {
                auth: "AAAA".into(),
                ..good.clone()
            },
        ] {
            assert!(!is_usable(&bad), "{bad:?}");
        }
    }
}
