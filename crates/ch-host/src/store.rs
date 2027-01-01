use std::io;
use std::path::PathBuf;

use ch_channel::DeviceId;
use ch_proto::WebPushTarget;
use serde::{Deserialize, Serialize};

/// 一台已配对的手机。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairedDevice {
    /// 手机的设备标识。
    pub device_id: DeviceId,
    /// 手机的身份公钥，之后每次连接都按它认证。
    pub public_key: [u8; 32],
    /// 手机的显示名称。
    pub name: String,
    /// 网页版登记的推送地址。手机应用没有。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_push: Option<WebPushTarget>,
}

/// 已配对设备的清单。有路径时每次改动都写回文件。
#[derive(Debug, Default)]
pub struct PairedDevices {
    path: Option<PathBuf>,
    devices: Vec<PairedDevice>,
}

impl PairedDevices {
    /// 只在内存里保存的清单，测试用。
    pub fn in_memory() -> Self {
        Self::default()
    }

    /// 从文件读取清单。文件不存在时得到空清单。
    ///
    /// # 错误
    /// 文件存在但无法读取或内容损坏时返回错误。
    pub fn load(path: impl Into<PathBuf>) -> io::Result<Self> {
        let path = path.into();
        let devices = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error),
        };
        Ok(Self {
            path: Some(path),
            devices,
        })
    }

    /// 加入一台设备；标识相同的旧记录被替换。
    ///
    /// # 错误
    /// 写回文件失败时返回错误，此时清单没有变。
    pub fn add(&mut self, device: PairedDevice) -> io::Result<()> {
        let mut devices = self.devices.clone();
        devices.retain(|existing| existing.device_id != device.device_id);
        devices.push(device);
        self.replace(devices)
    }

    /// 移除一台设备。返回它之前是否在清单里。
    ///
    /// # 错误
    /// 写回文件失败时返回错误，此时它还在清单里。
    pub fn remove(&mut self, device_id: DeviceId) -> io::Result<bool> {
        let mut devices = self.devices.clone();
        devices.retain(|existing| existing.device_id != device_id);
        let removed = devices.len() != self.devices.len();
        if removed {
            self.replace(devices)?;
        }
        Ok(removed)
    }

    /// 一台设备现在的推送地址。没有配对或没有登记时为空。
    pub(crate) fn web_push(&self, device_id: DeviceId) -> Option<&WebPushTarget> {
        let device = self
            .devices
            .iter()
            .find(|device| device.device_id == device_id);
        device?.web_push.as_ref()
    }

    /// 换掉一台设备的推送地址；空表示不再推送。设备不在清单里时什么也不做。
    ///
    /// # 错误
    /// 写回文件失败时返回错误，此时地址没有换。
    pub fn set_web_push(
        &mut self,
        device_id: DeviceId,
        target: Option<WebPushTarget>,
    ) -> io::Result<()> {
        let known = |device: &PairedDevice| device.device_id == device_id;
        let Some(at) = self.devices.iter().position(known) else {
            return Ok(());
        };
        if self.devices[at].web_push == target {
            return Ok(());
        }
        let mut devices = self.devices.clone();
        devices[at].web_push = target;
        self.replace(devices)
    }

    /// 按标识查找。
    pub fn get(&self, device_id: DeviceId) -> Option<&PairedDevice> {
        self.devices
            .iter()
            .find(|device| device.device_id == device_id)
    }

    /// 全部已配对设备，按配对先后。
    pub fn list(&self) -> &[PairedDevice] {
        &self.devices
    }

    /// 换成新的清单。先存下来再换：没存成却换了，再试一次会以为已经存过，重启后又变回去。
    fn replace(&mut self, devices: Vec<PairedDevice>) -> io::Result<()> {
        self.save(&devices)?;
        self.devices = devices;
        Ok(())
    }

    fn save(&self, devices: &[PairedDevice]) -> io::Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let bytes = serde_json::to_vec_pretty(devices)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        // 先写临时文件再改名，避免写到一半时留下损坏的清单。
        let temporary = path.with_extension("tmp");
        std::fs::write(&temporary, bytes)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600))?;
        }
        std::fs::rename(&temporary, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(name: &str) -> PairedDevice {
        PairedDevice {
            device_id: DeviceId::random(),
            public_key: [3u8; 32],
            name: name.to_owned(),
            web_push: None,
        }
    }

    #[test]
    fn devices_survive_reload() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state/devices.json");
        let phone = device("黄小五的 iPhone");
        let mut devices = PairedDevices::load(&path).unwrap();
        devices.add(phone.clone()).unwrap();

        let reloaded = PairedDevices::load(&path).unwrap();

        assert_eq!(reloaded.list(), std::slice::from_ref(&phone));
        assert_eq!(reloaded.get(phone.device_id), Some(&phone));
    }

    #[test]
    fn adding_same_device_replaces_it() {
        let mut devices = PairedDevices::in_memory();
        let first = device("旧名称");
        let renamed = PairedDevice {
            name: "新名称".to_owned(),
            ..first.clone()
        };

        devices.add(first).unwrap();
        devices.add(renamed.clone()).unwrap();

        assert_eq!(devices.list(), &[renamed]);
    }

    #[test]
    fn remove_reports_whether_device_existed() {
        let mut devices = PairedDevices::in_memory();
        let phone = device("李小五的手机");
        devices.add(phone.clone()).unwrap();

        assert!(devices.remove(phone.device_id).unwrap());
        assert!(!devices.remove(phone.device_id).unwrap());
        assert!(devices.get(phone.device_id).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_push_address_that_could_not_be_saved_is_saved_when_tried_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("devices.json");
        let mut devices = PairedDevices::load(&path).unwrap();
        devices.add(device("x")).unwrap();
        let id = devices.list()[0].device_id;
        let target = WebPushTarget {
            endpoint: "https://push.demo/a".into(),
            p256dh: String::new(),
            auth: String::new(),
        };

        // 临时文件的位置上有个目录，写不进去。
        let blocker = path.with_extension("tmp");
        std::fs::create_dir(&blocker).unwrap();
        assert!(devices.set_web_push(id, Some(target.clone())).is_err());
        std::fs::remove_dir(&blocker).unwrap();
        devices.set_web_push(id, Some(target.clone())).unwrap();

        let saved = PairedDevices::load(&path).unwrap();
        assert_eq!(saved.web_push(id), Some(&target));
    }

    #[cfg(unix)]
    #[test]
    fn a_change_that_could_not_be_saved_is_undone_and_saved_when_tried_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("devices.json");
        let mut devices = PairedDevices::load(&path).unwrap();
        let old = device("旧手机");
        devices.add(old.clone()).unwrap();
        let renamed = PairedDevice {
            name: "改了名的旧手机".into(),
            ..old.clone()
        };
        let blocker = path.with_extension("tmp");
        std::fs::create_dir(&blocker).unwrap();

        // 没存下来的配对不算数，原来的记录还在。
        assert!(devices.add(device("新手机")).is_err());
        assert!(devices.add(renamed).is_err());
        assert_eq!(devices.list(), std::slice::from_ref(&old));

        // 没撤销成的仍在清单里，再撤销一次会真的写进文件。
        assert!(devices.remove(old.device_id).is_err());
        assert_eq!(devices.list(), std::slice::from_ref(&old));
        std::fs::remove_dir(&blocker).unwrap();
        assert!(devices.remove(old.device_id).unwrap());
        assert!(PairedDevices::load(&path).unwrap().list().is_empty());
    }

    #[test]
    fn saved_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("devices.json");
        let mut devices = PairedDevices::load(&path).unwrap();
        devices.add(device("x")).unwrap();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;

        assert_eq!(mode, 0o600);
    }

    #[test]
    fn corrupt_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("devices.json");
        std::fs::write(&path, b"{not json").unwrap();

        assert!(PairedDevices::load(&path).is_err());
    }
}
