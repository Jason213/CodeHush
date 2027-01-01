use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use ch_channel::{DeviceId, Identity};
use serde::{Deserialize, Serialize};

/// 手机上保存的已配对 Mac。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedMac {
    /// Mac 的设备标识，经中继连接时以它为目标。
    pub mac_id: DeviceId,
    /// Mac 的显示名称。
    pub mac_name: String,
    /// Mac 的身份公钥，每次连接都按它确认对端。
    pub mac_public_key: [u8; 32],
    /// 中继地址。只在局域网里用、没有配置中继时为空。
    pub relay: Option<String>,
    /// 中继的访问码。
    pub access_code: String,
    /// Mac 在局域网里的地址，同一个网络下先试这里。由 Mac 告知，会随它的网络变化更新。
    #[serde(default)]
    pub lan: Vec<String>,
}

/// 手机上保存的使用偏好。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Preferences {
    /// 应用退到后台后是否继续接收待确认提醒(Android 用前台服务保持连接)。
    pub receive_in_background: bool,
    /// 上次停在麦克风模式。没有记录时是会话模式。
    pub mic_mode: bool,
    /// 已经看完首次打开的引导。
    pub guided: bool,
}

/// 手机端存东西的地方，按名字存取一小段内容。应用里是数据目录里的文件，网页版是浏览器的本地存储。
pub trait Place: Send + Sync {
    /// 读出一项，没有存过时为空。
    ///
    /// # 错误
    /// 存在但无法读取时返回错误。
    fn read(&self, name: &str) -> io::Result<Option<Vec<u8>>>;

    /// 存一项，覆盖之前的内容。
    ///
    /// # 错误
    /// 无法写入时返回错误。
    fn write(&self, name: &str, bytes: &[u8]) -> io::Result<()>;

    /// 删掉一项。本来就没有时也算成功。
    ///
    /// # 错误
    /// 存在但无法删除时返回错误。
    fn remove(&self, name: &str) -> io::Result<()>;
}

/// 一个目录里的文件，每项一个，权限为仅本人可读写。
#[derive(Debug, Clone)]
pub struct Files(PathBuf);

impl Files {
    /// 用应用的私有数据目录创建，目录在第一次写入时建立。
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self(dir.into())
    }
}

