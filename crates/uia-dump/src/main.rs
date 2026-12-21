//! 只读导出指定进程可见窗口的 UI Automation 控件树。
//!
//! 只读约束：本工具只读取属性和 Pattern 的当前状态。不得在此加入 Invoke、Toggle、
//! Select、Expand、SetValue、SetFocus、ShowWindow、SendInput 等任何会改变目标程序的调用。

// Windows 枚举常量沿用 SDK 命名，用于 match 时会触发该告警。
#![allow(non_upper_case_globals)]

use std::fmt::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowThreadProcessId, IsWindowVisible,
};
use windows::core::{BOOL, BSTR, Interface, Result as WinResult};

const USAGE: &str = "用法: uia-dump [--process astrill.exe] [--delay 秒数] [--out 文件]
  --process  目标进程名，默认 astrill.exe
  --delay    开始读取前的等待秒数，默认 5；用于切回目标窗口并展开菜单
  --out      输出文件，默认 uia-dump-<时间>.txt（当前目录）";

const MAX_NODES: usize = 5000;
const MAX_DEPTH: usize = 40;

struct Args {
    process: String,
    delay: u64,
    out: Option<PathBuf>,
}

fn parse_args(mut it: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut args = Args { process: "astrill.exe".into(), delay: 5, out: None };
    while let Some(flag) = it.next() {
        let mut value = || it.next().ok_or(format!("{flag} 缺少参数值"));
        match flag.as_str() {
            "--process" => args.process = value()?,
            "--delay" => args.delay = value()?.parse().map_err(|_| "--delay 必须是非负整数")?,
            "--out" => args.out = Some(value()?.into()),
            _ => return Err(format!("未知参数: {flag}")),
        }
    }
    Ok(args)
}

fn wide_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

fn find_pids(name: &str) -> WinResult<Vec<u32>> {
    let mut pids = Vec::new();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?;
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut next = Process32FirstW(snapshot, &mut entry);
        while next.is_ok() {
            if wide_to_string(&entry.szExeFile).eq_ignore_ascii_case(name) {
                pids.push(entry.th32ProcessID);
            }
            next = Process32NextW(snapshot, &mut entry);
        }
        let _ = CloseHandle(snapshot);
    }
    Ok(pids)
}

fn visible_windows(pids: &[u32]) -> WinResult<Vec<HWND>> {
    unsafe extern "system" fn collect(hwnd: HWND, param: LPARAM) -> BOOL {
        unsafe {
            if IsWindowVisible(hwnd).as_bool() {
                (*(param.0 as *mut Vec<HWND>)).push(hwnd);
            }
        }
        true.into()
    }
    let mut all: Vec<HWND> = Vec::new();
    unsafe { EnumWindows(Some(collect), LPARAM(&raw mut all as isize))? };
    all.retain(|&hwnd| {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        pids.contains(&pid)
    });
    Ok(all)
}

/// 把文本中的邮箱替换为 <email>，避免账号随导出结果外泄。
fn mask_emails(text: &str) -> String {
    let is_part = |c: char| c.is_alphanumeric() || "._%+-".contains(c);
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('@') {
        let (before, after) = (&rest[..at], &rest[at + 1..]);
        let local = before.trim_end_matches(is_part);
        let domain_len = after.find(|c| !is_part(c)).unwrap_or(after.len());
        if local.len() < before.len() && domain_len > 0 {
            out.push_str(local);
            out.push_str("<email>");
        } else {
            out.push_str(&rest[..at + 1 + domain_len]);
        }
        rest = &after[domain_len..];
    }
    out.push_str(rest);
    out
}

fn quoted(text: BSTR) -> String {
    format!("{:?}", mask_emails(&String::from_utf16_lossy(&text)))
}

fn control_type_name(id: UIA_CONTROLTYPE_ID) -> String {
    const NAMES: [&str; 41] = [
        "Button", "Calendar", "CheckBox", "ComboBox", "Edit", "Hyperlink", "Image", "ListItem",
        "List", "Menu", "MenuBar", "MenuItem", "ProgressBar", "RadioButton", "ScrollBar", "Slider",
        "Spinner", "StatusBar", "Tab", "TabItem", "Text", "ToolBar", "ToolTip", "Tree", "TreeItem",
        "Custom", "Group", "Thumb", "DataGrid", "DataItem", "Document", "SplitButton", "Window",
        "Pane", "Header", "HeaderItem", "Table", "TitleBar", "Separator", "SemanticZoom", "AppBar",
    ];
    usize::try_from(id.0 - 50000)
        .ok()
        .and_then(|i| NAMES.get(i))
        .map_or_else(|| format!("ControlType({})", id.0), |s| s.to_string())
}

