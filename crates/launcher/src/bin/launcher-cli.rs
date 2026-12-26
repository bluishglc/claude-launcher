//! 命令行诊断工具：只检查和观察，不启动应用。

use std::process::ExitCode;

use launcher::app::{self, Progress, Stage};
use launcher::config::{App, Config};
use launcher::ui::init_dpi;
use launcher::{Result, monitor};

const USAGE: &str = "用法: launcher-cli --check system|menu|all|watch|programs
诊断工具，不启动应用；启动应用请用 launcher.exe。
  --check system    只做后台检查（含联网查询对外 IP），不操作 Astrill 界面
          menu      打开 Astrill 菜单，把鼠标移到两个过滤器菜单项上，但不点击菜单项
          all       完整检查
          watch     持续打印服务、Astrill 和 VPN 的变化，不终止任何程序；Ctrl+C 结束
          programs  列出需要防火墙规则的程序，供 scripts\\firewall.ps1 使用
使用程序所在目录的 launcher.toml，检查其中全部应用的防火墙规则；
环境变量 CLAUDE_LAUNCHER_CONFIG 可以指定其他配置文件。
退出码: 0 正常  1 检查未通过  2 参数或配置错误";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    Check(Stage),
    Watch,
    Programs,
}

fn parse_args(mut it: impl Iterator<Item = String>) -> Result<Mode> {
    let mut mode = None;
    while let Some(flag) = it.next() {
        let value = it.next();
        match (flag.as_str(), value.as_deref()) {
            ("--check", Some("system")) => mode = Some(Mode::Check(Stage::System)),
            ("--check", Some("menu")) => mode = Some(Mode::Check(Stage::Menu)),
            ("--check", Some("all")) => mode = Some(Mode::Check(Stage::All)),
            ("--check", Some("watch")) => mode = Some(Mode::Watch),
            ("--check", Some("programs")) => mode = Some(Mode::Programs),
            _ => return Err(format!("参数无效: {flag} {}", value.unwrap_or_default())),
        }
    }
    mode.ok_or("缺少 --check".into())
}

fn run(config: &Config, mode: Mode) -> Result<()> {
    let stage = match mode {
        Mode::Watch => return monitor::watch(config),
        Mode::Programs => {
            config.apps.iter().flat_map(App::programs).for_each(|p| println!("{}", p.display()));
            return Ok(());
        }
        Mode::Check(stage) => stage,
    };
    init_dpi()?;
    app::check(config, &config.apps, stage, |progress| match progress {
        Progress::Passed(name) => println!("[通过] {name}"),
        Progress::CheckingUi => println!("正在检查 Astrill 过滤器，请勿操作鼠标……"),
    })
    .map(|_| ())
}

fn main() -> ExitCode {
    if std::env::args().skip(1).any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let mode = match parse_args(std::env::args().skip(1)) {
        Ok(mode) => mode,
        Err(e) => {
            eprintln!("{e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let config = match Config::load(&app::config_path()) {
        Ok(config) => config,
        Err(e) => {
            eprintln!("[错误] {e}");
            return ExitCode::from(2);
        }
    };
    match run(&config, mode) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("[未通过] {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_modes_and_rejects_typos() {
        let parse = |a: &[&str]| parse_args(a.iter().map(|s| s.to_string()));
        assert_eq!(parse(&["--check", "system"]), Ok(Mode::Check(Stage::System)));
        assert_eq!(parse(&["--check", "watch"]), Ok(Mode::Watch));
        for bad in [&[][..], &["--check"], &["--check", "sys"], &["--chek", "all"], &["all"]] {
            assert!(parse(bad).is_err());
        }
    }
}
