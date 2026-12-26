//! 托盘程序：没有窗口，在后台检查、启动并监控应用。
//!
//! 所有应用共用一个托盘程序。再次执行命令时，新进程把请求交给它后立即退出，
//! 所有应用由它统一监控。全部正常关闭后自动退出；检查未通过或应用被终止时
//! 留在托盘显示原因，可重新启动。

#![windows_subsystem = "windows"]

use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use launcher::Result;
use launcher::app::{self, Progress, SingleInstance};
use launcher::config::{App, Config};
use launcher::guard::{self, Launched, Outcome, Request, Requests};
use launcher::ui::init_dpi;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

const USAGE: &str = "用法: launcher [应用名称 [--location 目录] [附加参数…]]

检查网络设定，通过后启动应用，并在托盘中监控。
应用在 launcher.exe 所在目录的 launcher.toml 中配置，不写名称时启动第一个。
环境变量 CLAUDE_LAUNCHER_CONFIG 可以指定其他配置文件。
再次执行会再启动一个实例。--location 指定应用的工作目录，默认为当前目录。
附加参数接在配置的 args 之后，只对这一次有效。

诊断请用 launcher-cli.exe。";

const CLASS: PCWSTR = w!("ClaudeLauncherTray");
const WM_TRAY: u32 = WM_APP + 1;
const WM_UPDATE: u32 = WM_APP + 2;
const MENU_RESTART: usize = 1;
const MENU_LOG: usize = 2;
const MENU_EXIT: usize = 3;
/// 第一个应用的菜单编号，其余依次递增。
const MENU_APPS: usize = 100;

/// WM_COPYDATA 的标识，以及接收方的答复。0 表示没有处理，发送方会重试。
const COPY_REQUEST: usize = 0x4c41_0001;
const REPLY_ACCEPTED: isize = 1;
const REPLY_CHECKS_CHANGED: isize = 2;
const REPLY_BAD_CONFIG: isize = 3;

#[derive(Clone, Debug, PartialEq)]
enum Status {
    Checking,
    CheckingUi,
    Monitoring,
    /// 全部应用正常关闭。
    Finished,
    /// 检查未通过，应用没有启动。
    Failed(String),
    /// 网络设定变化，应用已被终止。
    Killed(String),
}

/// 内嵌的图标，值为 app.rc 中的编号。
#[derive(Clone, Copy, Debug, PartialEq)]
enum Icon {
    App = 1,
    Ok = 2,
    Error = 3,
}

impl Icon {
    /// 小图标尺寸的句柄，只加载一次。
    fn handle(self) -> HICON {
        static ICONS: [OnceLock<isize>; 3] = [const { OnceLock::new() }; 3];
        let icon = ICONS[self as usize - 1].get_or_init(|| unsafe {
            let module = GetModuleHandleW(None).unwrap_or_default();
            let (w, h) = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
            let id = PCWSTR(self as usize as _);
            LoadImageW(Some(module.into()), id, IMAGE_ICON, w, h, LR_DEFAULTCOLOR)
                .map_or(0, |icon| icon.0 as isize)
        });
        HICON(*icon as _)
    }
}

/// 工作线程发给界面线程的消息。
enum Update {
    Status(Status),
    /// 追加启动失败，监控照常进行。
    LaunchFailed(String),
}

