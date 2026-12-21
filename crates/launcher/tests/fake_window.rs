//! 用模拟窗口端到端验证点击流程，不接触真实的 Astrill。
//! 会短暂移动鼠标，因此默认忽略；手动运行：
//! cargo test -p launcher --test fake_window -- --ignored

use std::sync::atomic::{AtomicI32, AtomicIsize, Ordering::SeqCst};
use std::sync::mpsc;
use std::time::Duration;

use launcher::ui::{AstrillUi, init_dpi};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{COLOR_WINDOW, HBRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

static MENU: AtomicIsize = AtomicIsize::new(0);
static COMBO: AtomicIsize = AtomicIsize::new(0);
/// 依次点过的菜单行，十进制逐位记录：先第 4 行再第 5 行即 45。
static ROWS: AtomicI32 = AtomicI32::new(0);
/// OK 按钮被点的次数。
static OK_CLICKS: AtomicI32 = AtomicI32::new(0);
static SITE_CHOICE: AtomicI32 = AtomicI32::new(0);

const LEFT: i32 = 200;
const TOP: i32 = 150;

fn hwnd(v: &AtomicIsize) -> HWND {
    HWND(v.load(SeqCst) as _)
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg != WM_LBUTTONUP {
            return DefWindowProcW(h, msg, wp, lp);
        }
        let (x, y) = ((lp.0 & 0xffff) as i32, ((lp.0 >> 16) & 0xffff) as i32);
        if h == hwnd(&MENU) {
            let row = (y - 3) / 39;
            ROWS.store(ROWS.load(SeqCst) * 10 + row, SeqCst);
            let _ = ShowWindow(h, SW_HIDE);
            let main = GetWindow(h, GW_OWNER).unwrap();
            match row {
                4 => show_page(main, &[w!("Tunnel all apps"), w!("Exclude these apps")], 0),
                5 => show_page(
                    main,
                    &[w!("Tunnel all sites"), w!("Unblock sites")],
                    SITE_CHOICE.load(SeqCst),
                ),
                _ => {}
            }
        } else if (17..46).contains(&x) && (10..36).contains(&y) {
            let _ = ShowWindow(hwnd(&MENU), SW_SHOWNOACTIVATE);
        } else if (238..337).contains(&x) && (361..397).contains(&y) {
            OK_CLICKS.fetch_add(1, SeqCst);
            let _ = DestroyWindow(hwnd(&COMBO));
        } else if (322..348).contains(&x) && (11..37).contains(&y) {
            let _ = ShowWindow(h, SW_HIDE);
        }
        LRESULT(0)
    }
}

unsafe fn show_page(main: HWND, items: &[PCWSTR], selected: i32) {
    unsafe {
        let _ = DestroyWindow(hwnd(&COMBO));
        let combo = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("LCLComboBox"),
            None,
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(CBS_DROPDOWNLIST as u32),
            15,
            63,
            322,
            200,
            Some(main),
            None,
            None,
            None,
        )
        .unwrap();
        for item in items {
            SendMessageW(combo, CB_ADDSTRING, None, Some(LPARAM(item.0 as isize)));
        }
        SendMessageW(combo, CB_SETCURSEL, Some(WPARAM(selected as usize)), None);
        COMBO.store(combo.0 as isize, SeqCst);
    }
}

unsafe fn popup(class: PCWSTR, title: PCWSTR, owner: Option<HWND>, r: [i32; 4]) -> HWND {
    unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class,
            title,
            WS_POPUP,
            r[0],
            r[1],
            r[2],
            r[3],
            owner,
            None,
            None,
            None,
        )
        .unwrap()
    }
}

