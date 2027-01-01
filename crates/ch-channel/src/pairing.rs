use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::identity::DeviceId;

/// 配对文本的前缀，带格式版本。
const PREFIX: &str = "chn1:";

/// 配对令牌的有效期。
pub const TOKEN_TTL: Duration = Duration::from_secs(300);

/// Mac 在二维码里给手机的配对信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingPayload {
    /// 内容版本，目前为 1。
    pub version: u8,
    /// Mac 的设备标识。
    pub mac_id: DeviceId,
    /// Mac 的显示名称，让用户确认连的是哪台电脑。
    pub mac_name: String,
    /// Mac 的身份公钥，握手时用来确认对端没有被冒充。
    #[serde(with = "crate::b64")]
    pub mac_public_key: [u8; 32],
    /// 一次性配对令牌。
    #[serde(with = "crate::b64")]
    pub token: [u8; 16],
    /// 中继地址，没有配置时为空。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay: Option<String>,
    /// Mac 在局域网里的地址，形如 `192.168.1.20:51234`。同一个网络下手机先试这里。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lan: Vec<String>,
}

/// 配对文本无法使用的原因。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PairingError {
    /// 不是轻码的配对文本。
    #[error("不是轻码的配对文本")]
    BadPrefix,
    /// 内容损坏。
    #[error("配对文本已损坏")]
    Malformed,
    /// 内容版本比本应用新。
    #[error("配对文本的版本 {0} 不受支持，请更新应用")]
    UnsupportedVersion(u8),
}

impl PairingPayload {
    /// 编码成可以放进二维码或粘贴的一行文本。
    pub fn encode(&self) -> String {
        // 结构里只有字符串和定长字节，序列化不会失败。
        let json = serde_json::to_vec(self).unwrap_or_default();
        format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(json))
    }

    /// 解析配对文本，首尾空白会被忽略。
    ///
    /// # 错误
    /// 前缀不符、内容损坏或版本不受支持时返回 [`PairingError`]。
    pub fn decode(text: &str) -> Result<Self, PairingError> {
        let body = text
            .trim()
            .strip_prefix(PREFIX)
            .ok_or(PairingError::BadPrefix)?;
        let json = URL_SAFE_NO_PAD
            .decode(body.as_bytes())
            .map_err(|_| PairingError::Malformed)?;
        let payload: Self = serde_json::from_slice(&json).map_err(|_| PairingError::Malformed)?;
        if payload.version != 1 {
            return Err(PairingError::UnsupportedVersion(payload.version));
        }
        Ok(payload)
    }
}

/// 这个构建是否接受该中继地址。
///
/// 加密地址(`wss://`)总是接受。明文地址(`ws://`)只在调试和测试构建里接受，发布构建不接受。
pub fn relay_url_allowed(url: &str) -> bool {
    url.starts_with("wss://") || (cfg!(debug_assertions) && url.starts_with("ws://"))
}

/// Mac 端发出去、尚未使用的配对令牌。
#[derive(Default)]
pub struct PairingTokenBook {
    issued: Mutex<HashMap<[u8; 16], Instant>>,
}

impl PairingTokenBook {
    /// 创建空的令牌簿。
    pub fn new() -> Self {
        Self::default()
    }

    /// 发出一个新令牌，同时清掉已经过期的。
    pub fn issue(&self, now: Instant) -> [u8; 16] {
        let token = Uuid::new_v4().into_bytes();
        let mut issued = self
            .issued
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        issued.retain(|_, at| now.saturating_duration_since(*at) <= TOKEN_TTL);
        issued.insert(token, now);
        token
    }

    /// 使用一个令牌。只有发出过、未过期、未用过的令牌返回真；无论结果如何该令牌都作废。
    pub fn consume(&self, token: &[u8; 16], now: Instant) -> bool {
        let mut issued = self
            .issued
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        issued
            .remove(token)
            .is_some_and(|at| now.saturating_duration_since(at) <= TOKEN_TTL)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plaintext_relay_is_only_allowed_in_debug_builds() {
        assert!(relay_url_allowed("wss://relay.example:443"));
        assert_eq!(
            relay_url_allowed("ws://203.0.113.5:38543"),
            cfg!(debug_assertions)
        );
        assert!(!relay_url_allowed("http://relay.example"));
        assert!(!relay_url_allowed(""));
    }

    fn payload() -> PairingPayload {
        PairingPayload {
            version: 1,
            mac_id: DeviceId::random(),
            mac_name: "黄小五的 MacBook Pro".to_owned(),
            mac_public_key: [7u8; 32],
            token: [9u8; 16],
            relay: Some("ws://203.0.113.10:38543".to_owned()),
            lan: Vec::new(),
        }
    }

    #[test]
    fn pairing_payload_round_trips() {
        let original = payload();

        let text = original.encode();

        assert!(text.starts_with("chn1:"), "{text}");
        assert!(!text.contains(' ') && !text.contains('\n'));
        assert_eq!(
            PairingPayload::decode(&format!("  {text}\n")).unwrap(),
            original
        );
    }

    #[test]
    fn pairing_payload_without_relay_round_trips() {
        let original = PairingPayload {
            relay: None,
            lan: Vec::new(),
            ..payload()
        };

        assert_eq!(
            PairingPayload::decode(&original.encode()).unwrap(),
            original
        );
    }

    #[test]
    fn pairing_payload_rejects_bad_prefix_and_garbage() {
        assert_eq!(
            PairingPayload::decode("https://example.com"),
            Err(PairingError::BadPrefix)
        );
        assert_eq!(
            PairingPayload::decode("chn1:@@@"),
            Err(PairingError::Malformed)
        );
        assert_eq!(
            PairingPayload::decode("chn1:aGVsbG8"),
            Err(PairingError::Malformed)
        );
    }

    #[test]
    fn pairing_payload_rejects_newer_version() {
        let text = PairingPayload {
            version: 2,
            ..payload()
        }
        .encode();

        assert_eq!(
            PairingPayload::decode(&text),
            Err(PairingError::UnsupportedVersion(2))
        );
    }

    #[test]
    fn token_is_single_use() {
        let book = PairingTokenBook::new();
        let now = Instant::now();
        let token = book.issue(now);

        assert!(book.consume(&token, now));
        assert!(!book.consume(&token, now));
    }

    #[test]
    fn token_expires_after_300_seconds() {
        let book = PairingTokenBook::new();
        let now = Instant::now();
        let fresh = book.issue(now);
        let stale = book.issue(now);

        assert!(book.consume(&fresh, now + Duration::from_secs(300)));
        assert!(!book.consume(&stale, now + Duration::from_secs(301)));
    }

    #[test]
    fn unknown_token_is_rejected() {
        let book = PairingTokenBook::new();

        assert!(!book.consume(&[1u8; 16], Instant::now()));
    }

    #[test]
    fn lan_addresses_round_trip_and_old_texts_still_decode() {
        let with_lan = PairingPayload {
            lan: vec!["192.168.1.20:51234".to_owned()],
            ..payload()
        };

        assert_eq!(
            PairingPayload::decode(&with_lan.encode()).unwrap(),
            with_lan
        );
        // 没有这个字段的旧配对文本照常能用。
        assert!(
            PairingPayload::decode(&payload().encode())
                .unwrap()
                .lan
                .is_empty()
        );
    }
}