struct Dumper {
    walker: IUIAutomationTreeWalker,
    out: String,
    nodes: usize,
}

impl Dumper {
    fn walk(&mut self, element: &IUIAutomationElement, depth: usize) {
        if self.nodes >= MAX_NODES || depth > MAX_DEPTH {
            let _ = writeln!(self.out, "{}...（达到上限，已截断）", "  ".repeat(depth));
            return;
        }
        self.nodes += 1;
        self.describe(element, depth);
        // 没有子节点或兄弟节点时 windows crate 返回 Err，循环随之结束。
        let mut child = unsafe { self.walker.GetFirstChildElement(element) };
        while let Ok(current) = child {
            self.walk(&current, depth + 1);
            if self.nodes >= MAX_NODES {
                break;
            }
            child = unsafe { self.walker.GetNextSiblingElement(&current) };
        }
    }

    fn describe(&mut self, e: &IUIAutomationElement, depth: usize) {
        let pad = "  ".repeat(depth);
        unsafe {
            let kind = e.CurrentControlType().map(control_type_name).unwrap_or("?".into());
            let rect = e.CurrentBoundingRectangle().unwrap_or_default();
            let _ = writeln!(
                self.out,
                "{pad}- {kind} Name={} Class={} AutomationId={} Framework={} hwnd={:#x} enabled={} offscreen={} rect=({},{})-({},{})",
                quoted(e.CurrentName().unwrap_or_default()),
                quoted(e.CurrentClassName().unwrap_or_default()),
                quoted(e.CurrentAutomationId().unwrap_or_default()),
                quoted(e.CurrentFrameworkId().unwrap_or_default()),
                e.CurrentNativeWindowHandle().unwrap_or_default().0 as usize,
                e.CurrentIsEnabled().unwrap_or_default().as_bool(),
                e.CurrentIsOffscreen().unwrap_or_default().as_bool(),
                rect.left, rect.top, rect.right, rect.bottom,
            );
        }
        let state = read_state(e);
        if !state.is_empty() {
            let _ = writeln!(self.out, "{pad}    {}", state.join(" | "));
        }
    }
}

fn pattern<T: Interface>(e: &IUIAutomationElement, id: UIA_PATTERN_ID) -> Option<T> {
    unsafe { e.GetCurrentPatternAs(id).ok() }
}

/// 读取各 Pattern 的当前状态；只访问 Current* 属性。
fn read_state(e: &IUIAutomationElement) -> Vec<String> {
    let mut s = Vec::new();
    unsafe {
        // 无法确认是否为密码框时，按密码框处理。
        let secret = e.CurrentIsPassword().map_or(true, |b| b.as_bool());
        let show = |v: BSTR| if secret { "<hidden>".into() } else { quoted(v) };

        if let Some(p) = pattern::<IUIAutomationValuePattern>(e, UIA_ValuePatternId) {
            s.push(format!("Value={}", show(p.CurrentValue().unwrap_or_default())));
        }
        if let Some(p) = pattern::<IUIAutomationTogglePattern>(e, UIA_TogglePatternId) {
            s.push(match p.CurrentToggleState() {
                Ok(ToggleState_On) => "Toggle=On".into(),
                Ok(ToggleState_Off) => "Toggle=Off".into(),
                other => format!("Toggle={other:?}"),
            });
        }
        if let Some(p) = pattern::<IUIAutomationSelectionItemPattern>(e, UIA_SelectionItemPatternId) {
            s.push(format!("IsSelected={}", p.CurrentIsSelected().unwrap_or_default().as_bool()));
        }
        if let Some(p) = pattern::<IUIAutomationExpandCollapsePattern>(e, UIA_ExpandCollapsePatternId) {
            s.push(match p.CurrentExpandCollapseState() {
                Ok(ExpandCollapseState_Expanded) => "ExpandCollapse=Expanded".into(),
                Ok(ExpandCollapseState_Collapsed) => "ExpandCollapse=Collapsed".into(),
                other => format!("ExpandCollapse={other:?}"),
            });
        }
        if pattern::<IUIAutomationInvokePattern>(e, UIA_InvokePatternId).is_some() {
            s.push("支持Invoke".into());
        }
        if let Some(p) =
            pattern::<IUIAutomationLegacyIAccessiblePattern>(e, UIA_LegacyIAccessiblePatternId)
        {
            let state = p.CurrentState().unwrap_or_default();
            // MSAA: 0x2 = SELECTED, 0x10 = CHECKED
            s.push(format!(
                "MSAA role={:#x} state={state:#x}{}{} value={} action={}",
                p.CurrentRole().unwrap_or_default(),
                if state & 0x10 != 0 { " [CHECKED]" } else { "" },
                if state & 0x2 != 0 { " [SELECTED]" } else { "" },
                show(p.CurrentValue().unwrap_or_default()),
                quoted(p.CurrentDefaultAction().unwrap_or_default()),
            ));
        }
    }
    s
}

