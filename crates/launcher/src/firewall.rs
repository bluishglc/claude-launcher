//! 确认防火墙规则已就位（只读，普通权限即可）。
//!
//! 规则由 scripts/firewall.ps1 以管理员权限创建：禁止程序使用 VPN 以外的本机地址联网，
//! 这样 VPN 断开的瞬间由系统内核拦截，不依赖 Launcher 的反应速度。

use std::path::Path;

use windows::Win32::NetworkManagement::WindowsFirewall::*;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::core::BSTR;

use crate::Result;

/// 必须与 scripts/firewall.ps1 一致；规则内容改变时递增版本号，使旧规则失效。
const RULE_PREFIX: &str = "claude-launcher v1: ";

pub fn check_rules<'a>(programs: impl IntoIterator<Item = &'a Path>) -> Result<()> {
    unsafe {
        let policy: INetFwPolicy2 = CoInitializeEx(None, COINIT_MULTITHREADED)
            .ok()
            .and_then(|()| CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER))
            .map_err(|e| format!("无法读取防火墙: {e}"))?;
        let current = policy.CurrentProfileTypes().map_err(|e| format!("无法读取防火墙: {e}"))?;
        for profile in [NET_FW_PROFILE2_DOMAIN, NET_FW_PROFILE2_PRIVATE, NET_FW_PROFILE2_PUBLIC] {
            if current & profile.0 != 0
                && !policy.get_FirewallEnabled(profile).is_ok_and(|on| on.as_bool())
            {
                return Err("Windows 防火墙已关闭，规则不会生效".into());
            }
        }
        let rules = policy.Rules().map_err(|e| format!("无法读取防火墙规则: {e}"))?;
        for program in programs {
            let path = program.to_string_lossy();
            let valid = rules
                .Item(&BSTR::from(format!("{RULE_PREFIX}{path}")))
                .is_ok_and(|rule| is_effective(&rule, &path));
            if !valid {
                return Err(format!(
                    "{path} 的防火墙规则不存在或已被修改，请以管理员身份运行 scripts\\firewall.ps1 install"
                ));
            }
        }
    }
    Ok(())
}

/// 规则已启用，且在所有网络类型、所有协议上阻止该程序出站。
fn is_effective(rule: &INetFwRule, path: &str) -> bool {
    unsafe {
        rule.Enabled().is_ok_and(|v| v.as_bool())
            && rule.Action() == Ok(NET_FW_ACTION_BLOCK)
            && rule.Direction() == Ok(NET_FW_RULE_DIR_OUT)
            && rule.Profiles() == Ok(NET_FW_PROFILE2_ALL.0)
            && rule.Protocol() == Ok(NET_FW_IP_PROTOCOL_ANY.0)
            && rule
                .ApplicationName()
                .is_ok_and(|n| String::from_utf16_lossy(&n).eq_ignore_ascii_case(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_rule_is_rejected() {
        let error = check_rules([Path::new(r"C:\nowhere\none.exe")]).unwrap_err();
        assert!(error.contains("firewall.ps1"), "{error}");
        check_rules([]).unwrap();
    }

    #[test]
    fn weakened_rule_is_rejected() {
        // 规则对象只存在于内存，不写入系统。
        let path = r"C:\Temp\App.exe";
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
            let rule: INetFwRule =
                CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER).unwrap();
            rule.SetApplicationName(&BSTR::from(path)).unwrap();
            rule.SetDirection(NET_FW_RULE_DIR_OUT).unwrap();
            rule.SetAction(NET_FW_ACTION_BLOCK).unwrap();
            rule.SetProfiles(NET_FW_PROFILE2_ALL.0).unwrap();
            rule.SetEnabled(true.into()).unwrap();
            assert!(is_effective(&rule, r"c:\temp\app.exe"));
            assert!(!is_effective(&rule, r"C:\Temp\Other.exe"));
            rule.SetAction(NET_FW_ACTION_ALLOW).unwrap();
            assert!(!is_effective(&rule, path));
            rule.SetAction(NET_FW_ACTION_BLOCK).unwrap();
            rule.SetEnabled(false.into()).unwrap();
            assert!(!is_effective(&rule, path));
        }
    }
}
