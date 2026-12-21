//! 在作业对象中启动一个或多个应用，网络设定变化时立即全部终止。

use std::collections::VecDeque;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex, MutexGuard};

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Console::{
    STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle,
};
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::JobObjects::*;
use windows::Win32::System::Threading::{
    CREATE_NEW_CONSOLE, CREATE_SUSPENDED, GetCurrentProcess, HIGH_PRIORITY_CLASS, OpenProcess, OpenThread,
    PROCESS_QUERY_LIMITED_INFORMATION, ResumeThread, SetPriorityClass, THREAD_SUSPEND_RESUME,
};
use windows::core::{BOOL, PCWSTR};

use crate::config::App;
use crate::{Result, system};

/// 启动一个实例的请求。
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub app: App,
    /// 发出命令时所在的目录，参数中的相对路径以它为准。
    pub dir: PathBuf,
    /// 附加参数，接在配置的 args 之后。
    pub extra: Vec<String>,
}

/// 等待启动的请求，由界面线程放入、监控线程取出。
#[derive(Clone, Default)]
pub struct Requests(Arc<Mutex<VecDeque<Request>>>);

impl Requests {
    fn lock(&self) -> MutexGuard<'_, VecDeque<Request>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn push(&self, request: Request) {
        self.lock().push_back(request);
    }

    pub fn clear(&self) {
        self.lock().clear();
    }

    pub fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }

    /// 等待启动的应用，可能重复。
    pub fn apps(&self) -> Vec<App> {
        self.lock().iter().map(|request| request.app.clone()).collect()
    }

    /// 配置重新读取后，更新等待中的请求。
    pub fn refresh(&self, find: impl Fn(&str) -> Result<App>) -> Result<()> {
        for request in self.lock().iter_mut() {
            request.app = find(&request.app.name)?;
        }
        Ok(())
    }

    fn pop(&self) -> Option<Request> {
        self.lock().pop_front()
    }
}

/// 应用的结束方式。
#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// 所有实例及其子进程都已自行退出。
    Exited,
    /// 因网络设定变化被终止，附原因。
    Killed(String),
}

/// 作业对象。句柄关闭时（包括 Launcher 崩溃或被结束）系统会终止其中所有进程。
struct Job(HANDLE);

impl Job {
    fn new() -> Result<Self> {
        unsafe {
            let job = Self(
                CreateJobObjectW(None, PCWSTR::null())
                    .map_err(|e| format!("无法创建作业对象: {e}"))?,
            );
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            )
            .map_err(|e| format!("无法设置作业对象: {e}"))?;
            Ok(job)
        }
    }

    fn terminate(&self) -> Result<()> {
        unsafe { TerminateJobObject(self.0, 1) }.map_err(|e| format!("无法终止应用: {e}"))
    }

    fn is_empty(&self) -> bool {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        let queried = unsafe {
            QueryInformationJobObject(
                Some(self.0),
                JobObjectBasicAccountingInformation,
                (&raw mut info).cast(),
                size_of_val(&info) as u32,
                None,
            )
        };
        queried.is_ok() && info.ActiveProcesses == 0
    }

    /// 进程是否在本作业对象内；无法确认时视为不在。
    fn contains(&self, pid: u32) -> bool {
        unsafe {
            let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
                return false;
            };
            let mut inside = BOOL::default();
            let queried = IsProcessInJob(process, Some(self.0), &mut inside);
            let _ = CloseHandle(process);
            queried.is_ok() && inside.as_bool()
        }
    }

    /// 在作业对象中启动一个实例。
    fn launch(&self, request: &Request) -> Result<()> {
        let path = &request.app.path;
        // 新实例可能把工作交给已有的进程，所以已有的进程必须都在监控范围内。
        let running = system::pids_of_path(&system::processes()?, path);
        if let Some(pid) = running.into_iter().find(|pid| !self.contains(*pid)) {
            return Err(format!(
                "{} 已在运行（进程 {pid}），且不是由 Launcher 启动的，请先关闭它",
                path.display()
            ));
        }
        // 先挂起，放进作业对象后再运行，保证它启动的子进程也都在里面。
        let mut command;
        match request.app.command_line(&request.dir, &request.extra)? {
            Some((program, rest)) => {
                command = Command::new(program);
                command.raw_arg(rest);
            }
            None => {
                command = Command::new(path);
                command.args(&request.app.args).args(&request.extra);
            }
        }
        // 应用中再执行 launcher.exe 时，应使用正常的配置，而不是继承开发用的。
        command.env_remove(crate::app::CONFIG_ENV);
        let mut child = command
            .current_dir(&request.dir)
            // 命令行应用需要自己的窗口；对图形界面应用没有影响。
            .creation_flags((CREATE_SUSPENDED | CREATE_NEW_CONSOLE).0)
            .spawn()
            .map_err(|e| format!("无法启动 {}: {e}", command.get_program().display()))?;
        let started = unsafe { AssignProcessToJobObject(self.0, HANDLE(child.as_raw_handle())) }
            .map_err(|e| format!("无法把应用放入作业对象: {e}"))
            .and_then(|()| resume(child.id()));
        if started.is_err() {
            let _ = child.kill();
        }
        started
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// 恢复以挂起方式创建的进程。
fn resume(pid: u32) -> Result<()> {
    let mut resumed = false;
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0)
            .map_err(|e| format!("无法枚举线程: {e}"))?;
        let mut entry =
            THREADENTRY32 { dwSize: size_of::<THREADENTRY32>() as u32, ..Default::default() };
        let mut next = Thread32First(snapshot, &mut entry);
        while next.is_ok() {
            if entry.th32OwnerProcessID == pid
                && let Ok(thread) = OpenThread(THREAD_SUSPEND_RESUME, false, entry.th32ThreadID)
            {
                resumed |= ResumeThread(thread) != u32::MAX;
                let _ = CloseHandle(thread);
            }
            next = Thread32Next(snapshot, &mut entry);
        }
        let _ = CloseHandle(snapshot);
    }
    if resumed { Ok(()) } else { Err("无法恢复应用的主线程".into()) }
}