impl Status {
    /// 托盘提示。Launcher 按名称查找 Astrill 的托盘图标，所以这里绝不能出现 "Astrill"。
    fn tip(&self) -> &'static str {
        match self {
            Self::Checking | Self::CheckingUi => "Claude Launcher: 正在检查",
            Self::Monitoring => "Claude Launcher: 正在监控",
            Self::Finished => "Claude Launcher: 已结束",
            Self::Failed(_) => "Claude Launcher: 检查未通过，应用未启动",
            Self::Killed(_) => "Claude Launcher: 应用已被终止",
        }
    }

    fn icon(&self) -> Icon {
        match self {
            Self::Checking | Self::CheckingUi | Self::Finished => Icon::App,
            Self::Monitoring => Icon::Ok,
            Self::Failed(_) | Self::Killed(_) => Icon::Error,
        }
    }

    /// 通知内容；None 表示不弹通知。
    fn notice(&self) -> Option<String> {
        match self {
            Self::Checking | Self::Monitoring | Self::Finished => None,
            Self::CheckingUi => Some(
                "正在检查 Astrill 设置是否正确，几秒内会自动操作窗口，请勿移动鼠标。".into(),
            ),
            Self::Failed(reason) => Some(format!("检查未通过，应用未启动。{reason}")),
            Self::Killed(reason) => Some(format!("网络设定变化，应用已被终止。{reason}")),
        }
    }

    /// 工作线程已经结束，可以重新启动。
    fn idle(&self) -> bool {
        matches!(self, Self::Failed(_) | Self::Killed(_))
    }
}

struct Tray {
    window: HWND,
    config_path: PathBuf,
    config: Arc<Config>,
    /// 最近一次请求的应用名称和工作目录，应用被终止后重新启动时使用。
    last: (String, PathBuf),
    /// 尚未启动的请求；检查未通过时保留，供“重新检查并启动”使用。
    requests: Requests,
    updates: Arc<Mutex<Vec<Update>>>,
    status: Status,
    taskbar_created: u32,
}

thread_local! {
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
}

/// 显示消息框，标题栏带应用图标。系统消息框没有这个选项，所以在它激活时设置。
fn message_box(
    owner: Option<HWND>,
    text: &str,
    style: MESSAGEBOX_STYLE,
) -> MESSAGEBOX_RESULT {
    unsafe extern "system" fn hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if code == HCBT_ACTIVATE as i32 {
            let icon = LPARAM(Icon::App.handle().0 as isize);
            let window = HWND(wp.0 as _);
            unsafe { SendMessageW(window, WM_SETICON, Some(WPARAM(ICON_SMALL as usize)), Some(icon)) };
        }
        unsafe { CallNextHookEx(None, code, wp, lp) }
    }
    unsafe {
        let hook = SetWindowsHookExW(WH_CBT, Some(hook), None, GetCurrentThreadId());
        let answer = MessageBoxW(owner, &HSTRING::from(text), w!("Claude Launcher"), style);
        if let Ok(hook) = hook {
            let _ = UnhookWindowsHookEx(hook);
        }
        answer
    }
}

/// 借用托盘状态。闭包内不得进入消息循环（菜单、对话框），否则会重复借用。
fn with_tray<T>(f: impl FnOnce(&mut Tray) -> T) -> Option<T> {
    TRAY.with(|tray| tray.try_borrow_mut().ok()?.as_mut().map(f))
}

fn copy_wide(target: &mut [u16], text: &str) {
    let mut end = 0;
    for c in text.chars() {
        let mut buf = [0; 2];
        let units = c.encode_utf16(&mut buf);
        if end + units.len() >= target.len() {
            break;
        }
        target[end..end + units.len()].copy_from_slice(units);
        end += units.len();
    }
    target[end..].fill(0);
}

