//! 打开 Astrill 的过滤器页面并读取当前值。
//!
//! 主窗口和菜单是自绘的，UIA 读不到内容，只能按相对位置点击。因此每次点击前都确认
//! 目标点确实属于预期的 Astrill 窗口，点击后都确认预期的结果已出现；任何一步不符就停止。
//! 本模块不修改过滤器的值；只在读完后点 OK 返回主界面。

use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, BSTR, w};

use crate::{Result, from_wide};

// 以下尺寸取自 Astrill 3.10.0.3073 在 150% 缩放下的实际窗口，使用时按主窗口宽度换算。
const MAIN_SIZE: (f64, f64) = (360.0, 453.0);
const MENU_SIZE: (f64, f64) = (348.0, 669.0);
const MENU_BUTTON: (f64, f64) = (22.5, 23.5);
const CLOSE_BUTTON: (f64, f64) = (335.0, 24.0);
const OK_BUTTON: (f64, f64) = (287.0, 378.5);
const MENU_BORDER: f64 = 3.0;
const ROW_HEIGHT: f64 = 39.0;
const MENU_TEXT_X: f64 = 130.0;

const STEP_TIMEOUT: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Filter {
    Application,
    Site,
}

impl Filter {
    pub fn title(self) -> &'static str {
        match self {
            Self::Application => "Application Filter",
            Self::Site => "Site Filter",
        }
    }

    /// 页面下拉框的全部选项。两个页面没有重复项，可据此确认打开的是哪一页。
    pub fn options(self) -> &'static [&'static str] {
        match self {
            Self::Application => {
                &["Tunnel all apps", "Tunnel only these apps", "Exclude these apps"]
            }
            Self::Site => &[
                "Tunnel all sites",
                "Tunnel only these sites",
                "Exclude these sites",
                "Only International sites",
                "Unblock sites",
            ],
        }
    }

    /// 菜单中的行号，从 0 开始；Settings 展开、Help 收起时共 17 行。
    fn menu_row(self) -> u32 {
        match self {
            Self::Application => 4,
            Self::Site => 5,
        }
    }
}

fn size(r: RECT) -> (f64, f64) {
    ((r.right - r.left) as f64, (r.bottom - r.top) as f64)
}

/// 宽高都与期望值相差不超过 1.5% 或 3 像素；菜单多或少一行会相差约 6%。
fn size_matches(actual: (f64, f64), expected: (f64, f64)) -> bool {
    let close = |a: f64, e: f64| (a - e).abs() <= (e * 0.015).max(3.0);
    close(actual.0, expected.0) && close(actual.1, expected.1)
}

fn is_main_size(r: RECT) -> bool {
    let (w, h) = size(r);
    w > 100.0 && size_matches((w, h), (w, w * MAIN_SIZE.1 / MAIN_SIZE.0))
}

fn scaled_point(origin: RECT, offset: (f64, f64), scale: f64) -> POINT {
    POINT {
        x: origin.left + (offset.0 * scale).round() as i32,
        y: origin.top + (offset.1 * scale).round() as i32,
    }
}

fn menu_item_point(main: RECT, menu: RECT, filter: Filter) -> Result<POINT> {
    let scale = size(main).0 / MAIN_SIZE.0;
    let expected = (MENU_SIZE.0 * scale, MENU_SIZE.1 * scale);
    if !size_matches(size(menu), expected) {
        return Err(format!(
            "菜单大小与适配的布局不符（实际 {:?}，预期约 {:.0}x{:.0}），已停止点击。\
             请确认菜单中 Settings 已展开、Help 已收起",
            size(menu),
            expected.0,
            expected.1
        ));
    }
    let y = MENU_BORDER + ROW_HEIGHT * (f64::from(filter.menu_row()) + 0.5);
    Ok(scaled_point(menu, (MENU_TEXT_X, y), scale))
}

fn rect_of(hwnd: HWND) -> Result<RECT> {
    let mut r = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut r) }.map_err(|e| format!("无法读取窗口位置: {e}"))?;
    Ok(r)
}

fn text(s: BSTR) -> String {
    String::from_utf16_lossy(&s)
}

