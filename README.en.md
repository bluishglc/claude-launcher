[简体中文](./README.zh-CN.md)| **English**

# Claude Launcher — Keep Claude Running in a Controlled Network Environment

Claude Launcher is a launcher and watchdog for Claude Code. When you start Claude Code through it, the launcher first checks whether the VPN and proxy software are running with the expected configuration. If any check fails, Claude Code will not be started. If the VPN or proxy software is unexpectedly changed or stopped while Claude Code is running, the launcher immediately blocks Claude Code's network access and terminates the process. This helps prevent Claude Code from exposing traffic outside the required network environment.

Currently, Claude Launcher supports managing and monitoring Astrill VPN and ProxiFyre. Before launching an application, it verifies all of the following. If any item does not match, the application will not start:

- The `ProxiFyreService` service is running.
- Astrill is running, its version and configuration match the expected values, and its digital signature is valid.
- The VPN is connected in StealthVPN mode.
- The application's firewall rules are installed and valid.
- Application Filter is set to `Tunnel all apps`, and Site Filter is set to `Tunnel all sites`.

For details about how it works, known limitations, and maintenance, see [docs/design.md](docs/design.md).

## 1. Installation

Choose either of the following methods:

| Method | Suitable for | Requirements |
|:---|:---|:---|
| [Install from source](#11-install-from-source) | Users who want to modify the code or use the latest version | Rust, Visual Studio C++ Build Tools, Windows SDK |
| [Portable installation](#12-portable-installation) | Users who just want to use the application | None |

Neither method requires administrator privileges or modifies the registry. After installation, continue with [Initial Setup](#2-initial-setup).

### 1.1 Install from source

Run the following command in PowerShell from the project root:

```powershell
.\scripts\install.ps1
```

The script compiles the project and installs it to `%APPDATA%\claude-launcher`. On the first installation, it also provides a sample configuration file, `launcher.toml`. For parameters and details, see [install.ps1: Install and Update from Source](#6-installps1-install-and-update-from-source). To install to another location, use:

```powershell
.\scripts\install.ps1 -Destination "C:/your/target/dir"
```

**Update:** After pulling the latest code, exit Launcher from the system tray and run the same command again. Your existing configuration will be preserved.

### 1.2 Portable installation

**1. Download**

Download the archive from:

[claude-launcher-0.1.0.zip](https://github.com/bluishglc/claude-launcher/releases/download/v0.1.0/claude-launcher-0.1.0.zip)

The archive is named `claude-launcher-<version>.zip`. In the commands below, `*` stands for the version number.

**2. Unblock the downloaded file**

Windows marks downloaded files, so PowerShell may refuse to run scripts contained in the archive. Before extracting it, run:

```powershell
Unblock-File .\claude-launcher-*.zip
```

**3. Extract the archive**

Extract it to any directory. The examples below use `%APPDATA%\claude-launcher`; the other examples in this document use the same directory:

```powershell
Expand-Archive .\claude-launcher-*.zip $env:APPDATA\claude-launcher
```

The extracted directory contains:

```text
%APPDATA%\claude-launcher\
├─ launcher.exe
├─ launcher-cli.exe
├─ launcher.example.toml   Sample configuration
├─ README.md
├─ docs\design.md
└─ scripts\firewall.ps1
```

**4. Create the configuration file**

```powershell
cd $env:APPDATA\claude-launcher
Copy-Item .\launcher.example.toml .\launcher.toml
```

- The program is not digitally signed. The first time you run it, Windows SmartScreen may display a “Windows protected your PC” warning. Select **More info** → **Run anyway**.
- **Update:** Exit Launcher from the system tray, then replace the files with those from the new release. Do not replace `launcher.toml`.
- You can move or copy the entire directory to another location. After moving it, update any commands (such as context-menu entries) that still point to the old path.

## 2. Initial Setup

Run all commands below from the installation directory:

```powershell
cd $env:APPDATA\claude-launcher
```

**1. Edit the configuration**

Specify the applications you want to launch. See [Configuration File](#4-configuration-file-launchertoml).

```powershell
notepad .\launcher.toml
```

**2. Install the firewall rules** (in a PowerShell window **running as Administrator**)

```powershell
cd $env:APPDATA\claude-launcher
.\scripts\firewall.ps1 install
```

**3. Prepare Astrill**

Connect to StealthVPN. Pin Astrill's tray icon so that it is always visible on the taskbar. In the Astrill menu, keep **Settings** expanded and **Help** collapsed.

**4. Start the application**

```powershell
.\launcher.exe
```

When checking the filters, Launcher will operate the Astrill window automatically for a few seconds. Do not move the mouse during this time. A green check mark on the tray icon indicates that the application has started and is being monitored.

## 3. Uninstallation

1. Save your work and exit Launcher from the system tray.
2. From the installation directory, run `.\scripts\firewall.ps1 remove` in an elevated PowerShell window to remove all firewall rules.
3. Remove any registry entries you added yourself, such as context-menu entries.
4. Delete the installation directory.

## 4. Configuration File: `launcher.toml`

The program reads `launcher.toml` from the **directory containing the executable**. After installation, the default path is `%APPDATA%\claude-launcher\launcher.toml`. `launcher.example.toml` is only a sample; the program does not read it. **NOTE：change the proxy_ip to your own!**

Set the `CLAUDE_LAUNCHER_CONFIG` environment variable to use a different configuration file. Relative paths are resolved against the current directory. This variable also affects `launcher-cli.exe` and `firewall.ps1`. Applications started by Launcher do not inherit this variable.

```toml
[[app]]
name = "claude [ new ]"
path = '%USERPROFILE%\.local\bin\claude.exe'
command = '''powershell.exe -Command "Set-Location -LiteralPath '{location}'; claude.exe {args}"'''
args = []
related = []

[[app]]
name = "claude [ continue ]"
path = '%USERPROFILE%\.local\bin\claude.exe'
command = '''powershell.exe -Command "Set-Location -LiteralPath '{location}'; claude.exe {args}"'''
args = ["--continue"]
related = []

[service]
name = "ProxiFyreService"
proxy_ip = "111.111.111.111"                # change to your proxy IP

[astrill]
path = '%ProgramFiles(x86)%\Astrill\astrill.exe'
# Menu click coordinates are adapted to this version. Recheck them after upgrading Astrill.
version = "3.10.0.3073"
adapter = "Astrill VPN"
stealth_process = "asovpnc.exe"
application_filter = "Tunnel all apps"
site_filter = "Tunnel all sites"
```

Use **single quotes** for Windows paths so that backslashes do not need to be escaped.

### 4.1 Environment variables

In `path`, `related`, and `astrill.path`, you can use `%variable_name%`. Variables are expanded when the configuration is read, and names are case-insensitive:

```toml
path = '%USERPROFILE%\Tools\example.exe'
related = ['%LOCALAPPDATA%\Example\updater.exe']
```

For example:

```toml
[astrill]
path = '%ProgramFiles(x86)%\Astrill\astrill.exe'
```

- If a variable does not exist, a configuration error is reported and identifies the missing variable.
- `%%` and unmatched `%` characters are preserved as-is.
- Firewall rules use the fully expanded paths. If you change a variable's value, run `firewall.ps1 install` again.
- Other fields are not expanded. `args` is passed to the application as-is. `command` is executed by PowerShell, so use syntax such as `$env:USERPROFILE` there.

### 4.2 `[[app]]`

| Field | Required | Description |
|:---|:---|:---|
| `name` | Yes | Name used on the command line and in the tray menu. It is case-insensitive and must be unique. |
| `path` | Yes | Full path to the executable that actually makes network connections. It is used for firewall rules and for checking whether the application is already running. If `command` is omitted, this path is also used to start the application. |
| `command` | No | PowerShell command used to start the application. See [Launch Through PowerShell](#43-launch-through-powershell). |
| `args` | No | Arguments passed on every launch. Each argument must be a string. |
| `related` | No | Full paths to other network-enabled programs that the application may start, such as updaters. These programs also need firewall rules. |

If no application name is specified, the **first** application in the configuration is launched.

### 4.3 Launch Through PowerShell

If `command` is specified, Launcher executes that command instead of directly starting `path`:

```toml
[[app]]
name = "example"
path = 'C:\Tools\example.exe'
command = '''powershell.exe -Command "Set-Location -LiteralPath '{location}'; example.exe {args}"'''
```

| Placeholder | Replaced with |
|:---|:---|
| `'{location}'` | The directory specified by `--location`, or the current directory if it is not specified. It must be enclosed in single quotes. Quotes in the directory name are escaped automatically. |
| `{args}` | The configured `args` plus additional command-line arguments. Each argument is automatically enclosed in single quotes. Do not add quotes around the placeholder yourself. |

- Enclose the entire command in three single quotes (three apostrophes). Quotes and backslashes inside it do not need to be escaped.
- If you want to use `args` or additional arguments, `command` must contain `{args}`; otherwise, an error is reported. Arguments must not contain double quotes.
- `path` must still contain the full path to `example.exe`. **Do not set it to `powershell.exe`**. Otherwise, the firewall rules would restrict all PowerShell processes on the computer, and Launcher could not start if any other PowerShell process were running.
- The window closes when `example.exe` exits. To keep the window open, add `-NoExit`. In that case, Launcher continues monitoring until the window is closed.
- Other programs launched from this window are also terminated when the application is terminated, but they are not protected by firewall rules. Add them to `related` if necessary.

### 4.4 `[service]` and `[astrill]`

| Field | Description |
|:---|:---|
| `service.name` | Name of the Windows service that must be running. |
| `astrill.path` | Full path to the Astrill executable. |
| `astrill.version` | The version this launcher has been adapted to. After upgrading Astrill, you must [recheck the menu click positions](docs/design.md#astrill-升级后); changing only the version number is not sufficient. |
| `astrill.adapter` | Name of the VPN network adapter. |
| `astrill.stealth_process` | Process that runs while StealthVPN is connected; used to identify the VPN mode. |
| `astrill.application_filter` | Required Application Filter value. It must exactly match the text displayed in the UI. |
| `astrill.site_filter` | Required Site Filter value. It must exactly match the text displayed in the UI. |

### 4.5 Public IP Check

Before starting an app, Launcher contacts a public IP lookup service over HTTPS to confirm that the IP it sees is `proxy_ip`. It uses `api.ipify.org`, `checkip.amazonaws.com`, and `ipv4.icanhazip.com` in that order, moving on to the next only when the previous one is unreachable. If none of them can be reached, the check fails.

- `proxy_ip` is the IP that websites see. It is not necessarily the same as the proxy server address configured in ProxiFyre, so use the exit IP given by your proxy provider.
- ProxiFyre decides whether to use the proxy on a per-program basis, and the lookup is made by Launcher itself. ProxiFyre must therefore **proxy `launcher.exe`, `launcher-cli.exe`, and the apps you want to start**. When `appNames` is `[""]`, all programs are proxied and no extra setup is needed.
- The lookup runs only during a full check, not while apps are being monitored.

### 4.6 When Changes Take Effect

| Change | When it takes effect |
|:---|:---|
| Add or remove an application, or change its `command` or `args` | The next command execution or tray-menu opening. Launcher does not need to be restarted. |
| Add an application, or change `path` or `related` | The same as above, but run `firewall.ps1 install` first. |
| `[service]` or `[astrill]` | New instances are rejected while monitoring. Exit Launcher from the tray and start it again. |

## 5. `launcher.exe`: Launch Applications

```text
launcher.exe [application name [--location directory] [additional arguments…]]
launcher.exe --help
```

| Argument | Description |
|:---|:---|
| `application name` | The `name` specified in the configuration. If omitted, the first application is launched. |
| `--location directory` | Working directory for the application. Defaults to the directory from which the command is executed. It is recognized only when it appears **immediately after the application name**; elsewhere it is passed to the application unchanged. |
| `additional arguments` | All remaining arguments are appended to the configured `args`. They apply only to this launch. |
| `-h`, `--help`, `/?` | Display usage information in a dialog. |

You must specify the application name when using `--location` or additional arguments. Enclose the name in quotes if it contains spaces. Relative paths in arguments are resolved by the application against its working directory.

### 5.1 Examples

```powershell
# Launch the first application in the configuration
.\launcher.exe

# Launch by name
.\launcher.exe notepad

# Open a file
.\launcher.exe notepad C:\docs\a.txt

# Quote paths containing spaces; multiple arguments are supported
.\launcher.exe notepad "C:\my docs\a.txt" -n20
```

### 5.2 Add Command-Line Applications to the Context Menu

Command-line applications open in a new console window. Set `path` to the **full path** of the executable. You can find it with `(Get-Command example.exe).Source`. Add [`command`](#43-launch-through-powershell) only if the application needs to be launched through PowerShell:

```toml
[[app]]
name = "example"
path = 'C:\Tools\example.exe'
```

The command to put in the registry is:

```text
"C:\Users\<username>\AppData\Roaming\claude-launcher\launcher.exe" "example" --location "%V"
```

Do not use `%APPDATA%` directly in the registry command; use the fully expanded path. The following PowerShell commands insert the path automatically and add context-menu entries for the current user. One entry appears when you right-click the blank area in a folder, and the other when you right-click a folder. Administrator privileges are not required.

```powershell
$command = "`"$env:APPDATA\claude-launcher\launcher.exe`" `"example`" --location `"%V`""
foreach ($key in 'Directory\Background', 'Directory') {
    $item = "HKCU:\Software\Classes\$key\shell\Example"
    New-Item "$item\command" -Force -Value $command | Out-Null
    Set-Item $item -Value 'Open Example here'
}
```

### 5.3 Multiple Invocations

Each command invocation starts an application instance. All applications share one tray icon:

| Current state | Behavior |
|:---|:---|
| No Launcher instance is running | Perform all checks, then start the application. |
| Checks are in progress | Queue the request; start it along with the others after the checks pass. |
| Monitoring is active | Check only the application's firewall rules, then start it immediately without interacting with the Astrill UI. |
| Checks failed, or an application was terminated | Perform all checks again before starting the application. |

- Whether multiple instances can run depends on the application. For example, add `-multiInst` to `args` for Notepad++; otherwise, a new instance may pass the file to an existing window.
- If the application is already running but was not started by Launcher, Launcher refuses to start another instance. Close the existing application first.

### 5.4 Tray Icon

| Icon | Status |
|:---|:---|
| No badge | Checks are in progress. |
| Green check mark | Monitoring is active and the application is running normally. |
| Red cross | Checks failed, network settings changed, or the application was terminated. |

Click or right-click the icon to open the menu:

| Menu item | Action |
|:---|:---|
| Recheck and launch xxx | Retry the last unsuccessful launch or the most recently launched application. Available only when the icon shows a red cross. |
| Launch xxx | Start one instance of the selected application. |
| Open log | Open `launcher.log` in the directory containing the executable. You can also open it by clicking the notification. |
| Exit | Exit Launcher. **All applications being monitored are also closed.** Launcher asks for confirmation first. |

Launcher exits automatically after all applications have closed normally.

### 5.5 When Network Settings Change

If ProxiFyre stops, Astrill exits, the VPN disconnects, or the VPN reconnects (for example, when switching servers or changing filters), all applications are **terminated immediately**. Unsaved work will be lost. Save your work before changing VPN settings.

### 5.6 Exit

The command returns immediately; it does not wait for the application to exit. Check the notification, tray icon, or log for the result.

| Exit code | Meaning |
|:---|:---|
| 0 | The request was handed to a running Launcher instance, or Launcher exited normally. |
| 2 | The application name or configuration is invalid, or the request could not be handed off. A dialog also explains the error. |

## 6. `install.ps1`: Install and Update from Source

```text
.\scripts\install.ps1 [-Destination directory]
```

| Parameter | Default | Description |
|:---|:---|:---|
| `-Destination` | `%APPDATA%\claude-launcher` | Full path to the installation directory. |

This script is not needed for the portable version. Run it from the project root. Administrator privileges are not required, except when installing to a protected directory such as `C:\Program Files`. The script compiles the project first, then copies these files:

```text
%APPDATA%\claude-launcher\
├─ launcher.exe
├─ launcher-cli.exe
├─ launcher.toml          Configuration; preserved if it already exists
└─ scripts\firewall.ps1
```

```powershell
# Install, or update to the latest source
.\scripts\install.ps1

# Install to another directory
.\scripts\install.ps1 -Destination D:\Tools\claude-launcher
```

- **Before updating**, save your work and exit Launcher from the system tray. If Launcher is still running, the script reports an error and will not forcibly terminate it.
- Firewall rules are associated only with application paths. Reinstalling Launcher does not affect existing rules.
- Do not run the Launcher from both the installation directory and `target\release` at the same time. These instances do not know about each other and may both interact with Astrill.
- For uninstallation, see [Uninstallation](#3-uninstallation).

### 6.1 Build a Portable Package

```powershell
.\scripts\package.ps1
```

After compilation, the script creates `dist\claude-launcher-<version>.zip`. Its contents are described in [Portable Installation](#12-portable-installation). The version number comes from `Cargo.toml`. An existing archive with the same name is overwritten.

## 7. `firewall.ps1`: Manage Firewall Rules

The rules prevent specified applications from using any network path outside the VPN. They provide a second layer of protection in addition to monitoring. An application without firewall rules cannot pass the checks.

```text
.\scripts\firewall.ps1 install [-Program path[,path…]]
.\scripts\firewall.ps1 remove  [-Program path[,path…]]
.\scripts\firewall.ps1 status
.\scripts\firewall.ps1 probe
```

| Operation | Administrator required | Description |
|:---|:---|:---|
| `install` | Yes | Create or update rules. Without `-Program`, processes the `path` and `related` entries of all configured applications. Existing rules for other programs are not affected. |
| `remove` | Yes | Remove rules. **Without `-Program`, removes all rules created by this project.** |
| `status` | No | List the rules created by this project. |
| `probe` | No | Tests connectivity once with a restricted test program and once with ordinary `curl` to verify that the rules work. Run `install` first. |

| Parameter | Description |
|:---|:---|
| `-Program` | Full path to one or more executables, separated by commas. Used only with `install` and `remove`. |

When `-Program` is omitted, the script reads the configuration through `launcher-cli.exe`: when run from the installation directory, it uses the configuration there; when run from the project directory, it uses the configuration under `target\release`. Use the script in the installation directory.

### 7.1 Examples

```powershell
# Install rules for all configured applications
# (run this after adding an application or changing a path)
.\scripts\firewall.ps1 install

# Install rules for one specified program
.\scripts\firewall.ps1 install -Program 'C:\Lib\HeidiSQL\heidisql.exe'

# Specify multiple programs
.\scripts\firewall.ps1 install -Program 'C:\Lib\Notepad++\notepad++.exe','C:\Lib\Notepad++\updater\GUP.exe'

# Show the rules
.\scripts\firewall.ps1 status

# Remove rules for one program
.\scripts\firewall.ps1 remove -Program 'C:\Lib\HeidiSQL\heidisql.exe'

# Remove all rules
.\scripts\firewall.ps1 remove
```

Removing an application from the configuration does not automatically remove its firewall rules. Use `remove -Program` to clean them up.

### 7.2 Verify the Rules with `probe`

Run the probe both while the VPN is connected and while it is disconnected:

| VPN state | Restricted program | Ordinary `curl` |
|:---|:---|:---|
| Connected | Can connect | Can connect |
| Disconnected | **Cannot connect** | Can connect (if the computer has direct Internet access) |

Disconnecting the VPN terminates applications currently being monitored. Save your work and close those applications before testing.

### 7.3 Effects of the Rules

The rules **remain in effect** regardless of whether Launcher is running. If you start a protected application without using Launcher, it can still use only the VPN and cannot access the local network. The loopback address (`127.0.0.1`) is not restricted.

## 8. `launcher-cli.exe`: Diagnostics

This tool only checks and observes system state. It does not start or terminate applications. It reads the same `launcher.toml` and checks the firewall rules for **all** applications configured in it.

```text
launcher-cli.exe --check system|menu|all|watch|programs
launcher-cli.exe --help
```

| Value of `--check` | Action | Interacts with Astrill UI |
|:---|:---|:---|
| `system` | Checks the service, Astrill, VPN, and firewall rules. | No |
| `menu` | Opens the Astrill menu and moves the mouse over the two filter menu items in sequence, pausing for a few seconds at each so you can verify their positions. It does not click either item. | Yes |
| `all` | Performs the full check, equivalent to the check performed before `launcher.exe` starts an application. | Yes |
| `watch` | Continuously displays changes to the service, Astrill, and VPN, and saves them to `watch-<timestamp>.log` in the current directory. Press Ctrl+C to stop. | No |
| `programs` | Lists the programs that need firewall rules. Used by `firewall.ps1`. | No |

### 8.1 Examples

```powershell
# Quickly identify which check is failing
.\launcher-cli.exe --check system

# Perform the full check and inspect the exit code
.\launcher-cli.exe --check all
$LASTEXITCODE

# Observe what happens when switching VPN servers
.\launcher-cli.exe --check watch
```

| Exit code | Meaning |
|:---|:---|
| 0 | Checks passed. |
| 1 | A check failed. |
| 2 | Invalid arguments or configuration. |

## 9. Additional Tools

These two tools only read information. They are intended for troubleshooting or adapting the launcher to a newer version of Astrill, and are not needed for everyday use. They are not installed in the installation directory; run them from the **project root**.

### 9.1 `vpn-snapshot.ps1`: Capture Network State

```text
.\scripts\vpn-snapshot.ps1 [-Label] <label>
```

Records Astrill-related processes, network adapters, routes, and registry state, then saves the results to `snapshot-<label>.txt` in the current directory. An existing file with the same name is overwritten. The label may contain only letters, numbers, underscores, and hyphens.

```powershell
# Compare the state before and after connecting
.\scripts\vpn-snapshot.ps1 off
.\scripts\vpn-snapshot.ps1 on
Compare-Object (Get-Content .\snapshot-off.txt) (Get-Content .\snapshot-on.txt)
```

### 9.2 `uia-dump.exe`: Export Window Controls

```text
uia-dump.exe [--process process-name] [--delay seconds] [--out file]
```

| Parameter | Default | Description |
|:---|:---|:---|
| `--process` | `astrill.exe` | Target process name. |
| `--delay` | `5` | Number of seconds to wait before reading. This gives you time to switch to the target window and expand its menus. |
| `--out` | `uia-dump-<timestamp>.txt` in the current directory | Output file. |

```powershell
.\target\release\uia-dump.exe --delay 10 --out .\app-filter.txt
```

Email addresses in the exported output are automatically hidden. However, the output may still contain other personal information, so review it before sharing.

## 10. Troubleshooting

First, check `launcher.log` in the installation directory, or run `launcher-cli.exe --check system` to identify which check failed.

| Message | What to do |
|:---|:---|
| `Firewall rules do not exist or have been modified` | Run `.\scripts\firewall.ps1 install` in an elevated PowerShell window. |
| `Windows Firewall is disabled; rules will not take effect` | Turn on the firewall in Windows Security. |
| `Astrill icon not found on the taskbar` | Drag the Astrill icon out of the `^` hidden-icons menu and pin it on the taskbar. |
| `Menu dimensions do not match the adapted layout` | In the Astrill menu, expand **Settings** and collapse **Help**. |
| Astrill version mismatch | See [After Upgrading Astrill](docs/design.md#astrill-升级后). |
| `Network settings changed during checks` | Wait until the VPN connection is stable, then run the check again from the tray menu. |
| `Already running, but not started by Launcher` | Close the application, then start it through Launcher. |
| `Directory does not exist or cannot be accessed` | Check the directory specified by `--location`. Virtual folders such as “This PC” do not correspond to real directories and cannot be used. |
| `No application named "xxx"` | Check the name. The error message lists the available names. |
| `[service] or [astrill] has been modified` | Exit Launcher from the system tray and start it again. |
| Compilation fails with `Access is denied (os error 5)` | The Launcher in `target\release` is still running and has locked the executable. Exit it from the system tray, then compile again. |
| PowerShell refuses to run scripts | Run `Set-ExecutionPolicy -Scope Process RemoteSigned` first. This affects only the current PowerShell window. |
