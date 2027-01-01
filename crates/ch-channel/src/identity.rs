use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::secure::{ChannelError, noise_params};

/// 设备标识。首次启动时随机生成，之后不变。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DeviceId(Uuid);

impl DeviceId {
    /// 随机生成一个标识。
    pub fn random() -> Self {
        Self(Uuid::new_v4())
    }

    /// 16 字节的二进制形式，中继的帧头使用。
    pub fn to_bytes(self) -> [u8; 16] {
        self.0.into_bytes()
    }

    /// 从 16 字节还原。
    pub fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(Uuid::from_bytes(bytes))
    }
}

impl fmt::Display for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.hyphenated().fmt(f)
    }
}

impl fmt::Debug for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl FromStr for DeviceId {
    type Err = uuid::Error;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Uuid::parse_str(text).map(Self)
    }
}

/// 一台设备的长期身份：标识加一对 Curve25519 密钥。
#[derive(Clone)]
pub struct Identity {
    /// 设备标识。
    pub device_id: DeviceId,
    private_key: [u8; 32],
    /// 公钥，配对时交给对端保存。
    pub public_key: [u8; 32],
}

const IDENTITY_BYTES: usize = 16 + 32 + 32;

impl Identity {
    /// 生成新的身份。
    ///
    /// # 错误
    /// 系统随机数不可用时返回 [`ChannelError::Handshake`]。
    pub fn generate() -> Result<Self, ChannelError> {
        let keypair = snow::Builder::new(noise_params()?)
            .generate_keypair()
            .map_err(|error| ChannelError::Handshake(error.to_string()))?;
        let short = || ChannelError::Handshake("密钥长度不符".to_owned());
        Ok(Self {
            device_id: DeviceId::random(),
            private_key: keypair.private.as_slice().try_into().map_err(|_| short())?,
            public_key: keypair.public.as_slice().try_into().map_err(|_| short())?,
        })
    }

    pub(crate) fn private_key(&self) -> &[u8; 32] {
        &self.private_key
    }

    /// 从文件读取身份；文件不存在时生成新的身份并写入，权限为仅本人可读写。
    ///
    /// 用于没有系统钥匙串可用的场合(开发工具、应用私有目录)。
    ///
    /// # 错误
    /// 文件存在但内容损坏，或无法读写时返回错误。
    pub fn load_or_create(path: &std::path::Path) -> std::io::Result<Self> {
        use std::io::{Error, ErrorKind};
        match std::fs::read(path) {
            Ok(bytes) => Self::from_bytes(&bytes)
                .ok_or_else(|| Error::new(ErrorKind::InvalidData, "身份文件已损坏")),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                let identity = Self::generate().map_err(|error| Error::other(error.to_string()))?;
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let mut options = std::fs::OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.mode(0o600);
                }
                std::io::Write::write_all(&mut options.open(path)?, &identity.to_bytes())?;
                Ok(identity)
            }
            Err(error) => Err(error),
        }
    }

    /// 导出为字节，交给系统安全存储保存。内容包含私钥。
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(IDENTITY_BYTES);
        bytes.extend_from_slice(&self.device_id.to_bytes());
        bytes.extend_from_slice(&self.private_key);
        bytes.extend_from_slice(&self.public_key);
        bytes
    }

    /// 从 [`Identity::to_bytes`] 的结果还原。长度不符时返回空。
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != IDENTITY_BYTES {
            return None;
        }
        Some(Self {
            device_id: DeviceId::from_bytes(bytes[..16].try_into().ok()?),
            private_key: bytes[16..48].try_into().ok()?,
            public_key: bytes[48..].try_into().ok()?,
        })
    }
}

impl fmt::Debug for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // 私钥不进入任何日志或调试输出。
        f.debug_struct("Identity")
            .field("device_id", &self.device_id)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_round_trips_through_bytes() {
        let identity = Identity::generate().unwrap();

        let restored = Identity::from_bytes(&identity.to_bytes()).unwrap();

        assert_eq!(restored.device_id, identity.device_id);
        assert_eq!(restored.public_key, identity.public_key);
        assert_eq!(restored.private_key(), identity.private_key());
    }

    #[test]
    fn from_bytes_rejects_wrong_length() {
        assert!(Identity::from_bytes(&[0u8; 79]).is_none());
        assert!(Identity::from_bytes(&[]).is_none());
    }

    #[test]
    fn debug_output_hides_private_key() {
        let identity = Identity::generate().unwrap();

        let text = format!("{identity:?}");

        assert!(text.contains(&identity.device_id.to_string()));
        assert!(!text.contains("private"));
        assert!(text.len() < 120, "{text}");
    }

    #[test]
    fn device_id_text_round_trips() {
        let id = DeviceId::random();

        assert_eq!(id.to_string().parse::<DeviceId>().unwrap(), id);
        assert_eq!(DeviceId::from_bytes(id.to_bytes()), id);
    }

    #[test]
    fn load_or_create_persists_one_identity() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state/identity.bin");

        let created = Identity::load_or_create(&path).unwrap();
        let loaded = Identity::load_or_create(&path).unwrap();

        assert_eq!(loaded.device_id, created.device_id);
        assert_eq!(loaded.private_key(), created.private_key());
    }

    #[cfg(unix)]
    #[test]
    fn identity_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("identity.bin");
        Identity::load_or_create(&path).unwrap();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;

        assert_eq!(mode, 0o600);
    }

    #[test]
    fn corrupt_identity_file_is_an_error_and_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("identity.bin");
        std::fs::write(&path, b"short").unwrap();

        assert!(Identity::load_or_create(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"short");
    }
}
