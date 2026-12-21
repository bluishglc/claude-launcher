//! 监听服务、Astrill 进程和 VPN 的变化。全程只读，普通权限即可。
//!
//! 系统通知负责第一时间唤醒，定时检查兜底。实测 VPN 断开、切换服务器和修改过滤器都会先删除
//! /1 路由，约 0.4 秒后网卡才断开；路由通知偶尔会晚到 250 毫秒，所以定时检查不能省。

// Windows 枚举常量沿用 SDK 命名，用于 match 时会触发该告警。
#![allow(non_upper_case_globals)]

use std::ffi::c_void;
use std::fmt;
use std::fs::File;
use std::io::Write;
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HANDLE, SYSTEMTIME, WAIT_OBJECT_0};
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::Networking::WinSock::AF_INET;
use windows::Win32::System::Services::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::{
    INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, SleepEx, WaitForSingleObject,
};
use windows::core::PCWSTR;

use crate::config::Config;
use crate::{Result, system, wide};

/// 监控时的快速检查间隔；每次只查路由和服务，约 0.1 毫秒。
const TICK: Duration = Duration::from_millis(20);
/// 每隔多少次快速检查做一次完整检查（约 1 秒一次，每次约 5 毫秒）。
const FULL_CHECK_EVERY: u32 = 50;
/// 观察模式的检查间隔，每次都是完整检查。
const WATCH_TICK: Duration = Duration::from_millis(100);

/// VPN 网卡的接口索引，供通知回调过滤无关网卡；0 表示未知。
static VPN_INDEX: AtomicU32 = AtomicU32::new(0);

/// 一次系统通知。
struct Event {
    at: SYSTEMTIME,
    raised: Instant,
    text: String,
    /// 通知本身就说明网络设定已变化，无需再核对。
    alarm: bool,
}

impl Event {
    fn new(text: impl Into<String>) -> Self {
        Self { at: unsafe { GetLocalTime() }, raised: Instant::now(), text: text.into(), alarm: false }
    }

    fn alarm_if(self, alarm: bool) -> Self {
        Self { alarm, ..self }
    }
}

fn service_state_name(state: SERVICE_STATUS_CURRENT_STATE) -> &'static str {
    match state {
        SERVICE_STOPPED => "已停止",
        SERVICE_START_PENDING => "正在启动",
        SERVICE_STOP_PENDING => "正在停止",
        SERVICE_RUNNING => "运行中",
        SERVICE_CONTINUE_PENDING => "正在恢复",
        SERVICE_PAUSE_PENDING => "正在暂停",
        SERVICE_PAUSED => "已暂停",
        _ => "未知",
    }
}

/// 某一时刻的完整状态；任何一项变化都意味着网络设定不再可信。
#[derive(Clone, PartialEq)]
struct State {
    service: Result<(SERVICE_STATUS_CURRENT_STATE, u32)>,
    astrill: Result<Vec<u32>>,
    stealth: Result<Vec<u32>>,
    adapter: Result<Option<(u32, bool)>>,
    routes: Result<[bool; 2]>,
}

impl State {
    fn read(config: &Config) -> Self {
        let processes = system::processes();
        let adapter = system::adapter_status(&config.astrill.adapter);
        if let Ok(Some((index, _))) = adapter {
            VPN_INDEX.store(index, SeqCst);
        }
        let routes = match &adapter {
            Ok(Some((index, _))) => system::half_routes(*index),
            Ok(None) => Ok([false; 2]),
            Err(e) => Err(e.clone()),
        };
        let stealth = &config.astrill.stealth_process;
        Self {
            service: system::service_status(&config.service.name),
            astrill: processes
                .as_ref()
                .map(|list| system::pids_of_path(list, &config.astrill.path))
                .map_err(Clone::clone),
            stealth: processes.map(|list| {
                list.into_iter()
                    .filter(|(_, name)| name.eq_ignore_ascii_case(stealth))
                    .map(|(pid, _)| pid)
                    .collect()
            }),
            adapter,
            routes,
        }
    }