impl Tray {
    fn icon_data(&self) -> NOTIFYICONDATAW {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_TRAY,
            hIcon: self.status.icon().handle(),
            ..Default::default()
        };
        copy_wide(&mut data.szTip, self.status.tip());
        data
    }

    fn add_icon(&self) {
        let _ = unsafe { Shell_NotifyIconW(NIM_ADD, &self.icon_data()) };
    }

    fn remove_icon(&self) {
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &self.icon_data()) };
    }

    /// 更新图标并显示通知，空文字表示收起上一条。
    /// 只用正文、不设标题，使整条通知的字体和颜色一致。
    fn refresh_icon(&self, notice: &str) {
        let mut data = self.icon_data();
        data.uFlags |= NIF_INFO;
        copy_wide(&mut data.szInfo, notice);
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
    }

    fn set_status(&mut self, status: Status) {
        self.status = status;
        // 没有新通知时用空通知收起上一条，例如检查结束后不再提示“请勿移动鼠标”。
        self.refresh_icon(&self.status.notice().unwrap_or_default());
        if self.status == Status::Finished {
            if self.requests.is_empty() {
                unsafe { PostQuitMessage(0) };
            } else {
                // 最后一个实例关闭的同时又来了新请求。
                self.start();
            }
        }
    }

    fn apply(&mut self, update: Update) {
        match update {
            Update::Status(status) => self.set_status(status),
            Update::LaunchFailed(reason) => {
                self.refresh_icon(&format!("未能启动应用。{reason}"));
            }
        }
    }

    /// 菜单打开时更新应用列表。监控期间检查要求不能变，读取失败时沿用原来的列表。
    fn reload_apps(&mut self) {
        if let Ok(config) = Config::load(&self.config_path)
            && (self.status.idle() || config.same_checks(&self.config))
        {
            self.config = Arc::new(config);
        }
    }

    /// “重新检查并启动”会启动的应用。
    fn retry_name(&self) -> String {
        let mut names: Vec<_> = self.requests.apps().into_iter().map(|app| app.name).collect();
        names.dedup();
        if names.is_empty() { self.last.0.clone() } else { names.join("、") }
    }

    /// 重新读取配置后启动流程，没有待处理的请求时启动最近一次的应用。
    fn restart(&mut self) {
        let loaded = Config::load(&self.config_path).and_then(|config| {
            let find = |name: &str| config.find(Some(name)).cloned();
            self.requests.refresh(find)?;
            if self.requests.is_empty() {
                self.push(find(&self.last.0)?, self.last.1.clone(), vec![]);
            }
            Ok(config)
        });
        match loaded {
            Ok(config) => {
                self.config = Arc::new(config);
                self.start();
            }
            Err(e) => {
                app::log(&format!("未通过，应用未启动: {e}"));
                self.set_status(Status::Failed(e));
            }
        }
    }

    fn push(&mut self, app: App, dir: PathBuf, extra: Vec<String>) {
        self.last = (app.name.clone(), dir.clone());
        self.requests.push(Request { app, dir, extra });
    }

    /// 菜单打开期间状态可能已变，`accept` 会按当前状态处理。
    fn launch_from_menu(&mut self, name: &str) {
        let error = match self.accept(name, current_dir(), vec![]) {
            REPLY_CHECKS_CHANGED => "[service] 或 [astrill] 已修改，请退出后重新启动 Launcher",
            REPLY_BAD_CONFIG => "配置文件有误，或其中已没有这个应用",
            _ => return,
        };
        self.refresh_icon(&format!("未能启动应用。{error}"));
    }

    /// 处理启动请求，来自命令行或菜单。每次都重新读取配置，所以新增的应用立即可用。
    fn accept(&mut self, name: &str, dir: PathBuf, extra: Vec<String>) -> isize {
        // 正在退出，让对方自己成为新的托盘程序。
        if self.status == Status::Finished {
            return 0;
        }
        let Ok(config) = Config::load(&self.config_path) else { return REPLY_BAD_CONFIG };
        let Ok(app) = config.find(Some(name)).cloned() else { return REPLY_BAD_CONFIG };
        if self.status.idle() {
            // 之前失败的请求作废，以这次为准，否则会多启动一个。
            self.requests.clear();
            self.push(app, dir, extra);
            self.restart();
            return REPLY_ACCEPTED;
        }
        if !config.same_checks(&self.config) {
            return REPLY_CHECKS_CHANGED;
        }
        self.config = Arc::new(config);
        self.push(app, dir, extra);
        REPLY_ACCEPTED
    }

    /// 在新线程中执行完整流程，进展通过 WM_UPDATE 通知界面线程。
    fn start(&mut self) {
        self.set_status(Status::Checking);
        let (updates, requests) = (self.updates.clone(), self.requests.clone());
        let config = self.config.clone();
        let window = self.window.0 as isize;
        let send = move |update| {
            updates.lock().unwrap_or_else(|e| e.into_inner()).push(update);
            let _ = unsafe {
                PostMessageW(Some(HWND(window as _)), WM_UPDATE, WPARAM(0), LPARAM(0))
            };
        };
        std::thread::spawn(move || {
            // 流程中出现内部错误时，作业对象随之释放，应用已被终止，这里负责如实显示。
            let status = catch_unwind(AssertUnwindSafe(|| work(&config, &requests, &send)))
                .unwrap_or_else(|_| Status::Failed("内部错误，应用已关闭".into()));
            app::log(&match &status {
                Status::Failed(e) => format!("未通过，应用未启动: {e}"),
                Status::Killed(reason) => format!("应用已被终止: {reason}"),
                _ => "全部应用已正常关闭".into(),
            });
            send(Update::Status(status));
        });
    }
}