fn run(args: Args) -> Result<PathBuf, String> {
    if args.delay > 0 {
        println!("{} 秒后开始读取，请切回目标窗口并保持需要导出的界面可见……", args.delay);
        std::thread::sleep(Duration::from_secs(args.delay));
    }
    let err = |e: windows::core::Error| e.to_string();

    let pids = find_pids(&args.process).map_err(err)?;
    if pids.is_empty() {
        return Err(format!("未找到进程 {}", args.process));
    }
    let windows = visible_windows(&pids).map_err(err)?;
    if windows.is_empty() {
        return Err(format!("{} 没有可见窗口，请先手动打开它的主窗口", args.process));
    }

    let automation: IUIAutomation = unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().map_err(err)?;
        CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).map_err(err)?
    };
    let walker = unsafe { automation.RawViewWalker() }.map_err(err)?;
    let mut dumper = Dumper { walker, out: String::new(), nodes: 0 };
    let _ = writeln!(dumper.out, "process={} pids={pids:?} windows={}", args.process, windows.len());

    for hwnd in windows {
        let mut class = [0u16; 256];
        unsafe { GetClassNameW(hwnd, &mut class) };
        let _ = writeln!(dumper.out, "\n=== hwnd={:#x} class={:?}", hwnd.0 as usize, wide_to_string(&class));
        match unsafe { automation.ElementFromHandle(hwnd) } {
            Ok(root) => dumper.walk(&root, 0),
            Err(e) => {
                let _ = writeln!(dumper.out, "读取失败: {e}");
            }
        }
    }
    let _ = writeln!(dumper.out, "\n共 {} 个节点", dumper.nodes);

    let path = args.out.unwrap_or_else(|| {
        let t = unsafe { GetLocalTime() };
        format!(
            "uia-dump-{:04}{:02}{:02}-{:02}{:02}{:02}.txt",
            t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
        )
        .into()
    });
    std::fs::write(&path, &dumper.out).map_err(|e| format!("写入 {} 失败: {e}", path.display()))?;
    println!("已导出 {} 个节点", dumper.nodes);
    Ok(std::path::absolute(&path).unwrap_or(path))
}

fn main() -> ExitCode {
    if std::env::args().skip(1).any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(e) => {
            eprintln!("{e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run(args) {
        Ok(path) => {
            println!("输出文件: {}", path.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("错误: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_emails() {
        assert_eq!(mask_emails("账号: a.b+c@x.com 已登录"), "账号: <email> 已登录");
        assert_eq!(mask_emails("a@b.c, d@e.f"), "<email>, <email>");
        assert_eq!(mask_emails("US @ 10"), "US @ 10");
        assert_eq!(mask_emails("StealthVPN"), "StealthVPN");
    }

    #[test]
    fn parses_args() {
        let parse = |a: &[&str]| parse_args(a.iter().map(|s| s.to_string()));
        assert_eq!(parse(&[]).unwrap().process, "astrill.exe");
        assert_eq!(parse(&["--delay", "0"]).unwrap().delay, 0);
        assert!(parse(&["--delay"]).is_err());
        assert!(parse(&["--bogus"]).is_err());
    }
}
