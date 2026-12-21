//! 不涉及界面的只读系统检查。

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Networking::WinSock::{AF_INET, AF_UNSPEC};
use windows::Win32::Security::WinTrust::*;
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
};
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Services::*;
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::core::{PCWSTR, PWSTR, w};

use crate::config::Astrill;
use crate::{Result, from_wide, wide};

/// 返回服务的 (状态, 进程 pid)。
pub(crate) fn service_status(name: &str) -> Result<(SERVICE_STATUS_CURRENT_STATE, u32)> {
    let mut status = SERVICE_STATUS_PROCESS::default();
    unsafe {
        let scm = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT)
            .map_err(|e| format!("无法连接服务管理器: {e}"))?;
        let result = OpenServiceW(scm, PCWSTR(wide(name).as_ptr()), SERVICE_QUERY_STATUS)
            .map_err(|e| format!("无法打开服务: {e}"))
            .and_then(|service| {
                let buf = std::slice::from_raw_parts_mut(
                    (&raw mut status).cast::<u8>(),
                    size_of::<SERVICE_STATUS_PROCESS>(),
                );
                let queried =
                    QueryServiceStatusEx(service, SC_STATUS_PROCESS_INFO, Some(buf), &mut 0);
                let _ = CloseServiceHandle(service);
                queried.map_err(|e| format!("无法查询服务: {e}"))
            });
        let _ = CloseServiceHandle(scm);
        result?;
    }
    Ok((status.dwCurrentState, status.dwProcessId))
}

pub fn check_service(name: &str) -> Result<()> {
    match service_status(name)? {
        (SERVICE_RUNNING, _) => Ok(()),
        (other, _) => Err(format!("服务未在运行（状态码 {}）", other.0)),
    }
}

/// 返回 (pid, 进程名)。
pub(crate) fn processes() -> Result<Vec<(u32, String)>> {
    let mut list = Vec::new();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)
            .map_err(|e| format!("无法枚举进程: {e}"))?;
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut next = Process32FirstW(snapshot, &mut entry);
        while next.is_ok() {
            list.push((entry.th32ProcessID, from_wide(&entry.szExeFile)));
            next = Process32NextW(snapshot, &mut entry);
        }
        let _ = CloseHandle(snapshot);
    }
    Ok(list)
}

fn process_path(pid: u32) -> Option<PathBuf> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 32768];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(process);
        ok.ok()?;
        Some(String::from_utf16_lossy(&buf[..len as usize]).into())
    }
}

/// 在进程列表中找出从指定路径运行的进程。
pub(crate) fn pids_of_path(list: &[(u32, String)], path: &Path) -> Vec<u32> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    list.iter()
        .filter(|(pid, n)| {
            n.eq_ignore_ascii_case(&name)
                && process_path(*pid).is_some_and(|p| p.as_os_str().eq_ignore_ascii_case(path))
        })
        .map(|(pid, _)| *pid)
        .collect()
}

/// 指定路径的程序是否已在运行。
pub fn is_running(path: &Path) -> Result<bool> {
    Ok(!pids_of_path(&processes()?, path).is_empty())
}

/// 找到从指定路径运行的唯一进程。
pub fn find_process(path: &Path) -> Result<u32> {
    match pids_of_path(&processes()?, path)[..] {
        [pid] => Ok(pid),
        [] => Err(format!("{} 未运行", path.display())),
        ref pids => Err(format!("{} 有多个进程在运行: {pids:?}", path.display())),
    }
}

fn file_version(path: &Path) -> Result<String> {
    let file = wide(&path.to_string_lossy());
    unsafe {
        let size = GetFileVersionInfoSizeW(PCWSTR(file.as_ptr()), None);
        if size == 0 {
            return Err(format!("{} 没有版本信息", path.display()));
        }
        // 用 u32 保证 VS_FIXEDFILEINFO 的对齐要求。
        let mut data = vec![0u32; size.div_ceil(4) as usize];
        GetFileVersionInfoW(PCWSTR(file.as_ptr()), None, size, data.as_mut_ptr().cast())
            .map_err(|e| format!("无法读取 {} 的版本: {e}", path.display()))?;
        let mut info: *mut c_void = std::ptr::null_mut();
        let mut len = 0;
        let found = VerQueryValueW(data.as_ptr().cast(), w!("\\"), &mut info, &mut len);
        if !found.as_bool() || (len as usize) < size_of::<VS_FIXEDFILEINFO>() {
            return Err(format!("{} 没有版本信息", path.display()));
        }
        let v = &*info.cast::<VS_FIXEDFILEINFO>();
        let (ms, ls) = (v.dwFileVersionMS, v.dwFileVersionLS);
        Ok(format!("{}.{}.{}.{}", ms >> 16, ms & 0xffff, ls >> 16, ls & 0xffff))
    }
}

/// 确认文件带有受信任且未被篡改的数字签名（不联网查询吊销状态）。
fn check_signature(path: &Path) -> Result<()> {
    let file = wide(&path.to_string_lossy());
    let mut info = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(file.as_ptr()),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut info },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let status = unsafe {
        let status = WinVerifyTrust(HWND::default(), &mut action, (&raw mut data).cast());
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(HWND::default(), &mut action, (&raw mut data).cast());
        status
    };
    if status == 0 {
        Ok(())
    } else {
        Err(format!("{} 的数字签名无效（{status:#010x}）", path.display()))
    }
}