fn work(config: &Config, requests: &Requests, send: &dyn Fn(Update)) -> Status {
    let names: Vec<_> = requests.apps().into_iter().map(|app| app.name).collect();
    app::log(&format!("开始检查，准备启动 {}", names.join("、")));
    let mut monitoring = false;
    let result = app::launch(
        config,
        requests,
        |progress| match progress {
            Progress::Passed(name) => app::log(&format!("通过: {name}")),
            Progress::CheckingUi => send(Update::Status(Status::CheckingUi)),
        },
        |launched| match launched {
            Launched::Started(request) => {
                app::log(&format!("已启动 {}，附加参数 {:?}", request.app.name, request.extra));
                if !std::mem::replace(&mut monitoring, true) {
                    send(Update::Status(Status::Monitoring));
                }
            }
            Launched::Failed(e) => {
                app::log(&format!("未能启动应用: {e}"));
                send(Update::LaunchFailed(e));
            }
        },
    );
    match result {
        Ok(Outcome::Exited) => Status::Finished,
        Ok(Outcome::Killed(reason)) => Status::Killed(reason),
        Err(e) => Status::Failed(e),
    }
}

fn open_log() {
    let path = HSTRING::from(app::log_path().as_os_str());
    unsafe { ShellExecuteW(None, w!("open"), &path, None, None, SW_SHOWNORMAL) };
}

fn show_menu(window: HWND) {
    let shown = with_tray(|t| {
        t.reload_apps();
        let names: Vec<_> = t.config.apps.iter().map(|app| app.name.clone()).collect();
        (t.status.clone(), names, t.retry_name())
    });
    let Some((status, names, retry)) = shown else { return };
    // "&" 在菜单中表示快捷键，需要转义。
    let escape = |text: &str| text.replace('&', "&&");
    let command = unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let add = |flags, id, text: &str| {
            let _ = AppendMenuW(menu, flags, id, &HSTRING::from(text));
        };
        add(MF_STRING | MF_GRAYED, 0, status.tip());
        if let Status::Failed(reason) | Status::Killed(reason) = &status {
            let short: String = reason.chars().take(80).collect();
            add(MF_STRING | MF_GRAYED, 0, &escape(&short));
        }
        add(MF_SEPARATOR, 0, "");
        if status.idle() {
            add(MF_STRING, MENU_RESTART, &escape(&format!("重新检查并启动 {retry}")));
            add(MF_SEPARATOR, 0, "");
        }
        if status.idle() || status == Status::Monitoring {
            for (i, name) in names.iter().enumerate() {
                add(MF_STRING, MENU_APPS + i, &escape(&format!("启动 {name}")));
            }
            add(MF_SEPARATOR, 0, "");
        }
        add(MF_STRING, MENU_LOG, "打开日志");
        let exit = if status == Status::Monitoring { "退出并关闭全部应用" } else { "退出" };
        add(MF_STRING, MENU_EXIT, exit);

        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        // 必须先置前，否则点击别处时菜单不会消失。
        let _ = SetForegroundWindow(window);
        let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
        let command = TrackPopupMenu(menu, flags, p.x, p.y, None, window, None);
        let _ = DestroyMenu(menu);
        command.0 as usize
    };
    // 菜单打开期间状态可能已变，执行前都再确认一次。
    match command {
        MENU_RESTART => {
            with_tray(|t| if t.status.idle() { t.restart() });
        }
        MENU_LOG => open_log(),
        MENU_EXIT => exit(window),
        id if id >= MENU_APPS => {
            with_tray(|t| t.launch_from_menu(&names[id - MENU_APPS]));
        }
        _ => {}
    }
}