    fn describe(&self, config: &Config) -> [String; 5] {
        fn show<T>(value: &Result<T>, ok: impl FnOnce(&T) -> String) -> String {
            value.as_ref().map_or_else(|e| format!("读取失败: {e}"), ok)
        }
        let pids = |list: &Vec<u32>| match &list[..] {
            [] => "未运行".to_string(),
            some => format!("运行中 pid={some:?}"),
        };
        [
            format!(
                "服务 {}: {}",
                config.service.name,
                show(&self.service, |(s, pid)| format!("{} pid={pid}", service_state_name(*s)))
            ),
            format!("astrill.exe: {}", show(&self.astrill, pids)),
            format!("{}: {}", config.astrill.stealth_process, show(&self.stealth, pids)),
            format!(
                "网卡 {}: {}",
                config.astrill.adapter,
                show(&self.adapter, |a| match a {
                    None => "不存在".into(),
                    Some((index, true)) => format!("已连接 index={index}"),
                    Some((index, false)) => format!("已断开 index={index}"),
                })
            ),
            format!(
                "VPN 路由: {}",
                show(&self.routes, |r| match r {
                    [true, true] => "完整".into(),
                    [false, false] => "没有".into(),
                    _ => "只剩一条".into(),
                })
            ),
        ]
    }
}

/// 通知类型。
fn change_name(kind: MIB_NOTIFICATION_TYPE) -> &'static str {
    match kind {
        MibAddInstance => "新增",
        MibDeleteInstance => "删除",
        MibParameterNotification => "参数变化",
        _ => "其他",
    }
}

unsafe extern "system" fn on_route(
    context: *const c_void,
    row: *const MIB_IPFORWARD_ROW2,
    kind: MIB_NOTIFICATION_TYPE,
) {
    unsafe {
        let Some(row) = row.as_ref() else { return };
        // 只关心 VPN 网卡上的两条 /1 路由。
        if row.DestinationPrefix.PrefixLength != 1 || row.InterfaceIndex != VPN_INDEX.load(SeqCst) {
            return;
        }
        let first = row.DestinationPrefix.Prefix.Ipv4.sin_addr.S_un.S_un_b.s_b1;
        let sender = &*context.cast::<Sender<Event>>();
        let event = Event::new(format!("VPN 路由 {first}.0.0.0/1 {}", change_name(kind)));
        let _ = sender.send(event.alarm_if(kind == MibDeleteInstance));
    }
}

unsafe extern "system" fn on_interface(
    context: *const c_void,
    row: *const MIB_IPINTERFACE_ROW,
    kind: MIB_NOTIFICATION_TYPE,
) {
    unsafe {
        let Some(row) = row.as_ref() else { return };
        if row.InterfaceIndex != VPN_INDEX.load(SeqCst) {
            return;
        }
        let sender = &*context.cast::<Sender<Event>>();
        let _ = sender.send(Event::new(format!("VPN 网卡{}", change_name(kind))));
    }
}

/// 路由和网卡通知的注册；释放时注销。
struct NetworkWatch {
    handles: [HANDLE; 2],
    context: *mut Sender<Event>,
}

impl Drop for NetworkWatch {
    fn drop(&mut self) {
        unsafe {
            // 注销会等待正在执行的回调结束；全部成功后才能释放回调使用的 sender。
            let mut cancelled = true;
            for handle in self.handles {
                cancelled &= handle.is_invalid() || CancelMibChangeNotify2(handle).is_ok();
            }
            if cancelled {
                drop(Box::from_raw(self.context));
            }
        }
    }
}

fn watch_network(sender: Sender<Event>) -> Result<NetworkWatch> {
    let mut watch =
        NetworkWatch { handles: Default::default(), context: Box::into_raw(Box::new(sender)) };
    let context: *const c_void = watch.context.cast();
    let [route, interface] = &mut watch.handles;
    unsafe {
        NotifyRouteChange2(AF_INET, Some(on_route), context, 0, route)
            .ok()
            .map_err(|e| format!("无法监听路由变化: {e}"))?;
        NotifyIpInterfaceChange(AF_INET, Some(on_interface), Some(context), 0, interface)
            .ok()
            .map_err(|e| format!("无法监听网卡变化: {e}"))?;
    }
    Ok(watch)
}