impl Place for Files {
    fn read(&self, name: &str) -> io::Result<Option<Vec<u8>>> {
        match std::fs::read(self.0.join(name)) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn write(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        std::fs::create_dir_all(&self.0)?;
        // 先写临时文件再改名，避免写到一半时留下损坏的记录。
        let temporary = self.0.join(format!("{name}.tmp"));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        io::Write::write_all(&mut options.open(&temporary)?, bytes)?;
        std::fs::rename(&temporary, self.0.join(name))
    }

    fn remove(&self, name: &str) -> io::Result<()> {
        match std::fs::remove_file(self.0.join(name)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }
}

const IDENTITY: &str = "identity.bin";
const MAC: &str = "mac.json";
const PREFERENCES: &str = "preferences.json";

fn damaged(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}

/// 手机端的本地存储：本机身份、已配对的 Mac 和使用偏好。不保存任何会话内容。
#[derive(Clone)]
pub struct PhoneStore {
    place: Arc<dyn Place>,
}

impl PhoneStore {
    /// 用应用的私有数据目录创建。
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self::in_place(Files::new(dir))
    }

    /// 存在指定的地方。网页版用。
    pub fn in_place(place: impl Place + 'static) -> Self {
        Self {
            place: Arc::new(place),
        }
    }

    /// 本机身份。首次调用时生成并保存。
    ///
    /// # 错误
    /// 内容损坏或无法读写时返回错误。
    pub fn identity(&self) -> io::Result<Identity> {
        if let Some(bytes) = self.place.read(IDENTITY)? {
            return Identity::from_bytes(&bytes).ok_or_else(|| damaged("身份文件已损坏"));
        }
        let identity = Identity::generate().map_err(|error| io::Error::other(error.to_string()))?;
        self.place.write(IDENTITY, &identity.to_bytes())?;
        Ok(identity)
    }

    /// 读取已配对的 Mac，尚未配对时为空。
    ///
    /// # 错误
    /// 记录存在但无法读取或内容损坏时返回错误。
    pub fn load_mac(&self) -> io::Result<Option<SavedMac>> {
        self.place
            .read(MAC)?
            .map(|bytes| serde_json::from_slice(&bytes).map_err(damaged))
            .transpose()
    }

    /// 保存已配对的 Mac，覆盖之前的记录。
    ///
    /// # 错误
    /// 无法写入时返回错误。
    pub fn save_mac(&self, mac: &SavedMac) -> io::Result<()> {
        self.place
            .write(MAC, &serde_json::to_vec(mac).map_err(damaged)?)
    }

    /// 读取使用偏好，没有保存过时得到默认值。
    ///
    /// # 错误
    /// 记录存在但无法读取或内容损坏时返回错误。
    pub fn load_preferences(&self) -> io::Result<Preferences> {
        self.place
            .read(PREFERENCES)?
            .map_or(Ok(Preferences::default()), |bytes| {
                serde_json::from_slice(&bytes).map_err(damaged)
            })
    }

    /// 保存使用偏好，覆盖之前的内容。
    ///
    /// # 错误
    /// 无法写入时返回错误。
    pub fn save_preferences(&self, preferences: &Preferences) -> io::Result<()> {
        self.place.write(
            PREFERENCES,
            &serde_json::to_vec(preferences).map_err(damaged)?,
        )
    }

    /// 清除已配对的 Mac。本来就没有时也算成功。
    ///
    /// # 错误
    /// 记录存在但无法删除时返回错误。
    pub fn clear_mac(&self) -> io::Result<()> {
        self.place.remove(MAC)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mac() -> SavedMac {
        SavedMac {
            mac_id: DeviceId::random(),
            mac_name: "黄小五的 MacBook Pro".to_owned(),
            mac_public_key: [4u8; 32],
            relay: Some("ws://203.0.113.10:38543".to_owned()),
            access_code: "test-access-code-0001".to_owned(),
            lan: vec!["192.168.1.20:51234".to_owned()],
        }
    }

    #[test]
    fn a_record_saved_before_lan_support_still_loads() {
        let dir = tempfile::tempdir().unwrap();
        let old = serde_json::json!({
            "macId": DeviceId::random(),
            "macName": "旧记录",
            "macPublicKey": vec![4u8; 32],
            "relay": "ws://203.0.113.10:38543",
            "accessCode": "test-access-code-0001",
        });
        std::fs::write(dir.path().join("mac.json"), old.to_string()).unwrap();

        let loaded = PhoneStore::new(dir.path()).load_mac().unwrap().unwrap();

        assert_eq!(loaded.relay.as_deref(), Some("ws://203.0.113.10:38543"));
        assert!(loaded.lan.is_empty());
    }

    #[test]
    fn missing_mac_is_none() {
        let dir = tempfile::tempdir().unwrap();

        assert_eq!(PhoneStore::new(dir.path()).load_mac().unwrap(), None);
    }

    #[test]
    fn mac_round_trips_and_file_is_private() {
        let dir = tempfile::tempdir().unwrap();
        let store = PhoneStore::new(dir.path().join("nested"));
        let saved = mac();

        store.save_mac(&saved).unwrap();

        assert_eq!(
            PhoneStore::new(dir.path().join("nested"))
                .load_mac()
                .unwrap(),
            Some(saved)
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.path().join("nested/mac.json"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn clear_mac_removes_it_and_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let store = PhoneStore::new(dir.path());
        store.save_mac(&mac()).unwrap();

        store.clear_mac().unwrap();
        store.clear_mac().unwrap();

        assert_eq!(store.load_mac().unwrap(), None);
    }

    #[test]
    fn corrupt_mac_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("mac.json"), b"{oops").unwrap();

        assert!(PhoneStore::new(dir.path()).load_mac().is_err());
    }

    #[test]
    fn identity_is_stable_across_calls() {
        let dir = tempfile::tempdir().unwrap();
        let store = PhoneStore::new(dir.path());

        assert_eq!(
            store.identity().unwrap().device_id,
            store.identity().unwrap().device_id
        );
    }

    #[test]
    fn preferences_default_to_off_and_survive_a_reload() {
        let dir = tempfile::tempdir().unwrap();
        let store = PhoneStore::new(dir.path().join("nested"));

        assert_eq!(store.load_preferences().unwrap(), Preferences::default());
        assert!(!Preferences::default().receive_in_background);

        store
            .save_preferences(&Preferences {
                receive_in_background: true,
                mic_mode: true,
                guided: true,
            })
            .unwrap();

        assert!(
            PhoneStore::new(dir.path().join("nested"))
                .load_preferences()
                .unwrap()
                .receive_in_background
        );
    }

    #[test]
    fn preferences_saved_before_the_microphone_mode_default_to_sessions() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("preferences.json"),
            br#"{"receiveInBackground":true}"#,
        )
        .unwrap();

        let loaded = PhoneStore::new(dir.path()).load_preferences().unwrap();

        assert!(loaded.receive_in_background);
        assert!(!loaded.mic_mode);
    }
}