fn exit(window: HWND) {
    if with_tray(|t| t.status.clone()) == Some(Status::Monitoring) {
        let answer = message_box(
            Some(window),
            "退出会立即关闭正在监控的全部应用，未保存的内容会丢失。\n\n确定退出吗？",
            MB_YESNO | MB_DEFBUTTON2 | MB_TOPMOST,
        );
        if answer != IDYES {
            return;
        }
        app::log("用户退出，同时关闭全部应用");
    }
    unsafe { PostQuitMessage(0) };
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TRAY => match lp.0 as u32 {
            WM_LBUTTONUP | WM_RBUTTONUP => show_menu(h),
            NIN_BALLOONUSERCLICK => open_log(),
            _ => {}
        },
        WM_UPDATE => {
            with_tray(|t| {
                let pending =
                    std::mem::take(&mut *t.updates.lock().unwrap_or_else(|e| e.into_inner()));
                pending.into_iter().for_each(|update| t.apply(update));
            });
        }
        WM_COPYDATA => {
            let data = unsafe { &*(lp.0 as *const COPYDATASTRUCT) };
            if data.dwData != COPY_REQUEST || data.lpData.is_null() {
                return LRESULT(0);
            }
            let bytes = unsafe {
                std::slice::from_raw_parts(data.lpData.cast::<u8>(), data.cbData as usize)
            };
            let reply = decode(bytes)
                .and_then(|(name, dir, extra)| with_tray(|t| t.accept(&name, dir, extra)));
            return LRESULT(reply.unwrap_or(0));
        }
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        // 资源管理器重启后，需要重新添加图标。
        _ if with_tray(|t| msg == t.taskbar_created) == Some(true) => {
            with_tray(|t| t.add_icon());
        }
        _ => return unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
    LRESULT(0)
}

fn current_dir() -> PathBuf {
    std::env::current_dir().unwrap_or_default()
}

/// 依次为应用名称、目录和附加参数，各以 NUL 结尾；命令行参数本身不可能包含 NUL。
fn encode(request: &Request) -> Vec<u8> {
    let dir = request.dir.to_string_lossy();
    let extra = request.extra.iter().map(String::as_str);
    let fields = [request.app.name.as_str(), &dir].into_iter().chain(extra);
    fields.flat_map(|field| field.bytes().chain([0])).collect()
}

fn decode(bytes: &[u8]) -> Option<(String, PathBuf, Vec<String>)> {
    let text = std::str::from_utf8(bytes).ok()?.strip_suffix('\0')?;
    let mut fields = text.split('\0').map(String::from);
    Some((fields.next()?, fields.next()?.into(), fields.collect()))
}

/// 把请求交给已在运行的托盘程序；返回 None 表示它没有处理。
fn hand_over(title: &HSTRING, message: &[u8]) -> Option<isize> {
    unsafe {
        let window = FindWindowW(CLASS, title).ok()?;
        // 允许对方把新实例的窗口显示到前台。
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        let _ = AllowSetForegroundWindow(pid);
        let data = COPYDATASTRUCT {
            dwData: COPY_REQUEST,
            cbData: message.len() as u32,
            lpData: message.as_ptr() as _,
        };
        let mut reply = 0;
        SendMessageTimeoutW(
            window,
            WM_COPYDATA,
            WPARAM(0),
            LPARAM(&raw const data as isize),
            SMTO_ABORTIFHUNG,
            3000,
            Some(&mut reply),
        );
        (reply != 0).then_some(reply as isize)
    }
}