/// 确认 Astrill 正在运行且是已适配的版本，返回其 pid。
pub fn check_astrill_process(config: &Astrill) -> Result<u32> {
    let pid = find_process(&config.path)?;
    check_signature(&config.path)?;
    let version = file_version(&config.path)?;
    if version != config.version {
        return Err(format!(
            "Astrill 版本是 {version}，但点击位置只适配了 {}，需要重新确认",
            config.version
        ));
    }
    Ok(pid)
}

/// 返回指定网卡的 (IPv4 接口索引, 是否为 Up)；网卡不存在时返回 None。
pub(crate) fn adapter_status(name: &str) -> Result<Option<(u32, bool)>> {
    const ERROR_BUFFER_OVERFLOW: u32 = 111;
    let mut size = 32 * 1024u32;
    for _ in 0..4 {
        // 用 u64 保证结构体的对齐要求。
        let mut buf = vec![0u64; size.div_ceil(8) as usize];
        unsafe {
            let status = GetAdaptersAddresses(
                AF_UNSPEC.0 as u32,
                GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER,
                None,
                Some(buf.as_mut_ptr().cast()),
                &mut size,
            );
            if status == ERROR_BUFFER_OVERFLOW {
                continue; // size 已更新为所需大小
            }
            if status != 0 {
                return Err(format!("无法枚举网卡（错误 {status}）"));
            }
            let mut next = buf.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
            while let Some(adapter) = next.as_ref() {
                if adapter.FriendlyName.to_string().is_ok_and(|n| n == name) {
                    let up = adapter.OperStatus == IfOperStatusUp;
                    return Ok(Some((adapter.Anonymous1.Anonymous.IfIndex, up)));
                }
                next = adapter.Next;
            }
        }
        return Ok(None);
    }
    Err("无法枚举网卡：列表持续变化".into())
}

/// 0.0.0.0/1 与 128.0.0.0/1 是否各自指向该接口。
pub(crate) fn half_routes(index: u32) -> Result<[bool; 2]> {
    let mut found = [false; 2];
    unsafe {
        let mut table: *mut MIB_IPFORWARD_TABLE2 = std::ptr::null_mut();
        GetIpForwardTable2(AF_INET, &mut table)
            .ok()
            .map_err(|e| format!("无法读取路由表: {e}"))?;
        let rows = std::slice::from_raw_parts(
            (&raw const (*table).Table).cast::<MIB_IPFORWARD_ROW2>(),
            (*table).NumEntries as usize,
        );
        for row in rows {
            let dest = &row.DestinationPrefix;
            if row.InterfaceIndex == index && dest.PrefixLength == 1 {
                found[usize::from(dest.Prefix.Ipv4.sin_addr.S_un.S_un_b.s_b1 >= 128)] = true;
            }
        }
        FreeMibTable(table.cast());
    }
    Ok(found)
}

/// 确认 VPN 已连接且模式为 StealthVPN。
///
/// 模式用排除法判断：本机只有 StealthVPN 能用，且 `stealth_process` 仅在连接期间运行。
pub fn check_vpn(config: &Astrill) -> Result<()> {
    match adapter_status(&config.adapter)? {
        None => return Err(format!("VPN 未连接：找不到网卡 {}", config.adapter)),
        Some((_, false)) => {
            return Err(format!("VPN 未连接：网卡 {} 不是启用状态", config.adapter));
        }
        Some((index, true)) if half_routes(index)? != [true; 2] => {
            return Err("VPN 未连接：默认流量没有指向 VPN 网卡".into());
        }
        Some(_) => {}
    }
    if processes()?.iter().any(|(_, n)| n.eq_ignore_ascii_case(&config.stealth_process)) {
        Ok(())
    } else {
        Err(format!("VPN 模式不是 StealthVPN：{} 未运行", config.stealth_process))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_states() {
        check_service("RpcSs").unwrap();
        assert!(check_service("no-such-service").is_err());
    }

    #[test]
    fn finds_own_process_by_full_path() {
        let exe = std::env::current_exe().unwrap();
        assert_eq!(find_process(&exe).unwrap(), std::process::id());
        let wrong_dir = Path::new("C:\\nowhere").join(exe.file_name().unwrap());
        assert!(find_process(&wrong_dir).is_err());
    }

    #[test]
    fn signature_and_version() {
        // 测试程序自身没有签名，也没有版本信息。
        let exe = std::env::current_exe().unwrap();
        assert!(check_signature(&exe).is_err());
        assert!(file_version(&exe).is_err());
        // explorer.exe 带内嵌签名。
        let explorer = Path::new(r"C:\Windows\explorer.exe");
        check_signature(explorer).unwrap();
        assert_eq!(file_version(explorer).unwrap().split('.').count(), 4);
    }

    #[test]
    fn missing_adapter_or_route() {
        assert_eq!(adapter_status("no-such-adapter"), Ok(None));
        assert_eq!(half_routes(u32::MAX), Ok([false; 2]));
    }
}