/// 指定进程中可见的、类名为 "Window" 的顶层窗口，附标题。
fn visible_windows(pid: u32) -> Vec<(HWND, String)> {
    unsafe extern "system" fn collect(hwnd: HWND, param: LPARAM) -> BOOL {
        unsafe { (*(param.0 as *mut Vec<HWND>)).push(hwnd) };
        true.into()
    }
    let mut all: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&raw mut all as isize));
        all.into_iter()
            .filter_map(|hwnd| {
                let mut owner = 0;
                GetWindowThreadProcessId(hwnd, Some(&mut owner));
                if owner != pid || !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                    return None;
                }
                let (mut class, mut title) = ([0u16; 64], [0u16; 64]);
                GetClassNameW(hwnd, &mut class);
                GetWindowTextW(hwnd, &mut title);
                (from_wide(&class) == "Window").then(|| (hwnd, from_wide(&title)))
            })
            .collect()
    }
}

fn wait_for<T>(what: &str, mut probe: impl FnMut() -> Option<T>) -> Result<T> {
    let deadline = Instant::now() + STEP_TIMEOUT;
    loop {
        if let Some(value) = probe() {
            return Ok(value);
        }
        if Instant::now() >= deadline {
            return Err(format!("等待超时：{what}"));
        }
        sleep(POLL);
    }
}

/// 不影响结论的问题：命令行版显示在屏幕上，两个版本都写入日志。
fn warn(text: &str) {
    eprintln!("  提示: {text}");
    crate::app::log(&format!("提示: {text}"));
}

/// 进程启动时调用一次，保证窗口坐标都是真实像素。
pub fn init_dpi() -> Result<()> {
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) }
        .map_err(|e| format!("无法设置 DPI 感知: {e}"))
}

pub struct AstrillUi {
    pid: u32,
    tray_name: String,
    uia: IUIAutomation,
}