/// 成为托盘程序；已有托盘程序时把请求交给它，返回 None。
fn become_tray_or_hand_over(id: &str, request: &Request) -> Result<Option<SingleInstance>> {
    let title = HSTRING::from(id);
    let message = encode(request);
    let deadline = Instant::now() + Duration::from_secs(5);
    // 对方可能刚启动、窗口还没建好，也可能正在退出，所以需要重试。
    while Instant::now() < deadline {
        if let Some(instance) = SingleInstance::acquire(id)? {
            return Ok(Some(instance));
        }
        match hand_over(&title, &message) {
            Some(REPLY_ACCEPTED) => return Ok(None),
            Some(REPLY_CHECKS_CHANGED) => {
                return Err("配置文件的 [service] 或 [astrill] 已修改，与正在进行的监控不一致。\
                            请先从托盘退出 Launcher，再重新启动"
                    .into());
            }
            Some(_) => return Err("正在运行的 Launcher 无法读取配置，请重试".into()),
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    Err("已有的 Launcher 没有响应，请从托盘退出它后重试".into())
}

/// 返回应用名称、工作目录和附加参数。
///
/// `--location` 只在紧跟应用名称时识别，其余内容都原样传给应用。
fn parse_args(args: Vec<String>) -> Result<(Option<String>, Option<PathBuf>, Vec<String>)> {
    let mut it = args.into_iter().peekable();
    let name = it.next();
    let mut location = None;
    if it.next_if(|arg| arg == "--location").is_some() {
        let mut dir = it.next().filter(|dir| !dir.is_empty()).ok_or("--location 缺少目录")?;
        // 盘符根目录写成 "C:\" 时，末尾的 \" 会被系统解析成引号，这里还原。
        if let Some(root) = dir.strip_suffix('"') {
            dir = format!("{root}\\");
        }
        let dir = PathBuf::from(dir);
        location = Some(std::path::absolute(&dir).unwrap_or(dir));
    }
    Ok((name, location, it.collect()))
}

fn fail(message: &str) -> ! {
    app::log(message);
    message_box(None, message, MB_OK);
    std::process::exit(2)
}

fn create_window(id: &str) -> Result<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default().into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassW(&class);
        // 用普通的隐藏窗口，而不是纯消息窗口，才能收到 TaskbarCreated 广播。
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            &HSTRING::from(id),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )
        .map_err(|e| format!("无法创建托盘窗口: {e}"))
    }
}