/// 在独立线程中等待进程退出。
fn watch_process(pid: u32, sender: Sender<Event>) {
    std::thread::spawn(move || unsafe {
        let text = match OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            Ok(process) => {
                let result = WaitForSingleObject(process, INFINITE);
                let _ = CloseHandle(process);
                if result == WAIT_OBJECT_0 {
                    let event = Event::new(format!("astrill.exe（进程 {pid}）已退出"));
                    let _ = sender.send(event.alarm_if(true));
                    return;
                } else {
                    format!("等待进程 {pid} 失败，改用定时检查")
                }
            }
            Err(e) => format!("无法等待进程 {pid}，改用定时检查: {e}"),
        };
        let _ = sender.send(Event::new(text));
    });
}

unsafe extern "system" fn on_service(_: *const c_void) {
    // 只用来唤醒 SleepEx；结果在通知缓冲区里。
}

/// 在独立线程中监听服务状态。
fn watch_service(name: String, sender: Sender<Event>) {
    std::thread::spawn(move || {
        if let Err(e) = service_loop(&name, &sender) {
            let _ = sender.send(Event::new(format!("服务通知不可用，改用定时检查: {e}")));
        }
    });
}

fn service_loop(name: &str, sender: &Sender<Event>) -> Result<()> {
    const ALL_STATES: u32 = 0x7f;
    let (mut state, _) = system::service_status(name)?;
    unsafe {
        let scm = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT)
            .map_err(|e| e.to_string())?;
        let service = OpenServiceW(scm, PCWSTR(wide(name).as_ptr()), SERVICE_QUERY_STATUS)
            .map_err(|e| e.to_string())?;
        // 服务句柄和缓冲区在异步通知期间必须有效；放在堆上，出错返回时也不释放。
        let buffer = Box::into_raw(Box::new(SERVICE_NOTIFY_2W {
            dwVersion: SERVICE_NOTIFY_STATUS_CHANGE,
            pfnNotifyCallback: Some(on_service),
            ..Default::default()
        }));
        loop {
            // 各状态的通知位是 1 << (状态值 - 1)。排除当前状态，避免立即重复触发。
            let mask = ALL_STATES & !(1 << (state.0 - 1));
            let status = NotifyServiceStatusChangeW(service, SERVICE_NOTIFY(mask), buffer);
            if status != 0 {
                return Err(format!("注册失败（错误 {status}）"));
            }
            SleepEx(INFINITE, true);
            let notify = std::ptr::read_volatile(buffer);
            if notify.dwNotificationStatus != 0 {
                return Err(format!("通知失败（错误 {}）", notify.dwNotificationStatus));
            }
            state = notify.ServiceStatus.dwCurrentState;
            let event = Event::new(format!("服务 {name} {}", service_state_name(state)));
            if sender.send(event.alarm_if(state != SERVICE_RUNNING)).is_err() {
                return Ok(()); // 监控已结束
            }
        }
    }
}

/// 等待下一个通知；到达定时检查时间则返回 None。
fn next_event(receiver: &Receiver<Event>, deadline: Instant) -> Option<Event> {
    match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(event) => Some(event),
        Err(RecvTimeoutError::Timeout) => None,
        Err(RecvTimeoutError::Disconnected) => unreachable!("sender 由本函数的调用者持有"),
    }
}

/// 运行期间的监控：与开始时的状态相比，任何一项变化都视为网络设定失效。
pub struct Monitor<'a> {
    config: &'a Config,
    receiver: Receiver<Event>,
    /// 保证通道始终有效：各监听线程可能先后结束。
    _sender: Sender<Event>,
    _network: NetworkWatch,
    baseline: State,
    next_tick: Instant,
    ticks: u32,
}