/// 在独立线程创建主窗口、菜单和遮挡窗口，返回 (主窗口, 遮挡窗口)。
fn spawn_fake() -> (isize, isize) {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None).unwrap().into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as _),
            lpszClassName: w!("Window"),
            ..Default::default()
        };
        assert_ne!(RegisterClassW(&class), 0);
        let mut combo = WNDCLASSW::default();
        GetClassInfoW(None, w!("COMBOBOX"), &mut combo).unwrap();
        combo.hInstance = instance;
        combo.lpszClassName = w!("LCLComboBox");
        assert_ne!(RegisterClassW(&combo), 0);

        let main = popup(w!("Window"), w!("Astrill"), None, [LEFT, TOP, 360, 453]);
        let menu = popup(w!("Window"), w!(""), Some(main), [LEFT + 6, TOP + 40, 348, 669]);
        let cover = popup(w!("BUTTON"), w!("cover"), None, [LEFT, TOP, 60, 60]);
        MENU.store(menu.0 as isize, SeqCst);
        let _ = ShowWindow(main, SW_SHOWNOACTIVATE);
        tx.send((main.0 as isize, cover.0 as isize)).unwrap();
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });
    rx.recv().unwrap()
}

#[test]
#[ignore = "会移动鼠标"]
fn click_flow() {
    init_dpi().unwrap();
    let (main, cover) = spawn_fake();
    let (main, cover) = (HWND(main as _), HWND(cover as _));
    let show = |h, cmd| unsafe {
        let _ = ShowWindow(h, cmd);
        std::thread::sleep(Duration::from_millis(200));
    };
    let visible = |h| unsafe { IsWindowVisible(h).as_bool() };
    let ui = AstrillUi::new(std::process::id(), "no-such-tray-icon").unwrap();

    // 正常：两页各点一次，读到值后窗口隐藏。
    let values = ui.read_filters().unwrap();
    assert_eq!(values, ("Tunnel all apps".into(), "Tunnel all sites".into()));
    assert_eq!(ROWS.swap(0, SeqCst), 45);
    assert!(!visible(main));
    // 已点 OK 离开过滤器页面。
    assert_eq!(OK_CLICKS.swap(0, SeqCst), 1);
    assert!(!unsafe { IsWindow(Some(hwnd(&COMBO))) }.as_bool());

    // 不符合的值要如实读出。
    SITE_CHOICE.store(1, SeqCst);
    show(main, SW_SHOWNOACTIVATE);
    assert_eq!(ui.read_filters().unwrap().1, "Unblock sites");
    assert_eq!(ROWS.swap(0, SeqCst), 45);

    // 非默认选项的页面不点 OK，但仍缩回托盘。
    assert_eq!(OK_CLICKS.load(SeqCst), 0);
    assert!(!visible(main));

    // 窗口隐藏且找不到托盘图标时报错。
    assert!(ui.read_filters().unwrap_err().contains("找不到 Astrill 图标"));

    // 按钮被置顶窗口遮挡、主窗口置前也无法露出时，不点击。
    let layer = |h, after| unsafe {
        SetWindowPos(h, Some(after), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE).unwrap();
    };
    show(main, SW_SHOWNOACTIVATE);
    layer(main, HWND_NOTOPMOST);
    show(cover, SW_SHOWNOACTIVATE);
    assert!(ui.read_filters().unwrap_err().contains("遮挡"));
    assert!(!visible(hwnd(&MENU)));
    show(cover, SW_HIDE);
    layer(main, HWND_TOPMOST);

    // 悬停模式打开菜单但不点任何菜单项。
    ui.hover_menu_items(Duration::from_millis(300)).unwrap();
    assert!(visible(hwnd(&MENU)));
    assert_eq!(ROWS.load(SeqCst), 0);

    // 菜单已经开着时不继续。
    assert!(ui.read_filters().unwrap_err().contains("其他弹出窗口"));
    show(hwnd(&MENU), SW_HIDE);

    // 菜单多一行时不点击菜单项。
    unsafe { SetWindowPos(hwnd(&MENU), None, 0, 0, 348, 708, SWP_NOMOVE | SWP_NOZORDER) }.unwrap();
    assert!(ui.read_filters().unwrap_err().contains("菜单大小"));
    assert_eq!(ROWS.load(SeqCst), 0);
}