impl AstrillUi {
    /// `tray_name` 是托盘图标名称中包含的文字。
    pub fn new(pid: u32, tray_name: &str) -> Result<Self> {
        let uia = unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED)
                .ok()
                .and_then(|()| CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER))
                .map_err(|e| format!("无法初始化 UI Automation: {e}"))?
        };
        Ok(Self { pid, tray_name: tray_name.into(), uia })
    }

    /// 依次打开两个过滤器页面并读取值，随后回到主界面并缩回托盘。
    pub fn read_filters(&self) -> Result<(String, String)> {
        let _cursor = RestoreCursor::new();
        let main = self.show_main_window()?;
        let app = self.read_filter(main, Filter::Application)?;
        let site = self.read_filter(main, Filter::Site)?;
        // 值已读到，以下收尾失败不影响检查结论，只作记录。
        // OK 按钮的位置只在默认选项的页面上核对过，其他选项的页面布局可能不同，不点。
        if site == Filter::Site.options()[0]
            && let Err(e) = self.leave_site_page(main)
        {
            warn(&format!("未能返回 Astrill 主界面: {e}"));
        }
        if let Err(e) = self.hide_main_window(main) {
            warn(&format!("未能把 Astrill 缩回托盘: {e}"));
        }
        Ok((app, site))
    }

    /// 打开菜单，只把鼠标移到两个菜单项上，不点击，供人工核对位置。
    pub fn hover_menu_items(&self, pause: Duration) -> Result<()> {
        let _cursor = RestoreCursor::new();
        let main = self.show_main_window()?;
        let menu = self.open_menu(main)?;
        for filter in [Filter::Application, Filter::Site] {
            let point = menu_item_point(rect_of(main)?, rect_of(menu)?, filter)?;
            self.move_to(menu, point)?;
            println!("  鼠标现在应停在 \"{}...\" 上", filter.title());
            sleep(pause);
        }
        Ok(())
    }

    fn main_window(&self) -> Option<HWND> {
        visible_windows(self.pid)
            .into_iter()
            .find(|(hwnd, title)| title == "Astrill" && rect_of(*hwnd).is_ok_and(is_main_size))
            .map(|(hwnd, _)| hwnd)
    }

    fn menu_window(&self, main: HWND) -> Option<HWND> {
        visible_windows(self.pid).into_iter().map(|(hwnd, _)| hwnd).find(|&hwnd| hwnd != main)
    }

    fn show_main_window(&self) -> Result<HWND> {
        if self.main_window().is_none() {
            self.invoke_tray_icon()?;
        }
        let main = wait_for("Astrill 主窗口出现", || self.main_window())?;
        // 能否成功置前由点击前的窗口归属检查把关。
        let _ = unsafe { SetForegroundWindow(main) };
        self.wait_stable(main)?;
        Ok(main)
    }

    fn invoke_tray_icon(&self) -> Result<()> {
        let hint = "请把 Astrill 图标固定显示在任务栏上，或先手动打开它的主窗口";
        unsafe {
            let taskbar = FindWindowW(w!("Shell_TrayWnd"), None)
                .and_then(|h| self.uia.ElementFromHandle(h))
                .map_err(|e| format!("找不到任务栏: {e}"))?;
            let icons = self
                .uia
                .CreatePropertyCondition(
                    UIA_AutomationIdPropertyId,
                    &VARIANT::from("NotifyItemIcon"),
                )
                .and_then(|c| taskbar.FindAll(TreeScope_Descendants, &c))
                .map_err(|e| format!("无法读取任务栏图标: {e}"))?;
            let matches: Vec<_> = (0..icons.Length().unwrap_or(0))
                .filter_map(|i| icons.GetElement(i).ok())
                .filter(|e| e.CurrentName().is_ok_and(|n| text(n).contains(&self.tray_name)))
                .collect();
            match &matches[..] {
                [icon] => icon
                    .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                    .and_then(|p| p.Invoke())
                    .map_err(|e| format!("无法点击托盘图标: {e}")),
                [] => Err(format!("任务栏上找不到 Astrill 图标。{hint}")),
                _ => Err(format!("任务栏上有多个匹配的 Astrill 图标。{hint}")),
            }
        }
    }

    /// 等窗口位置和大小不再变化，避免在弹出动画中点击。
    fn wait_stable(&self, hwnd: HWND) -> Result<()> {
        let mut last = None;
        wait_for("窗口停止变化", || {
            let now = rect_of(hwnd).ok();
            let stable = now.is_some() && now == last;
            last = now;
            stable.then_some(())
        })
    }

    fn open_menu(&self, main: HWND) -> Result<HWND> {
        if self.menu_window(main).is_some() {
            return Err("Astrill 已有其他弹出窗口，请先关闭它".into());
        }
        let rect = rect_of(main)?;
        self.click(main, scaled_point(rect, MENU_BUTTON, size(rect).0 / MAIN_SIZE.0))?;
        let menu = wait_for("Astrill 菜单弹出", || self.menu_window(main))?;
        self.wait_stable(menu)?;
        Ok(menu)
    }

    fn read_filter(&self, main: HWND, filter: Filter) -> Result<String> {
        let menu = self.open_menu(main)?;
        let point = menu_item_point(rect_of(main)?, rect_of(menu)?, filter)?;
        self.click(menu, point)?;
        wait_for("Astrill 菜单关闭", || self.menu_window(main).is_none().then_some(()))?;
        // 连续两次读到同一个值才采用，避免读到页面切换中的状态。
        let mut last = None;
        wait_for(&format!("{} 页面打开", filter.title()), || {
            let now = self.combo_value(main, filter);
            let stable = now.is_some() && now == last;
            last.clone_from(&now);
            if stable { now } else { None }
        })
    }

    /// 读取属于指定页面的下拉框的值；不是该页面时返回 None。
    fn combo_value(&self, main: HWND, filter: Filter) -> Option<String> {
        unsafe {
            let class = self
                .uia
                .CreatePropertyCondition(UIA_ClassNamePropertyId, &VARIANT::from("LCLComboBox"))
                .ok()?;
            let combos = self
                .uia
                .ElementFromHandle(main)
                .and_then(|e| e.FindAll(TreeScope_Descendants, &class))
                .ok()?;
            (0..combos.Length().ok()?).find_map(|i| {
                let combo = combos.GetElement(i).ok()?;
                let value = combo
                    .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .and_then(|p| p.CurrentValue())
                    .ok()?;
                let value = text(value);
                filter.options().contains(&value.as_str()).then_some(value)
            })
        }
    }

    fn leave_site_page(&self, main: HWND) -> Result<()> {
        let rect = rect_of(main)?;
        self.click(main, scaled_point(rect, OK_BUTTON, size(rect).0 / MAIN_SIZE.0))?;
        wait_for("过滤器页面关闭", || {
            self.combo_value(main, Filter::Site).is_none().then_some(())
        })
    }

    fn hide_main_window(&self, main: HWND) -> Result<()> {
        let rect = rect_of(main)?;
        self.click(main, scaled_point(rect, CLOSE_BUTTON, size(rect).0 / MAIN_SIZE.0))?;
        wait_for("Astrill 窗口隐藏", || self.main_window().is_none().then_some(()))
    }

    /// 目标点最上层的窗口必须就是预期的窗口，否则不点击。
    fn ensure_target(&self, window: HWND, point: POINT) -> Result<()> {
        let top = unsafe { GetAncestor(WindowFromPoint(point), GA_ROOT) };
        if top == window { Ok(()) } else { Err("Astrill 窗口被遮挡或已移动，已停止点击".into()) }
    }

    fn move_to(&self, window: HWND, point: POINT) -> Result<()> {
        self.ensure_target(window, point)?;
        unsafe { SetCursorPos(point.x, point.y) }.map_err(|e| format!("无法移动鼠标: {e}"))
    }

    fn click(&self, window: HWND, point: POINT) -> Result<()> {
        self.move_to(window, point)?;
        // 自绘菜单靠鼠标移动更新高亮项，留时间让它处理。
        sleep(Duration::from_millis(150));
        self.ensure_target(window, point)?;

        // 定位、按下、抬起一次提交，避免用户同时移动鼠标时点到别处。
        let metric = |m| unsafe { GetSystemMetrics(m) };
        let normalize = |v: i32, origin: i32, len: i32| {
            ((f64::from(v - origin) + 0.5) * 65536.0 / f64::from(len)) as i32
        };
        let dx = normalize(point.x, metric(SM_XVIRTUALSCREEN), metric(SM_CXVIRTUALSCREEN));
        let dy = normalize(point.y, metric(SM_YVIRTUALSCREEN), metric(SM_CYVIRTUALSCREEN));
        // 左右键互换时，SendInput 的“右键”才是用户的主键。
        let (down, up) = if metric(SM_SWAPBUTTON) != 0 {
            (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP)
        } else {
            (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP)
        };
        let place = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
        let inputs = [place, down, up].map(|flags| INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 { mi: MOUSEINPUT { dx, dy, dwFlags: flags, ..Default::default() } },
        });
        let sent = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
        if sent as usize == inputs.len() { Ok(()) } else { Err("系统拒绝了模拟点击".into()) }
    }
}

