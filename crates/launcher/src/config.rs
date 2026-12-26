use std::ffi::OsString;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::Result;
use crate::ui::Filter;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// 可以启动的应用，不指定名称时用第一个。
    #[serde(rename = "app")]
    pub apps: Vec<App>,
    pub service: Service,
    pub astrill: Astrill,
}

const LOCATION: &str = "{location}";
const ARGS: &str = "{args}";

/// 展开路径中的 `%变量名%`，变量不存在时报错。`%%` 和不成对的 `%` 原样保留。
fn expand_vars(path: &Path, lookup: impl Fn(&str) -> Option<OsString>) -> Result<PathBuf> {
    let text = path.to_string_lossy();
    let mut out = OsString::new();
    let mut rest = text.as_ref();
    while let Some(start) = rest.find('%') {
        out.push(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(0) => {
                out.push("%%");
                rest = &after[1..];
            }
            Some(end) => {
                let name = &after[..end];
                let value = lookup(name).ok_or_else(|| format!("环境变量 {name} 不存在"))?;
                out.push(value);
                rest = &after[end + 1..];
            }
            None => {
                out.push(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push(rest);
    Ok(out.into())
}

/// 转义 PowerShell 单引号字符串的内容。PowerShell 把弯引号也当作单引号，
/// 不转义的话，目录名中的引号之后的内容会被当成命令执行。
fn escape_quotes(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if matches!(c, '\'' | '\u{2018}'..='\u{201b}') {
            out.push(c);
        }
        out.push(c);
    }
    out
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct App {
    /// 在命令行和托盘菜单中使用的名称，不区分大小写。
    pub name: String,
    /// 防火墙规则和“是否已在运行”的检查都以它为准。
    pub path: PathBuf,
    /// 用来启动应用的 PowerShell 命令，可包含 `'{location}'` 和 `{args}`；不写时直接启动 `path`。
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    /// 应用会启动的其他联网程序，同样需要防火墙规则。
    #[serde(default)]
    pub related: Vec<PathBuf>,
}

impl App {
    fn is_named(&self, name: &str) -> bool {
        self.name.to_lowercase() == name.to_lowercase()
    }

    /// 填入 `command` 中的占位符，返回 (程序, 其余命令行)；没有 `command` 时返回 None。
    pub fn command_line(&self, dir: &Path, extra: &[String]) -> Result<Option<(String, String)>> {
        let Some(template) = &self.command else { return Ok(None) };
        let args: Vec<_> = self.args.iter().chain(extra).collect();
        if !args.is_empty() && !template.contains(ARGS) {
            return Err(format!("{}: 使用参数时，command 中需要写 {ARGS}", self.name));
        }
        // 目录名不可能包含双引号；参数中的双引号会破坏 -Command "…" 的外层引号。
        if args.iter().any(|arg| arg.contains('"')) {
            return Err(format!("{}: 使用 command 时，参数不能包含双引号", self.name));
        }
        let dir = escape_quotes(&dir.to_string_lossy());
        let args: Vec<_> = args.iter().map(|arg| format!("'{}'", escape_quotes(arg))).collect();
        let args = args.join(" ");

        // 只扫描一遍模板，填入的内容即使含有占位符字样也不会再被替换。
        let mut line = String::new();
        let mut rest = template.trim();
        while let Some(at) = rest.find('{') {
            line.push_str(&rest[..at]);
            rest = &rest[at..];
            let (value, len) = if rest.starts_with(LOCATION) {
                (dir.as_str(), LOCATION.len())
            } else if rest.starts_with(ARGS) {
                (args.as_str(), ARGS.len())
            } else {
                ("{", 1)
            };
            line.push_str(value);
            rest = &rest[len..];
        }
        line.push_str(rest);

        let (program, rest) = match line.strip_prefix('"') {
            Some(quoted) => quoted.split_once('"').unwrap_or((quoted, "")),
            None => line.split_once(char::is_whitespace).unwrap_or((&line, "")),
        };
        Ok(Some((program.into(), rest.trim_start().into())))
    }

    /// 需要防火墙规则的全部程序。
    pub fn programs(&self) -> impl Iterator<Item = &Path> {
        std::iter::once(&self.path).chain(&self.related).map(PathBuf::as_path)
    }
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Service {
    pub name: String,
    /// 经过代理后对外暴露的 IP。
    pub proxy_ip: Ipv4Addr,
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Astrill {
    pub path: PathBuf,
    /// 菜单点击位置只对已适配的版本有效。
    pub version: String,
    /// VPN 网卡名称。
    pub adapter: String,
    /// StealthVPN 连接期间运行的进程。
    pub stealth_process: String,
    pub application_filter: String,
    pub site_filter: String,
}

impl Config {
    /// 按名称查找应用；不指定名称时返回第一个。
    pub fn find(&self, name: Option<&str>) -> Result<&App> {
        let Some(name) = name else { return Ok(&self.apps[0]) };
        self.apps.iter().find(|app| app.is_named(name)).ok_or_else(|| {
            let names: Vec<_> = self.apps.iter().map(|app| app.name.as_str()).collect();
            format!("没有名为 {name:?} 的应用，可用: {}", names.join("、"))
        })
    }

    /// 检查要求是否相同。相同才能共用正在进行的监控，应用列表可以不同。
    pub fn same_checks(&self, other: &Self) -> bool {
        self.service == other.service && self.astrill == other.astrill
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("无法读取配置文件 {}: {e}", path.display()))?;
        Self::parse(&text).map_err(|e| format!("配置文件 {} 有误: {e}", path.display()))
    }

    fn parse(text: &str) -> Result<Self> {
        let mut config: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        let expand = |path: &mut PathBuf, field: &str| {
            *path = expand_vars(path, |name| std::env::var_os(name))
                .map_err(|e| format!("{field}: {e}"))?;
            Ok::<_, String>(())
        };
        expand(&mut config.astrill.path, "astrill.path")?;
        for app in &mut config.apps {
            let name = app.name.clone();
            expand(&mut app.path, &format!("{name}: path"))?;
            for path in &mut app.related {
                expand(path, &format!("{name}: related"))?;
            }
        }
        if config.apps.is_empty() {
            return Err("至少需要一个 [[app]]".into());
        }
        for (i, app) in config.apps.iter().enumerate() {
            if app.name.trim().is_empty() {
                return Err(format!("第 {} 个应用的 name 为空", i + 1));
            }
            if config.apps[..i].iter().any(|other| other.is_named(&app.name)) {
                return Err(format!("应用名称重复: {}", app.name));
            }
            if let Some(command) = &app.command {
                if command.trim().trim_matches('"').is_empty() {
                    return Err(format!("{}: command 为空", app.name));
                }
                // 只有在单引号内，目录名的转义才有效。
                let quoted = format!("'{LOCATION}'");
                if command.matches(LOCATION).count() != command.matches(&quoted).count() {
                    return Err(format!("{}: {LOCATION} 需要放在单引号内: {quoted}", app.name));
                }
                // 提前发现 args 与 command 不匹配的问题。
                app.command_line(Path::new(""), &[])?;
            }
            if let Some(path) = app.programs().find(|p| !p.is_absolute()) {
                return Err(format!("{}: 请使用完整路径: {}", app.name, path.display()));
            }
        }
        for (filter, value) in [
            (Filter::Application, &config.astrill.application_filter),
            (Filter::Site, &config.astrill.site_filter),
        ] {
            if !filter.options().contains(&value.as_str()) {
                return Err(format!(
                    "{} 的值 {value:?} 无效，可选: {}",
                    filter.title(),
                    filter.options().join(" / ")
                ));
            }
        }
        Ok(config)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// 不使用 launcher.toml：它会随要启动的应用而改动。
    pub(crate) const SAMPLE: &str = r#"
[[app]]
name = "One"
path = 'C:\App\app.exe'
args = []
related = ['C:\App\GUP.exe']

[[app]]
name = "two"
path = 'C:\App\two.exe'

[service]
name = "ProxiFyreService"
proxy_ip = "203.0.113.10"

[astrill]
path = 'C:\Astrill\astrill.exe'
version = "3.10.0.3073"
adapter = "Astrill VPN"
stealth_process = "asovpnc.exe"
application_filter = "Tunnel all apps"
site_filter = "Tunnel all sites"
"#;

    #[test]
    fn sample_config_is_valid() {
        let c = Config::parse(SAMPLE).unwrap();
        assert_eq!(c.service.name, "ProxiFyreService");
        assert_eq!(c.service.proxy_ip, Ipv4Addr::new(203, 0, 113, 10));
        assert_eq!(c.astrill.application_filter, "Tunnel all apps");
    }

    fn changed(old: &str, new: &str) -> Result<Config> {
        assert!(SAMPLE.contains(old), "{old}");
        Config::parse(&SAMPLE.replace(old, new))
    }

    #[test]
    fn finds_app_by_name_or_first() {
        let c = Config::parse(SAMPLE).unwrap();
        assert_eq!(c.find(None).unwrap().name, "One");
        assert_eq!(c.find(Some("ONE")).unwrap().name, "One");
        assert_eq!(c.find(Some("Two")).unwrap().name, "two");
        let error = c.find(Some("three")).unwrap_err();
        assert!(error.contains("One、two"), "{error}");
    }

    fn with_command(command: &str, args: &str) -> Result<Config> {
        changed("args = []", &format!("args = {args}\ncommand = '''{command}'''"))
    }

    #[test]
    fn fills_command_placeholders() {
        let line = |command: &str, dir: &str, extra: &[&str]| {
            let extra: Vec<_> = extra.iter().map(|s| s.to_string()).collect();
            let config = with_command(command, "[]").unwrap();
            config.apps[0].command_line(Path::new(dir), &extra)
        };
        let ok = |program: &str, rest: &str| Ok(Some((program.to_string(), rest.to_string())));

        let ps = r#"powershell.exe -Command "Set-Location -LiteralPath '{location}'; app {args}""#;
        assert_eq!(
            line(ps, r"C:\it's ‘x’ {args}", &["a b", "it's"]),
            ok(
                "powershell.exe",
                r#"-Command "Set-Location -LiteralPath 'C:\it''s ‘‘x’’ {args}'; app 'a b' 'it''s'""#
            )
        );
        assert!(line(ps, "C:", &["a\"b"]).is_err());
        // 没有 {args} 时不能悄悄丢掉参数。
        let no_args = r#""C:\Program Files\pwsh.exe" -Command "& { app }""#;
        assert_eq!(line(no_args, "C:", &[]), ok(r"C:\Program Files\pwsh.exe", r#"-Command "& { app }""#));
        assert!(line(no_args, "C:", &["x"]).is_err());
        assert_eq!(line("app.exe", "C:", &[]), ok("app.exe", ""));

        let plain = Config::parse(SAMPLE).unwrap();
        assert_eq!(plain.apps[0].command_line(Path::new("C:"), &["x".into()]), Ok(None));
    }

    #[test]
    fn rejects_bad_commands() {
        assert!(with_command(" ", "[]").is_err());
        assert!(with_command("ps -Command cd {location}", "[]").is_err());
        assert!(with_command("ps -Command app", "['x']").is_err());
        assert!(with_command("ps -Command app {args}", "['x']").is_ok());
    }

    #[test]
    fn expands_environment_variables() {
        let lookup = |name: &str| (name == "HOME").then(|| OsString::from(r"C:\Users\张 三"));
        let expand = |path: &str| expand_vars(Path::new(path), lookup);
        assert_eq!(expand(r"%HOME%\a.exe"), Ok(r"C:\Users\张 三\a.exe".into()));
        assert_eq!(expand(r"C:\100%%\a%.exe"), Ok(r"C:\100%%\a%.exe".into()));
        assert_eq!(expand(r"C:\plain.exe"), Ok(r"C:\plain.exe".into()));
        assert!(expand(r"%NOPE%\a.exe").unwrap_err().contains("NOPE"));

        // 实际读取配置时使用系统的环境变量，名称不区分大小写。
        let windir = std::env::var_os("windir").unwrap();
        let c = changed(r"C:\App\GUP.exe", r"%WinDir%\GUP.exe").unwrap();
        assert_eq!(c.apps[0].related[0], Path::new(&windir).join("GUP.exe"));
        let error = changed(r"C:\App\two.exe", r"%NoSuchVarForTest%\two.exe").unwrap_err();
        assert!(error.contains("two: path") && error.contains("NoSuchVarForTest"), "{error}");
        // command 和 args 不展开。
        let c = with_command("app %WinDir% {args}", "['%WinDir%']").unwrap();
        assert_eq!(c.apps[0].command.as_deref(), Some("app %WinDir% {args}"));
        assert_eq!(c.apps[0].args, ["%WinDir%"]);
    }

    #[test]
    fn rejects_bad_app_lists() {
        assert!(changed("\"two\"", "\"ONE\"").is_err());
        assert!(changed("\"two\"", "\" \"").is_err());
        assert!(changed(r"C:\App\two.exe", "two.exe").is_err());
        assert!(Config::parse(&format!("app = []\n{}", &SAMPLE[SAMPLE.find("[service]").unwrap()..])).is_err());
    }

    #[test]
    fn only_check_settings_must_match() {
        let base = Config::parse(SAMPLE).unwrap();
        let same = |old: &str, new: &str| base.same_checks(&changed(old, new).unwrap());
        assert!(same("\"two\"", "\"other\""));
        assert!(same("GUP.exe", "Other.exe"));
        assert!(!same("\"Tunnel all sites\"", "\"Unblock sites\""));
        assert!(!same("ProxiFyreService", "Other"));
        assert!(!same("203.0.113.10", "203.0.113.11"));
    }

    #[test]
    fn requires_valid_proxy_ip() {
        let error = changed("proxy_ip = \"203.0.113.10\"\n", "").unwrap_err();
        assert!(error.contains("proxy_ip"), "{error}");
        for bad in ["", "203.0.113", "203.0.113.10:1080", "proxy.example.com"] {
            assert!(changed("203.0.113.10", bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn rejects_unknown_filter_value_and_field() {
        assert!(Config::parse(&SAMPLE.replace("Tunnel all sites", "Tunnel all site")).is_err());
        assert!(Config::parse(&SAMPLE.replace("[service]", "[service]\ntypo = 1")).is_err());
    }
}