fn main() {
    guard::clear_stdio();
    init_dpi().unwrap_or_else(|e| fail(&e));
    let args: Vec<String> = std::env::args().skip(1).collect();
    if matches!(args.first().map(String::as_str), Some("-h" | "--help" | "/?")) {
        message_box(None, USAGE, MB_OK);
        return;
    }
    let usage = |e| -> ! { fail(&format!("{e}\n\n{USAGE}")) };
    let (name, location, extra) = parse_args(args).unwrap_or_else(|e| usage(e));
    let config_path = app::config_path();
    let config = Config::load(&config_path).unwrap_or_else(|e| fail(&e));
    let app = config.find(name.as_deref()).unwrap_or_else(|e| usage(e));
    let dir = location.unwrap_or_else(current_dir);
    if !dir.is_dir() {
        fail(&format!("目录不存在或无法访问: {}", dir.display()));
    }
    // 提前报告参数与 command 不匹配的问题。
    if let Err(e) = app.command_line(&dir, &extra) {
        fail(&e);
    }
    let request = Request { app: app.clone(), dir, extra };
    let id = app::instance_id(&config_path);

    // 持有到进程结束。
    let _instance = match become_tray_or_hand_over(&id, &request) {
        Ok(Some(instance)) => instance,
        Ok(None) => return,
        Err(e) => fail(&e),
    };
    let window = create_window(&id).unwrap_or_else(|e| fail(&e));
    let mut tray = Tray {
        window,
        config_path,
        config: Arc::new(config),
        last: (request.app.name.clone(), request.dir.clone()),
        requests: Requests::default(),
        updates: Arc::default(),
        status: Status::Checking,
        taskbar_created: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
    };
    tray.requests.push(request);
    tray.add_icon();
    tray.start();
    TRAY.set(Some(tray));

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    with_tray(|t| t.remove_icon());
    // 进程结束时作业对象句柄关闭，系统会终止仍在运行的应用。
    std::process::exit(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tips_never_look_like_the_vpn_icon() {
        let reason = || "astrill.exe / Astrill 已退出".to_string();
        for status in [
            Status::Checking,
            Status::CheckingUi,
            Status::Monitoring,
            Status::Finished,
            Status::Failed(reason()),
            Status::Killed(reason()),
        ] {
            assert!(!status.tip().to_lowercase().contains("astrill"));
        }
    }

    #[test]
    fn every_icon_is_embedded() {
        for icon in [Icon::App, Icon::Ok, Icon::Error] {
            assert!(!icon.handle().is_invalid(), "{icon:?}");
        }
    }

    #[test]
    fn long_text_is_truncated_safely() {
        let mut buf = [1u16; 8];
        copy_wide(&mut buf, "检查未通过应用未启动");
        assert_eq!(buf[7], 0);
        assert_eq!(String::from_utf16(&buf[..7]).unwrap(), "检查未通过应用");
        // 不把代理对截成两半。
        copy_wide(&mut buf, "abcdef😀");
        assert_eq!(String::from_utf16(&buf[..6]).unwrap(), "abcdef");
        assert_eq!(&buf[6..], [0, 0]);
    }

    #[test]
    fn request_survives_encoding() {
        for extra in [vec![], vec![""], vec!["", "a b", "\"引号\"", "--config", "😀", ""]] {
            let app =
                App { name: "名 称".into(), path: "x".into(), command: None, args: vec![], related: vec![] };
            let dir = PathBuf::from(r"C:\含 空格");
            let extra: Vec<String> = extra.into_iter().map(String::from).collect();
            let request = Request { app, dir: dir.clone(), extra: extra.clone() };
            assert_eq!(decode(&encode(&request)), Some(("名 称".into(), dir, extra)));
        }
        assert_eq!(decode(b""), None);
        assert_eq!(decode(b"only\0"), None);
        assert_eq!(decode(b"not terminated"), None);
    }

    #[test]
    fn location_is_only_recognized_after_the_name() {
        let parse = |a: &[&str]| parse_args(a.iter().map(|s| s.to_string()).collect());
        let ok = |name: &str, dir: Option<&str>, extra: &[&str]| {
            let extra = extra.iter().map(|s| s.to_string()).collect();
            Ok((Some(name.to_string()), dir.map(PathBuf::from), extra))
        };
        assert_eq!(parse(&[]), Ok((None, None, vec![])));
        assert_eq!(parse(&["a", "--location", r"C:\x y"]), ok("a", Some(r"C:\x y"), &[]));
        assert_eq!(parse(&["a", "--location", r"C:\x", "-n"]), ok("a", Some(r"C:\x"), &["-n"]));
        // 系统对 "C:\" 的解析结果。
        assert_eq!(parse(&["a", "--location", "C:\""]), ok("a", Some(r"C:\"), &[]));
        let passed = ["-n", "--location", "x"];
        assert_eq!(parse(&["a", "-n", "--location", "x"]), ok("a", None, &passed));
        assert!(parse(&["a", "--location"]).is_err());
        assert!(parse(&["a", "--location", ""]).is_err());
    }
}
