//! 对照 MacVirtualInputUsageMonitorTests。设备与属性通知均由测试提供。

use super::{InputWatch, SinkError, notify};
use std::ffi::CStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(2);

struct Devices {
    entries: Vec<(u32, &'static CStr, &'static str)>,
    running: Arc<AtomicBool>,
    listened: Vec<(u32, usize)>,
    removed: Arc<AtomicUsize>,
    reads: mpsc::Sender<()>,
    read: Receiver<()>,
}

/// 记录替身的注册资源被释放的次数。
struct Registration(Arc<AtomicUsize>);

impl Drop for Registration {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

impl Devices {
    /// 用指定输入占用状态创建两个虚拟设备，其中一个是轻码的隐藏写端。
    fn new(running: bool) -> Self {
        let (reads, read) = mpsc::channel();
        Self {
            entries: vec![
                (113, c"CodeHushVirtualMic_2_UID", "轻码"),
                (56, c"CodeHushVirtualMic_UID", "轻码"),
            ],
            running: Arc::new(AtomicBool::new(running)),
            listened: Vec::new(),
            removed: Arc::default(),
            reads,
            read,
        }
    }

    /// 将监听接到替身，返回句柄及通知接收端。没有匹配的设备时返回驱动缺失错误。
    fn start(&mut self) -> Result<(InputWatch, Receiver<bool>), SinkError> {
        let (send, events) = mpsc::channel();
        let watch = InputWatch::listen(
            move |value| {
                let _ = send.send(value);
            },
            |uid, token| {
                let &(id, _, _) = self
                    .entries
                    .iter()
                    .find(|(_, device, _)| *device == uid)
                    .ok_or(SinkError::DriverMissing)?;
                self.listened.push((id, token));
                let registration = Registration(self.removed.clone());
                let running = self.running.clone();
                let reads = self.reads.clone();
                Ok(move || {
                    let _keep = &registration;
                    let active = running.load(Ordering::SeqCst);
                    let _ = reads.send(());
                    Ok(active)
                })
            },
        )?;
        Ok((watch, events))
    }
}

#[test]
fn initial_report_is_for_the_visible_input_only() {
    let mut devices = Devices::new(true);
    let (_watch, events) = devices.start().unwrap();
    assert_eq!(events.recv_timeout(WAIT), Ok(true));
    assert_eq!(devices.listened.len(), 1);
    assert_eq!(devices.listened[0].0, 56);
}

#[test]
fn repeated_notifications_keep_a_single_registration_per_watch() {
    let mut devices = Devices::new(false);
    let (watch, events) = devices.start().unwrap();
    assert_eq!(events.recv_timeout(WAIT), Ok(false));
    for _ in 0..3 {
        notify(devices.listened[0].1);
    }
    drop(watch);
    assert_eq!(devices.listened.len(), 1);
    assert_eq!(devices.removed.load(Ordering::SeqCst), 1);
}

#[test]
fn only_changes_are_published() {
    let mut devices = Devices::new(false);
    let (_watch, events) = devices.start().unwrap();
    let token = devices.listened[0].1;
    assert_eq!(events.recv_timeout(WAIT), Ok(false));
    devices.read.recv_timeout(WAIT).unwrap();
    for active in [false, true, true, false] {
        devices.running.store(active, Ordering::SeqCst);
        notify(token);
        devices.read.recv_timeout(WAIT).unwrap();
    }
    assert_eq!(events.recv_timeout(WAIT), Ok(true));
    assert_eq!(events.recv_timeout(WAIT), Ok(false));
    assert!(events.try_recv().is_err());
}

#[test]
fn late_notifications_cannot_cross_a_restart() {
    let mut devices = Devices::new(true);
    let (old, events) = devices.start().unwrap();
    assert_eq!(events.recv_timeout(WAIT), Ok(true));
    let old_token = devices.listened[0].1;
    std::thread::spawn(move || drop(old)).join().unwrap();
    assert_eq!(devices.removed.load(Ordering::SeqCst), 1);
    let (_new, next) = devices.start().unwrap();
    assert_eq!(next.recv_timeout(WAIT), Ok(true));
    assert_ne!(old_token, devices.listened[1].1);
    devices.running.store(false, Ordering::SeqCst);
    notify(old_token);
    assert_eq!(events.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    notify(devices.listened[1].1);
    assert_eq!(next.recv_timeout(WAIT), Ok(false));
    assert!(next.try_recv().is_err());
}

#[test]
fn missing_driver_does_not_install_a_listener() {
    let mut devices = Devices::new(true);
    devices.entries.truncate(1);
    assert!(matches!(devices.start(), Err(SinkError::DriverMissing)));
    assert!(devices.listened.is_empty());
}

#[test]
fn same_name_legacy_device_does_not_match_the_input_uid() {
    let mut devices = Devices::new(true);
    devices.entries = vec![
        (56, c"com.codehush.virtual-input", "轻码"),
        (57, c"CodeHushVirtualMic_UID", "轻码"),
    ];
    let (_watch, events) = devices.start().unwrap();
    assert_eq!(events.recv_timeout(WAIT), Ok(true));
    assert_eq!(devices.listened[0].0, 57);
}

#[test]
fn failed_first_read_releases_the_listener_without_a_false_report() {
    let removed = Arc::new(AtomicUsize::new(0));
    let result = InputWatch::listen(
        |_| panic!("读取失败不能报告空闲"),
        |_, _| {
            let registration = Registration(removed.clone());
            Ok(move || {
                let _keep = &registration;
                Err(SinkError::CoreAudio {
                    stage: 0,
                    status: -1,
                })
            })
        },
    );
    assert!(matches!(
        result,
        Err(SinkError::CoreAudio { status: -1, .. })
    ));
    assert_eq!(removed.load(Ordering::SeqCst), 1);
}

#[test]
fn a_notification_during_the_first_read_is_delivered_after_the_initial_value() {
    let (send, events) = mpsc::channel();
    let _watch = InputWatch::listen(
        move |active| {
            let _ = send.send(active);
        },
        |_, token| {
            let first = AtomicBool::new(true);
            Ok(move || {
                if first.swap(false, Ordering::SeqCst) {
                    notify(token);
                    return Ok(false);
                }
                Ok(true)
            })
        },
    )
    .unwrap();
    assert_eq!(events.recv_timeout(WAIT), Ok(false));
    assert_eq!(events.recv_timeout(WAIT), Ok(true));
}

#[test]
fn dropping_from_inside_the_callback_stops_without_joining_itself() {
    let slot = Arc::new(std::sync::Mutex::new(None::<InputWatch>));
    let owner = slot.clone();
    let active = Arc::new(AtomicBool::new(false));
    let reading = active.clone();
    let (send, events) = mpsc::channel();
    let mut token = 0;
    let watch = InputWatch::listen(
        move |value| {
            if value {
                let guard = owner.lock().unwrap().take();
                drop(guard);
            }
            let _ = send.send(value);
        },
        |_, id| {
            token = id;
            Ok(move || Ok(reading.load(Ordering::SeqCst)))
        },
    )
    .unwrap();
    assert_eq!(events.recv_timeout(WAIT), Ok(false));
    *slot.lock().unwrap() = Some(watch);
    active.store(true, Ordering::SeqCst);
    notify(token);
    assert_eq!(events.recv_timeout(WAIT), Ok(true));
    notify(token);
    assert_eq!(
        events.recv_timeout(WAIT),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
}