/// 结束时把鼠标放回原处。
struct RestoreCursor(Option<POINT>);

impl RestoreCursor {
    fn new() -> Self {
        let mut p = POINT::default();
        Self(unsafe { GetCursorPos(&mut p) }.is_ok().then_some(p))
    }
}

impl Drop for RestoreCursor {
    fn drop(&mut self) {
        if let Some(p) = self.0 {
            let _ = unsafe { SetCursorPos(p.x, p.y) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, w: i32, h: i32) -> RECT {
        RECT { left, top, right: left + w, bottom: top + h }
    }

    #[test]
    fn menu_points_at_150_and_100_percent() {
        // menu.png 中两行文字的中心在菜单顶部下方约 179 和 218 像素。
        let p = |main, menu, f| menu_item_point(main, menu, f).map(|p| (p.x, p.y));
        let (main, menu) = (rect(0, 0, 360, 453), rect(6, 40, 348, 669));
        assert_eq!(p(main, menu, Filter::Application), Ok((136, 219)));
        assert_eq!(p(main, menu, Filter::Site), Ok((136, 258)));
        // uia-dump 在 100% 坐标下记录的真实尺寸。
        let (main, menu) = (rect(1433, 380, 240, 302), rect(1437, 407, 232, 446));
        assert_eq!(p(main, menu, Filter::Application), Ok((1524, 526)));
    }

    #[test]
    fn rejects_menu_with_extra_or_missing_row() {
        for rows in [-12, -1, 1, 3] {
            let menu = rect(6, 40, 348, 669 + 39 * rows);
            assert!(menu_item_point(rect(0, 0, 360, 453), menu, Filter::Site).is_err());
        }
    }

    #[test]
    fn recognizes_main_window_size() {
        assert!(is_main_size(rect(0, 0, 360, 453)));
        assert!(is_main_size(rect(0, 0, 240, 302)));
        assert!(!is_main_size(rect(0, 0, 502, 416)));
        assert!(!is_main_size(rect(0, 0, 0, 0)));
    }

    #[test]
    fn filter_options_do_not_overlap() {
        let site = Filter::Site.options();
        assert!(Filter::Application.options().iter().all(|o| !site.contains(o)));
    }
}