/// 清除本进程继承到的标准输入输出，进程启动时调用一次。
///
/// 否则从命令行执行时，命令行应用会继承这些句柄，无法在自己的新窗口中输入输出。
pub fn clear_stdio() {
    for id in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        let _ = unsafe { SetStdHandle(id, HANDLE::default()) };
    }
}

/// 监控中的进展。
#[derive(Debug, PartialEq)]
pub enum Launched {
    Started(Request),
    /// 追加实例失败，已有的实例不受影响。
    Failed(String),
}

/// 启动 `requests` 中的实例并监控到全部结束；监控期间新加入的请求会立即启动。
///
/// `poll` 每次短暂等待，网络设定变化时返回原因；`check` 在每次启动前确认应用可以启动。
pub fn run(
    requests: &Requests,
    mut poll: impl FnMut() -> Option<String>,
    check: impl Fn(&App) -> Result<()>,
    mut report: impl FnMut(Launched),
) -> Result<Outcome> {
    // 提高优先级，让系统繁忙时也能及时响应；应用不会继承它。
    let _ = unsafe { SetPriorityClass(GetCurrentProcess(), HIGH_PRIORITY_CLASS) };
    let job = Job::new()?;
    loop {
        if let Some(reason) = poll() {
            job.terminate()?;
            requests.clear();
            return Ok(Outcome::Killed(reason));
        }
        // 每次只启动一个，两次启动之间也会检查网络设定。
        if let Some(request) = requests.pop() {
            match check(&request.app).and_then(|()| job.launch(&request)) {
                Ok(()) => report(Launched::Started(request)),
                Err(e) if job.is_empty() => {
                    // 放回去，重试时仍带着原来的参数。
                    requests.lock().push_front(request);
                    return Err(e);
                }
                Err(e) => report(Launched::Failed(e)),
            }
        } else if job.is_empty() {
            return Ok(Outcome::Exited);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// 每个测试用自己的 cmd.exe 副本，避免把系统中其他 cmd 当成未受监控的实例。
    struct Fixture {
        dir: PathBuf,
        exe: PathBuf,
        requests: Requests,
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("launcher-test-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let exe = dir.join(format!("{name}.exe"));
            std::fs::copy(r"C:\Windows\System32\cmd.exe", &exe).unwrap();
            Self { dir, exe, requests: Requests::default() }
        }

        /// "/c" 来自配置，命令作为附加参数。
        fn app(&self) -> App {
            App {
                name: "test".into(),
                path: self.exe.clone(),
                command: None,
                args: vec!["/c".into()],
                related: vec![],
            }
        }

        fn push(&self, command: &str) {
            self.push_in(self.dir.clone(), command);
        }

        fn push_in(&self, dir: PathBuf, command: &str) {
            self.requests.push(Request { app: self.app(), dir, extra: vec![command.into()] });
        }

        fn running(&self) -> usize {
            system::pids_of_path(&system::processes().unwrap(), &self.exe).len()
        }

        fn run(&self, poll: impl FnMut() -> Option<String>) -> (Result<Outcome>, Vec<Launched>) {
            let mut events = Vec::new();
            let outcome = run(&self.requests, poll, |_| Ok(()), |e| events.push(e));
            (outcome, events)
        }
    }

    const WAIT: &str = "ping -n 30 127.0.0.1 >nul";

    fn tick() {
        std::thread::sleep(Duration::from_millis(20));
    }

    /// 正常情况下不应触发的超时。
    fn timeout() -> impl FnMut() -> Option<String> {
        let begin = Instant::now();
        move || {
            tick();
            (begin.elapsed() > Duration::from_secs(20)).then(|| "超时".into())
        }
    }

    #[test]
    fn normal_exit_is_reported() {
        let f = Fixture::new("normal");
        f.push("exit 0");
        let (outcome, events) = f.run(timeout());
        assert_eq!(outcome, Ok(Outcome::Exited));
        assert_eq!(events.len(), 1);
    }

    #[test]
    fn added_instances_are_all_killed_together() {
        let f = Fixture::new("many");
        f.push(WAIT);
        f.push(WAIT);
        let mut added = false;
        let (outcome, events) = f.run(|| {
            tick();
            match f.running() {
                // 监控期间再追加一个。
                2 if !added => {
                    added = true;
                    f.push(WAIT);
                    None
                }
                3 => Some("测试".into()),
                _ => None,
            }
        });
        assert_eq!(outcome, Ok(Outcome::Killed("测试".into())));
        assert_eq!(events.len(), 3);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(f.running(), 0);
    }

    #[test]
    fn continues_until_last_instance_exits() {
        let f = Fixture::new("last");
        f.push("exit 0");
        f.push("ping -n 3 127.0.0.1 >nul");
        let begin = Instant::now();
        assert_eq!(f.run(timeout()).0, Ok(Outcome::Exited));
        assert!(begin.elapsed() > Duration::from_millis(1500));
    }

    #[test]
    fn waits_for_children_after_main_process_exits() {
        let f = Fixture::new("child");
        f.push("start /b ping -n 3 127.0.0.1 >nul");
        let begin = Instant::now();
        assert_eq!(f.run(timeout()).0, Ok(Outcome::Exited));
        assert!(begin.elapsed() > Duration::from_millis(1500));
    }

    #[test]
    fn instances_outside_the_job_are_refused() {
        let f = Fixture::new("outside");
        let mut outsider = Command::new(&f.exe).args(["/c", WAIT]).spawn().unwrap();
        f.push("exit 0");
        let (outcome, events) = f.run(timeout());
        assert!(outcome.unwrap_err().contains("不是由 Launcher 启动的"));
        assert!(events.is_empty());
        outsider.kill().unwrap();
        let _ = outsider.wait();
    }

    #[test]
    fn failed_extra_instance_keeps_the_others() {
        let f = Fixture::new("extra");
        f.push("ping -n 2 127.0.0.1 >nul");
        f.push_in(r"C:\nowhere".into(), "exit 0");
        let (outcome, events) = f.run(timeout());
        assert_eq!(outcome, Ok(Outcome::Exited));
        assert!(matches!(events[..], [Launched::Started(_), Launched::Failed(_)]));
    }

    #[test]
    fn relative_paths_use_the_request_directory() {
        let f = Fixture::new("cwd");
        let sub = f.dir.join("含 空格");
        std::fs::create_dir_all(&sub).unwrap();
        f.push_in(sub.clone(), "echo ok>here.txt");
        assert_eq!(f.run(timeout()).0, Ok(Outcome::Exited));
        assert!(sub.join("here.txt").exists());
    }

    #[test]
    fn different_apps_share_one_monitor() {
        let (a, b) = (Fixture::new("app-a"), Fixture::new("app-b"));
        a.push(WAIT);
        a.requests.push(Request { app: b.app(), dir: b.dir.clone(), extra: vec![WAIT.into()] });
        let outcome = a.run(|| {
            tick();
            (a.running() == 1 && b.running() == 1).then(|| "测试".into())
        });
        assert_eq!(outcome.0, Ok(Outcome::Killed("测试".into())));
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!((a.running(), b.running()), (0, 0));
    }

    #[test]
    fn app_failing_its_check_is_not_started() {
        let (a, b) = (Fixture::new("check-a"), Fixture::new("check-b"));
        a.push("ping -n 2 127.0.0.1 >nul");
        a.requests.push(Request { app: b.app(), dir: b.dir.clone(), extra: vec![WAIT.into()] });
        let mut events = Vec::new();
        let check = |app: &App| if app.path == b.exe { Err("没有规则".into()) } else { Ok(()) };
        let outcome = run(&a.requests, timeout(), check, |e| events.push(e));
        assert_eq!(outcome, Ok(Outcome::Exited));
        assert_eq!(events[1], Launched::Failed("没有规则".into()));
        assert_eq!(b.running(), 0);
    }

    #[test]
    fn missing_program_is_an_error() {
        let mut f = Fixture::new("missing");
        f.exe = r"C:\nowhere\none.exe".into();
        f.push("exit 0");
        assert!(f.run(|| None).0.is_err());
        assert!(!f.requests.is_empty(), "失败的请求应保留，供重试使用");
    }
}
