//! 检查与启动流程，供 launcher 和 launcher-cli 共用。

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::PCWSTR;

use crate::config::{App, Config};
use crate::guard::{self, Launched, Outcome, Requests};
use crate::monitor::{Monitor, timestamp};
use crate::ui::{AstrillUi, Filter};
use crate::{Result, exit_ip, firewall, system, wide};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stage {
    /// 只做后台检查。
    System,
    /// 打开菜单核对点击位置，不点击菜单项。
    Menu,
    /// 完整检查。
    All,
}

/// 检查的进展。
pub enum Progress {
    Passed(String),
    /// 即将操作 Astrill 界面，用户不应动鼠标。
    CheckingUi,
}

/// 指定配置文件的环境变量，主要供开发时使用。
pub const CONFIG_ENV: &str = "CLAUDE_LAUNCHER_CONFIG";

/// 配置文件：设置了 `CLAUDE_LAUNCHER_CONFIG` 时用它，否则用程序所在目录的 launcher.toml。
pub fn config_path() -> PathBuf {
    resolve_config(std::env::var_os(CONFIG_ENV))
}

fn resolve_config(from_env: Option<OsString>) -> PathBuf {
    match from_env.filter(|value| !value.is_empty()) {
        // 相对路径以当前目录为准；转成完整路径，交给托盘程序后含义不变。
        Some(path) => std::path::absolute(&path).unwrap_or_else(|_| path.into()),
        None => std::env::current_exe().unwrap_or_default().with_file_name("launcher.toml"),
    }
}

pub fn log_path() -> PathBuf {
    std::env::current_exe().unwrap_or_default().with_file_name("launcher.log")
}

/// 追加一行到程序目录下的 launcher.log。日志写不进去不应影响保护功能。
pub fn log(text: &str) {
    let _ = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path())
        .and_then(|mut file| writeln!(file, "{}  {text}", timestamp()));
}

/// 同一份配置只允许一个 Launcher，防止重复检查和争抢鼠标。
pub struct SingleInstance(HANDLE);

impl SingleInstance {
    /// 已有另一个 Launcher 在运行时返回 None。
    pub fn acquire(id: &str) -> Result<Option<Self>> {
        let name = wide(&format!("Local\\{id}"));
        unsafe {
            let handle = CreateMutexW(None, false, PCWSTR(name.as_ptr()));
            let exists = GetLastError() == ERROR_ALREADY_EXISTS;
            let guard = Self(handle.map_err(|e| format!("无法创建互斥体: {e}"))?);
            Ok((!exists).then_some(guard))
        }
    }
}

/// 配置文件对应的唯一标识，不区分大小写。
pub fn instance_id(config: &Path) -> String {
    format!("claude-launcher:{}", config.to_string_lossy().to_lowercase().replace('\\', "/"))
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// 检查到指定阶段，其中防火墙规则只检查 `apps` 的。返回从检查开始前就在运行的监控。
///
/// 调用前须先调用 `ui::init_dpi`。
pub fn check<'a>(
    config: &'a Config,
    apps: &[App],
    stage: Stage,
    mut report: impl FnMut(Progress),
) -> Result<Monitor<'a>> {
    let mut step = |name: &str, result: Result<()>| {
        result.map_err(|e| format!("{name}: {e}"))?;
        report(Progress::Passed(name.into()));
        Ok::<_, String>(())
    };

    // 在检查之前就开始监听，检查期间的任何变化也会被发现。
    let mut monitor = Monitor::start(config)?;
    let astrill = &config.astrill;
    step(&format!("服务 {}", config.service.name), system::check_service(&config.service.name))?;
    let mut pid = 0;
    let process = system::check_astrill_process(astrill).map(|found| pid = found);
    step("Astrill 进程、签名和版本", process)?;
    step("VPN 已连接，模式为 StealthVPN", system::check_vpn(astrill))?;
    step("防火墙规则", firewall::check_rules(apps.iter().flat_map(App::programs)))?;
    // 只核对点击位置时不需要联网查询。
    if stage != Stage::Menu {
        let ip = config.service.proxy_ip;
        step(&format!("对外 IP 为 {ip}"), exit_ip::check(ip))?;
    }
    if stage == Stage::System {
        return Ok(monitor);
    }

    let window = AstrillUi::new(pid, "Astrill")?;
    if stage == Stage::Menu {
        return window.hover_menu_items(Duration::from_secs(4)).map(|()| monitor);
    }
    report(Progress::CheckingUi);
    let (app, site) = window.read_filters().map_err(|e| format!("读取过滤器: {e}"))?;
    for (filter, actual, expected) in [
        (Filter::Application, app, &astrill.application_filter),
        (Filter::Site, site, &astrill.site_filter),
    ] {
        let name = format!("{} = {expected}", filter.title());
        if actual != *expected {
            return Err(format!("{name}: 当前是 {actual:?}"));
        }
        report(Progress::Passed(name));
    }
    // 处理检查期间积累的通知，并至少完成一次定时检查。
    let settle = Instant::now() + Duration::from_millis(300);
    while Instant::now() < settle {
        if let Some(reason) = monitor.poll() {
            return Err(format!("检查期间网络设定发生变化: {reason}"));
        }
    }
    Ok(monitor)
}

/// 完整检查，通过后启动 `requests` 中的实例并监控到全部结束。
pub fn launch(
    config: &Config,
    requests: &Requests,
    progress: impl FnMut(Progress),
    launched: impl FnMut(Launched),
) -> Result<Outcome> {
    // 先查一次，避免操作完 Astrill 界面才发现不能启动。
    let apps = requests.apps();
    for path in apps.iter().map(|app| &app.path) {
        if system::is_running(path)? {
            return Err(format!(
                "{} 已在运行，且不是由 Launcher 启动的，请先关闭它",
                path.display()
            ));
        }
    }
    let mut monitor = check(config, &apps, Stage::All, progress)?;
    // 监控期间可能启动其他应用，所以每次启动前都检查它的防火墙规则。
    guard::run(requests, || monitor.poll(), |app| firewall::check_rules(app.programs()), launched)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn environment_overrides_config_path() {
        let next_to_exe = std::env::current_exe().unwrap().with_file_name("launcher.toml");
        assert_eq!(resolve_config(None), next_to_exe);
        assert_eq!(resolve_config(Some("".into())), next_to_exe);
        let cwd = std::env::current_dir().unwrap();
        assert_eq!(resolve_config(Some("dev.toml".into())), cwd.join("dev.toml"));
        assert_eq!(resolve_config(Some(r"D:\x\a.toml".into())), Path::new(r"D:\x\a.toml"));
    }

    #[test]
    fn second_launcher_for_same_config_is_rejected() {
        let acquire =
            |path: &str| SingleInstance::acquire(&instance_id(Path::new(path))).unwrap();
        let first = acquire(r"C:\Temp\One\launcher.toml");
        assert!(first.is_some());
        assert!(acquire(r"c:\temp\one\Launcher.toml").is_none());
        assert!(acquire(r"C:\Temp\Two\launcher.toml").is_some());
        drop(first);
        assert!(acquire(r"C:\Temp\One\launcher.toml").is_some());
    }
}
