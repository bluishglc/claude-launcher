//! 查询本机对外暴露的 IP，确认流量经过指定的代理。
//!
//! ProxiFyre 按程序决定是否走代理，这里看到的是本程序自己的出口，
//! 所以 ProxiFyre 需要同时代理本程序和要启动的应用。

use std::ffi::c_void;
use std::net::Ipv4Addr;

use windows::Win32::Networking::WinHttp::*;
use windows::core::{Error, HSTRING, PCWSTR, w};

use crate::Result;

/// 以纯文本返回访问者 IPv4 地址的公共服务 (域名, 路径)，只访问 HTTPS。
/// 前一个查询失败时才用下一个，避免单个服务故障导致无法启动。
const SERVICES: [(&str, &str); 3] =
    [("api.ipify.org", "/"), ("checkip.amazonaws.com", "/"), ("ipv4.icanhazip.com", "/")];

/// 解析、连接、发送、接收各阶段的超时，单位毫秒。
const TIMEOUT: i32 = 5000;

/// 确认对外暴露的 IP 是 `expected`；查询不到时同样返回错误。
pub fn check(expected: Ipv4Addr) -> Result<()> {
    verify(expected, SERVICES.map(|(host, path)| (host, move || query(host, path))))
}

/// 采用第一个查询成功的结果；IP 不符时不再询问其他服务。
fn verify<F: FnOnce() -> Result<Ipv4Addr>>(
    expected: Ipv4Addr,
    services: impl IntoIterator<Item = (&'static str, F)>,
) -> Result<()> {
    let mut errors = Vec::new();
    for (host, query) in services {
        match query() {
            Ok(actual) if actual == expected => return Ok(()),
            Ok(actual) => return Err(format!("当前是 {actual}，应为 {expected}")),
            Err(e) => errors.push(format!("{host}: {e}")),
        }
    }
    Err(format!("无法查询（{}）", errors.join("；")))
}

/// WinHTTP 句柄，释放时关闭。
struct Handle(*mut c_void);

impl Handle {
    fn new(raw: *mut c_void) -> windows::core::Result<Self> {
        if raw.is_null() { Err(Error::from_thread()) } else { Ok(Self(raw)) }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn query(host: &str, path: &str) -> Result<Ipv4Addr> {
    let (status, body) = get(host, path).map_err(|e| e.to_string())?;
    if status != 200 {
        return Err(format!("HTTP 状态码 {status}"));
    }
    parse(&body)
}

fn parse(body: &[u8]) -> Result<Ipv4Addr> {
    std::str::from_utf8(body)
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .ok_or_else(|| "返回的内容不是 IPv4 地址".into())
}

/// 返回 (状态码, 正文开头部分)。
fn get(host: &str, path: &str) -> windows::core::Result<(u32, Vec<u8>)> {
    unsafe {
        // 不使用系统代理设置，否则查到的可能不是 ProxiFyre 的出口。
        let session = Handle::new(WinHttpOpen(
            w!("claude-launcher"),
            WINHTTP_ACCESS_TYPE_NO_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ))?;
        WinHttpSetTimeouts(session.0, TIMEOUT, TIMEOUT, TIMEOUT, TIMEOUT)?;
        let connection = Handle::new(WinHttpConnect(session.0, &HSTRING::from(host), 443, 0))?;
        let request = Handle::new(WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            &HSTRING::from(path),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0)?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut())?;

        let mut status = 0u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&raw mut status).cast()),
            &mut (size_of::<u32>() as u32),
            std::ptr::null_mut(),
        )?;

        // IP 地址很短；内容超出缓冲区说明不是预期的返回，截断后也无法解析。
        let mut body = [0u8; 256];
        let mut len = 0;
        while len < body.len() {
            let mut read = 0;
            let rest = &mut body[len..];
            WinHttpReadData(request.0, rest.as_mut_ptr().cast(), rest.len() as u32, &mut read)?;
            if read == 0 {
                break;
            }
            len += read as usize;
        }
        Ok((status, body[..len].to_vec()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROXY: Ipv4Addr = Ipv4Addr::new(203, 0, 113, 10);
    const OTHER: Ipv4Addr = Ipv4Addr::new(198, 51, 100, 1);

    #[test]
    fn parses_plain_text_ip() {
        assert_eq!(parse(b"203.0.113.10\n"), Ok(PROXY));
        for bad in [&b""[..], b"<html>", b"203.0.113", b"2001:db8::1", b"\xff"] {
            assert!(parse(bad).is_err());
        }
    }

    #[test]
    fn falls_back_only_when_query_fails() {
        let check = |results: Vec<Result<Ipv4Addr>>| {
            verify(PROXY, results.into_iter().map(|r| ("host", move || r)))
        };
        assert_eq!(check(vec![Ok(PROXY), Err("不应查询".into())]), Ok(()));
        assert_eq!(check(vec![Err("超时".into()), Ok(PROXY)]), Ok(()));
        // 第一个服务报告不符时，后面的服务不能推翻结论。
        let error = check(vec![Ok(OTHER), Ok(PROXY)]).unwrap_err();
        assert!(error.contains("198.51.100.1") && error.contains("203.0.113.10"), "{error}");
        // 全部失败不能当作通过。
        assert!(check(vec![Err("超时".into()), Err("断开".into())]).unwrap_err().contains("断开"));
    }

    /// 需要联网，手动运行：cargo test -p launcher exit_ip -- --ignored --nocapture
    #[test]
    #[ignore]
    fn services_agree() {
        let ips = SERVICES.map(|(host, path)| {
            let ip = query(host, path);
            println!("{host}: {ip:?}");
            ip.unwrap()
        });
        assert!(ips.iter().all(|ip| *ip == ips[0]));
        check(ips[0]).unwrap();
        assert!(check(PROXY).is_err());
    }
}