impl<'a> Monitor<'a> {
    /// 开始监听并记录基准状态。调用者随后应检查当时的状态是否符合要求。
    pub fn start(config: &'a Config) -> Result<Self> {
        let (sender, receiver) = mpsc::channel();
        // 先读一次得到 VPN 网卡索引，通知才能过滤；监听就绪后再读一次作为基准，中间不留空隙。
        State::read(config);
        let network = watch_network(sender.clone())?;
        watch_service(config.service.name.clone(), sender.clone());
        let baseline = State::read(config);
        for pid in baseline.astrill.iter().flatten() {
            watch_process(*pid, sender.clone());
        }
        Ok(Self {
            config,
            receiver,
            _sender: sender,
            _network: network,
            baseline,
            next_tick: Instant::now(),
            ticks: 0,
        })
    }

    /// 等待到下一个通知或定时检查，网络设定已变化时返回原因。
    pub fn poll(&mut self) -> Option<String> {
        if let Some(event) = next_event(&self.receiver, self.next_tick) {
            return event.alarm.then_some(event.text);
        }
        self.next_tick = Instant::now() + TICK;
        self.ticks = self.ticks.wrapping_add(1);
        // 路由和服务查询很快，每次都查；完整检查较慢，每秒一次。
        self.quick_check().or_else(|| if self.ticks % FULL_CHECK_EVERY == 1 { self.full_check() } else { None })
    }

    fn quick_check(&self) -> Option<String> {
        let Ok(Some((index, _))) = self.baseline.adapter else {
            return Some("VPN 网卡不存在".into());
        };
        match system::half_routes(index) {
            Ok([true, true]) => {}
            Ok(_) => return Some("VPN 路由已消失".into()),
            Err(e) => return Some(e),
        }
        let service = system::service_status(&self.config.service.name);
        (service != self.baseline.service)
            .then(|| format!("服务 {} 已停止或重启", self.config.service.name))
    }

    fn full_check(&self) -> Option<String> {
        compare(&self.baseline, &State::read(self.config), self.config)
    }
}

fn compare(baseline: &State, now: &State, config: &Config) -> Option<String> {
    // 连接后几秒内会临时多出一个同名进程，所以只要求基准中的进程还有一个在运行。
    let stealth_alive = match (&baseline.stealth, &now.stealth) {
        (Ok(old), Ok(new)) => old.iter().any(|pid| new.contains(pid)),
        _ => false,
    };
    // 顺序与 State::describe 一致。
    let checks = [
        (now.service == baseline.service, "ProxiFyre 服务状态变化"),
        (now.astrill == baseline.astrill, "astrill.exe 已退出或重启"),
        (stealth_alive, "VPN 进程已退出或重启"),
        (now.adapter == baseline.adapter, "VPN 网卡状态变化"),
        (now.routes == baseline.routes, "VPN 路由变化"),
    ];
    let index = checks.iter().position(|(ok, _)| !ok)?;
    Some(format!("{}（{}）", checks[index].1, now.describe(config)[index]))
}

/// 同时写到屏幕和日志文件。
struct Log(File);

impl Log {
    fn line(&mut self, at: SYSTEMTIME, text: impl fmt::Display) {
        let line = format!(
            "{:02}:{:02}:{:02}.{:03}  {text}",
            at.wHour, at.wMinute, at.wSecond, at.wMilliseconds
        );
        println!("{line}");
        let _ = writeln!(self.0, "{line}");
    }
}

/// 当前本地时间，用于日志。
pub fn timestamp() -> String {
    let t = unsafe { GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
    )
}

