//! 启动前检查网络设定，运行期间持续监控，一旦变化就终止应用。

pub mod app;
pub mod config;
pub mod exit_ip;
pub mod firewall;
pub mod guard;
pub mod monitor;
pub mod system;
pub mod ui;

/// 面向用户的错误说明。任何检查失败都以 Err 返回，绝不当作通过。
pub type Result<T> = std::result::Result<T, String>;

pub(crate) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

pub(crate) fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}