/// 观察模式：打印每个通知和每次状态变化，直到 Ctrl+C。
pub fn watch(config: &Config) -> Result<()> {
    let now = unsafe { GetLocalTime() };
    let path = format!(
        "watch-{:04}{:02}{:02}-{:02}{:02}{:02}.log",
        now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond
    );
    let file = File::create(&path).map_err(|e| format!("无法创建日志 {path}: {e}"))?;
    let mut log = Log(file);

    let (sender, receiver) = mpsc::channel();
    let mut state = State::read(config);
    let _network = watch_network(sender.clone())?;
    watch_service(config.service.name.clone(), sender.clone());
    let mut waited: Vec<u32> = Vec::new();

    for line in state.describe(config) {
        log.line(now, format!("[初始] {line}"));
    }
    println!("正在观察，日志同时写入 {path}，按 Ctrl+C 结束。");

    let mut deadline = Instant::now() + WATCH_TICK;
    loop {
        // astrill.exe 重新启动后，接着等待新的进程。
        let current = state.astrill.clone().unwrap_or_default();
        for pid in current.iter().filter(|pid| !waited.contains(pid)) {
            watch_process(*pid, sender.clone());
        }
        waited = current;

        let event = next_event(&receiver, deadline);
        if let Some(event) = &event {
            log.line(event.at, format!("[通知] {}", event.text));
        }
        let new = State::read(config);
        if new != state {
            let source = match &event {
                Some(e) => format!("通知后 {} 毫秒确认", e.raised.elapsed().as_millis()),
                None => "定时检查发现".into(),
            };
            let at = unsafe { GetLocalTime() };
            for (old, new) in state.describe(config).iter().zip(new.describe(config)) {
                if *old != new {
                    log.line(at, format!("[变化] {new}（{source}）"));
                }
            }
            state = new;
        }
        if event.is_none() {
            deadline = Instant::now() + WATCH_TICK;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_exit_is_reported_promptly() {
        let mut child = std::process::Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let (sender, receiver) = mpsc::channel();
        watch_process(child.id(), sender);
        assert!(receiver.recv_timeout(Duration::from_millis(300)).is_err());
        let killed = Instant::now();
        child.kill().unwrap();
        let event = receiver.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(event.text.contains("已退出"), "{}", event.text);
        assert!(event.raised - killed < Duration::from_millis(100));
        let _ = child.wait();
    }

    #[test]
    fn detects_every_kind_of_change() {
        let config: Config = toml::from_str(crate::config::tests::SAMPLE).unwrap();
        let base = State {
            service: Ok((SERVICE_RUNNING, 1)),
            astrill: Ok(vec![2]),
            stealth: Ok(vec![3, 4]),
            adapter: Ok(Some((33, true))),
            routes: Ok([true; 2]),
        };
        let check = |change: fn(&mut State)| {
            let mut now = base.clone();
            change(&mut now);
            compare(&base, &now, &config)
        };
        assert_eq!(check(|_| {}), None);
        // 连接后的临时进程消失或出现，不算变化。
        assert_eq!(check(|s| s.stealth = Ok(vec![3])), None);
        assert_eq!(check(|s| s.stealth = Ok(vec![3, 4, 5])), None);
        let changes: [fn(&mut State); 8] = [
            |s| s.service = Ok((SERVICE_STOP_PENDING, 1)),
            |s| s.service = Ok((SERVICE_RUNNING, 9)),
            |s| s.astrill = Ok(vec![]),
            |s| s.stealth = Ok(vec![9]),
            |s| s.adapter = Ok(Some((33, false))),
            |s| s.adapter = Ok(None),
            |s| s.routes = Ok([true, false]),
            |s| s.routes = Err("读取失败".into()),
        ];
        for (i, change) in changes.into_iter().enumerate() {
            assert!(check(change).is_some(), "第 {i} 种变化没有被发现");
        }
    }

    #[test]
    fn steady_service_and_network_stay_quiet() {
        // 注册成功且状态不变时，不应有任何通知，也不应空转。
        let (sender, receiver) = mpsc::channel();
        let _network = watch_network(sender.clone()).unwrap();
        watch_service("RpcSs".into(), sender);
        let event = receiver.recv_timeout(Duration::from_millis(500));
        assert!(event.is_err(), "{}", event.unwrap().text);
    }

    #[test]
    fn missing_service_reports_fallback() {
        let (sender, receiver) = mpsc::channel();
        watch_service("no-such-service".into(), sender);
        let event = receiver.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(event.text.contains("改用定时检查"));
    }
}
