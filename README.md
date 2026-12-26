**简体中文** | [English](./README.en.md) 

# Claude Launcher —— 一个确保 Claude 始终运行在设定网络环境中的工具

![](docs/cover.png)

Claude Launcher 是一个 Claude Code 的启动器 + 守护进程，通过它启动 Claude Code 时，它会先检查 VPS/VPN 和代理软件是否已按预定的配置启动，如果没有，则不会启动 Claude Code；如果在使用 Claude Code 的过程中意外改动或终止了 VPS/VPN 或代理软件，它会立即阻断 Claude Code 的网路连接并终止程序，从而保护 Claude Code 不会限制的网络环境之外暴露。

目前，支持对 Astrill VPN 和 ProxiFyre 的管理与监控，在启动前，它会确认以下各项，有任何一项不符合就不启动 Claude Code：

- 服务 `ProxiFyreService` 正在运行
- Astrill 正在运行，版本与配置一致，数字签名有效
- VPN 已连接，模式为 StealthVPN
- 应用的防火墙规则已安装且有效
- Application Filter 为 `Tunnel all apps`，Site Filter 为 `Tunnel all sites`

工作原理、已知限制和维护方法见 [docs/design.md](docs/design.md)。

## 1. 安装

有两种方式，任选其一：

| 方式 | 适合 | 需要 |
|:---|:---|:---|
| [从源码安装](#从源码安装) | 需要修改代码，或想用最新版本 | Rust、Visual Studio C++ 生成工具、Windows SDK |
| [便携版安装](#便携版安装) | 只想使用 | 无 |

两种方式都不需要管理员权限，也不写注册表。安装后请继续完成[首次配置](#首次配置)。

### 1.1 从源码安装

在项目根目录的 PowerShell 中执行：

```powershell
.\scripts\install.ps1
```

脚本会编译并安装到 `%APPDATA%\claude-launcher`。首次安装时会附带一份示例配置 `launcher.toml`。参数和详细说明见 [install.ps1](#installps1从源码安装与更新)。如果需要安装到其他位置，使用：

```powershell
.\scripts\install.ps1 -Destination "C:/your/target/dir"
```

**更新**：拉取新代码后，从托盘退出 Launcher，再执行一次同样的命令。已有的配置会保留。

### 1.2 便携版安装

**1. 下载**：下载地址：[https://github.com/bluishglc/claude-launcher/releases/download/v0.1.0/claude-launcher-0.1.0.zip](https://github.com/bluishglc/claude-launcher/releases/download/v0.1.0/claude-launcher-0.1.0.zip)

压缩包名为 `claude-launcher-<版本>.zip`，以下命令用 `*` 代替版本号。

**2. 解除下载标记**：Windows 会给下载的文件加上标记，PowerShell 因此拒绝运行其中的脚本。解压**前**先对压缩包执行：

```powershell
Unblock-File .\claude-launcher-*.zip
```

**3. 解压**：解压到任意目录。以下以 `%APPDATA%\claude-launcher` 为例，本文其他示例也使用这个目录：

```powershell
Expand-Archive .\claude-launcher-*.zip $env:APPDATA\claude-launcher
```

解压后的内容：

```text
%APPDATA%\claude-launcher\
├─ launcher.exe
├─ launcher-cli.exe
├─ launcher.example.toml   示例配置
├─ README.md
├─ docs\design.md
└─ scripts\firewall.ps1
```

**4. 创建配置**：

```powershell
cd $env:APPDATA\claude-launcher
Copy-Item .\launcher.example.toml .\launcher.toml
```

- 程序没有数字签名，首次运行时 Windows SmartScreen 可能提示“已保护你的电脑”，点“更多信息”→“仍要运行”。
- **更新**：从托盘退出 Launcher，用新版本的文件覆盖除 `launcher.toml` 以外的文件。
- 整个目录可以移动或复制到其他位置；移动后需要更新右键菜单等指向旧路径的命令。

## 2. 首次配置

以下命令都在安装目录中执行：

```powershell
cd $env:APPDATA\claude-launcher
```

**1. 修改配置**：设置要启动的应用，见[配置文件](#配置文件-launchertoml)。

```powershell
notepad .\launcher.toml
```

**2. 安装防火墙规则**（在**以管理员身份运行**的 PowerShell 中）

```powershell
cd $env:APPDATA\claude-launcher
.\scripts\firewall.ps1 install
```

**3. 准备 Astrill**：连接 StealthVPN，把它的托盘图标固定显示在任务栏上，菜单中 Settings 保持展开、Help 保持收起。

**4. 启动应用**

```powershell
.\launcher.exe
```

检查过滤器时会自动操作 Astrill 窗口几秒，期间请勿移动鼠标。托盘图标出现绿色勾表示应用已启动并在监控中。

## 3. 卸载

1. 保存应用内容，从托盘退出 Launcher。
2. 在安装目录中，以管理员身份运行 `.\scripts\firewall.ps1 remove`，删除全部防火墙规则。
3. 删除右键菜单等自己添加的注册表项。
4. 删除安装目录。

## 4. 配置文件 launcher.toml

程序读取 **exe 所在目录**的 `launcher.toml`，安装后即 `%APPDATA%\claude-launcher\launcher.toml`。`launcher.example.toml` 只是示例，程序不会读取它。**注意：务必将 proxy_ip 改为你自己的 IP**

设置环境变量 `CLAUDE_LAUNCHER_CONFIG` 可以改用其他配置文件，相对路径以当前目录为准。它同样影响 `launcher-cli.exe` 和 `firewall.ps1`。由 Launcher 启动的应用不会继承这个变量。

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
proxy_ip = "111.111.111.111"                # 改成自己的代理出口 IP

[astrill]
path = '%ProgramFiles(x86)%\Astrill\astrill.exe'
# 菜单点击位置按此版本适配。Astrill 升级后需重新确认位置，再改这里。
version = "3.10.0.3073"
adapter = "Astrill VPN"
stealth_process = "asovpnc.exe"
application_filter = "Tunnel all apps"
site_filter = "Tunnel all sites"
```

Windows 路径请用**单引号**，这样反斜杠不需要转义。

### 4.1 环境变量

`path`、`related` 和 `astrill.path` 中可以使用 `%变量名%`，读取配置时展开，名称不区分大小写：

```toml
path = '%USERPROFILE%\Tools\example.exe'
related = ['%LOCALAPPDATA%\Example\updater.exe']
```

```toml
[astrill]
path = '%ProgramFiles(x86)%\Astrill\astrill.exe'
```

- 变量不存在时报配置错误，并指出是哪个变量。
- `%%` 和不成对的 `%` 原样保留。
- 防火墙规则使用展开后的完整路径。修改变量的值后，要重新运行 `firewall.ps1 install`。
- 其他字段不展开：`args` 原样传给应用；`command` 由 PowerShell 执行，请用 `$env:USERPROFILE` 这样的写法。

### 4.2 `[[app]]`

| 字段 | 必填 | 说明 |
|:---|:---|:---|
| `name` | 是 | 命令行和托盘菜单中使用的名称，不区分大小写，不能重复 |
| `path` | 是 | 真正联网的程序的完整路径，可以使用[环境变量](#环境变量)，用于防火墙规则和“是否已在运行”的检查；没有 `command` 时也用它启动 |
| `command` | 否 | 用来启动应用的 PowerShell 命令，见[通过 PowerShell 启动](#通过-powershell-启动) |
| `args` | 否 | 每次启动都带上的参数，每个参数是一个字符串 |
| `related` | 否 | 应用会启动的其他联网程序（如更新程序）的完整路径，它们同样需要防火墙规则 |

不指定名称时启动**第一个**应用。

### 4.3 通过 PowerShell 启动

写了 `command` 就执行这条命令，而不是直接启动 `path`：

```toml
[[app]]
name = "example"
path = 'C:\Tools\example.exe'
command = '''powershell.exe -Command "Set-Location -LiteralPath '{location}'; example.exe {args}"'''
```

| 占位符 | 替换为 |
|:---|:---|
| `'{location}'` | `--location` 指定的目录，未指定时为当前目录。必须放在单引号内，目录名中的引号会自动转义 |
| `{args}` | 配置的 `args` 和命令行的附加参数，每个参数自动加上单引号。不要再给它加引号 |

- 整条命令用三个单引号 `'''` 括起来，里面的引号和反斜杠就不需要转义。
- 如果要用 `args` 或附加参数，`command` 中必须写 `{args}`，否则会报错。参数不能包含双引号。
- `path` 仍要写 `example.exe` 的完整路径，**不要写成 `powershell.exe`**：否则防火墙规则会限制本机所有的 PowerShell，而且只要有其他 PowerShell 在运行就无法启动。
- `example.exe` 退出后窗口随之关闭。想保留窗口可以加 `-NoExit`，这时 Launcher 会继续监控，直到窗口关闭。
- 在这个窗口里运行的其他程序也会随应用一起被终止，但没有防火墙规则保护，需要时写进 `related`。

### 4.4 `[service]` 和 `[astrill]`

| 字段 | 说明 |
|:---|:---|
| `service.name` | 必须处于运行状态的 Windows 服务 |
| `astrill.path` | Astrill 主程序的完整路径 |
| `astrill.version` | 已适配的版本。Astrill 升级后必须[重新确认点击位置](docs/design.md#astrill-升级后)，不能只改版本号 |
| `astrill.adapter` | VPN 网卡名称 |
| `astrill.stealth_process` | StealthVPN 连接期间运行的进程，用来判断模式 |
| `astrill.application_filter` | 要求的 Application Filter，与界面文字完全一致 |
| `astrill.site_filter` | 要求的 Site Filter，与界面文字完全一致 |

### 4.5 对外 IP 检查

启动前，Launcher 通过 HTTPS 访问公共 IP 查询服务，确认看到的 IP 就是 `proxy_ip`。依次使用 `api.ipify.org`、`checkip.amazonaws.com` 和 `ipv4.icanhazip.com`，前一个无法访问时才用下一个；全部无法访问也算未通过。

- `proxy_ip` 是网站看到的 IP，不一定等于 ProxiFyre 中填写的代理服务器地址，请以代理服务商提供的出口 IP 为准。
- ProxiFyre 按程序决定是否走代理，而查询由 Launcher 自己发出。因此 ProxiFyre 需要**同时代理 `launcher.exe`、`launcher-cli.exe` 和要启动的应用**；`appNames` 为 `[""]` 时代理所有程序，无需另外设置。
- 只在完整检查时查询，监控期间不再查询。


### 4.6 修改后何时生效

| 修改内容 | 何时生效 |
|:---|:---|
| 增减应用，或修改应用的 `command`、`args` | 下次执行命令或打开托盘菜单时，不用退出 Launcher |
| 增加应用，或修改 `path`、`related` | 同上，但要先重新运行 `firewall.ps1 install` |
| `[service]`、`[astrill]` | 监控期间会拒绝启动新实例，需从托盘退出后重新启动 |

## 5. launcher.exe：启动应用

```text
launcher.exe [应用名称 [--location 目录] [附加参数…]]
launcher.exe --help
```

| 参数 | 说明 |
|:---|:---|
| `应用名称` | 配置中的 `name`；不写时启动第一个应用 |
| `--location 目录` | 应用的工作目录，默认为执行命令时的目录。只有**紧跟在应用名称后面**才有效，写在其他位置会原样传给应用 |
| `附加参数` | 其余的所有内容，原样接在配置的 `args` 后面，只对这一次有效 |
| `-h`、`--help`、`/?` | 弹窗显示用法 |

使用 `--location` 或附加参数时必须写应用名称；名称含空格时加引号。参数中的相对路径由应用按工作目录解析。

### 5.1 示例

```powershell
# 启动配置中的第一个应用
.\launcher.exe

# 按名称启动
.\launcher.exe notepad

# 打开文件
.\launcher.exe notepad C:\docs\a.txt

# 路径含空格时加引号；可以同时传多个参数
.\launcher.exe notepad "C:\my docs\a.txt" -n20
```

### 5.2 在右键菜单中启动命令行应用

命令行应用会在新的控制台窗口中打开。`path` 要写**完整路径**，可以用 `(Get-Command example.exe).Source` 查到；需要经过 PowerShell 时再加上 [`command`](#通过-powershell-启动)：

```toml
[[app]]
name = "example"
path = 'C:\Tools\example.exe'
```

注册表中的命令：

```text
"C:\Users\<用户名>\AppData\Roaming\claude-launcher\launcher.exe" "example" --location "%V"
```

注册表的命令中不能直接写 `%APPDATA%`，要写展开后的完整路径。以下 PowerShell 命令会自动填入路径，并为当前用户添加菜单项，分别对应在文件夹空白处右键和右键单击文件夹，不需要管理员：

```powershell
$command = "`"$env:APPDATA\claude-launcher\launcher.exe`" `"example`" --location `"%V`""
foreach ($key in 'Directory\Background', 'Directory') {
    $item = "HKCU:\Software\Classes\$key\shell\Example"
    New-Item "$item\command" -Force -Value $command | Out-Null
    Set-Item $item -Value '在此处打开 Example'
}
```

### 5.3 多次执行

每执行一次命令就启动一个实例，所有应用共用一个托盘图标：

| 当时的状态 | 行为 |
|:---|:---|
| 没有 Launcher 在运行 | 完整检查后启动 |
| 正在检查 | 排队，检查通过后一起启动 |
| 正在监控 | 只检查该应用的防火墙规则，然后立即启动，不操作 Astrill 界面 |
| 检查未通过，或应用已被终止 | 重新完整检查后启动 |

- 能否多开取决于应用本身。例如 Notepad++ 需要在 `args` 中加 `-multiInst`，否则新实例会把文件交给已有的窗口。
- 如果应用已经在运行，但不是由 Launcher 启动的，会拒绝启动，请先关闭它。

### 5.4 托盘图标

| 图标 | 状态 |
|:---|:---|
| 无角标 | 正在检查 |
| 绿色勾 | 正在监控，应用正常运行 |
| 红色叉 | 检查未通过，或网络设定变化、应用已被终止 |

单击或右键单击图标打开菜单：

| 菜单项 | 作用 |
|:---|:---|
| 重新检查并启动 xxx | 重新启动上次未成功或最近一次启动的应用；只在红色叉状态出现 |
| 启动 xxx | 启动该应用的一个实例 |
| 打开日志 | 打开 exe 所在目录的 `launcher.log`；单击通知也可以打开 |
| 退出 | 退出 Launcher。**正在监控时会同时关闭所有应用**，退出前会先确认 |

全部应用正常关闭后，Launcher 自动退出。

### 5.5 网络设定变化时

ProxiFyre 停止、Astrill 退出、VPN 断开或重连（切换服务器、修改过滤器都会重连）时，所有应用会被**立即强制终止，未保存的内容会丢失**。请先保存再改动 VPN 设置。

### 5.6 退出

命令会立即返回，不等应用结束，检查结果请看通知、托盘图标或日志。

| 退出码 | 含义 |
|:---|:---|
| 0 | 请求已交给正在运行的 Launcher，或 Launcher 正常退出 |
| 2 | 名称或配置有误、无法交接请求等，同时会弹窗说明 |

## 6. install.ps1：从源码安装与更新

```text
.\scripts\install.ps1 [-Destination 目录]
```

| 参数 | 默认值 | 说明 |
|:---|:---|:---|
| `-Destination` | `%APPDATA%\claude-launcher` | 安装目录的完整路径 |

便携版不需要这个脚本。在项目根目录中运行，不需要管理员权限（安装到 `C:\Program Files` 等受保护的目录时除外）。脚本会先编译，再复制以下文件：

```text
%APPDATA%\claude-launcher\
├─ launcher.exe
├─ launcher-cli.exe
├─ launcher.toml          配置；已存在时保留，不会覆盖
└─ scripts\firewall.ps1
```

```powershell
# 安装，或更新到最新代码
.\scripts\install.ps1

# 安装到其他目录
.\scripts\install.ps1 -Destination D:\Tools\claude-launcher
```

- **更新前**先保存应用内容，并从托盘退出 Launcher。它正在运行时脚本会报错，不会强行结束它。
- 防火墙规则只与应用的路径有关，重新安装 Launcher 不影响已有的规则。
- 不要同时运行安装目录和 `target\release` 中的 Launcher，它们互不知晓，可能同时操作 Astrill。
- 卸载方法见[卸载](#卸载)。

### 6.1 生成便携版

```powershell
.\scripts\package.ps1
```

编译后生成 `dist\claude-launcher-<版本>.zip`，内容见[便携版安装](#便携版安装)，版本号取自 `Cargo.toml`。同名文件会被覆盖。

## 7. firewall.ps1：管理防火墙规则

规则禁止指定程序使用 VPN 以外的网络，作为监控之外的第二道保障。没有规则的应用无法通过检查。

```text
.\scripts\firewall.ps1 install [-Program 路径[,路径…]]
.\scripts\firewall.ps1 remove  [-Program 路径[,路径…]]
.\scripts\firewall.ps1 status
.\scripts\firewall.ps1 probe
```

| 操作 | 需要管理员 | 作用 |
|:---|:---|:---|
| `install` | 是 | 创建或更新规则。不带 `-Program` 时处理配置中全部应用的 `path` 和 `related`；不影响其他程序已有的规则 |
| `remove` | 是 | 删除规则。**不带 `-Program` 时删除本项目创建的全部规则** |
| `status` | 否 | 列出本项目创建的规则 |
| `probe` | 否 | 用受限的测试程序和普通 curl 各联网一次，验证规则是否起作用；需先执行过 `install` |

| 参数 | 说明 |
|:---|:---|
| `-Program` | 一个或多个程序的完整路径，用逗号分隔。只用于 `install` 和 `remove` |

不带 `-Program` 时，脚本通过 `launcher-cli.exe` 读取配置：在安装目录中运行时用安装目录的配置，在项目目录中运行时用 `target\release` 的配置。请使用安装目录中的脚本。

### 7.1 示例

```powershell
# 为配置中的全部应用安装规则（增加应用或修改路径后都要执行）
.\scripts\firewall.ps1 install

# 只为指定的程序安装
.\scripts\firewall.ps1 install -Program 'C:\Lib\HeidiSQL\heidisql.exe'

# 一次指定多个
.\scripts\firewall.ps1 install -Program 'C:\Lib\Notepad++\notepad++.exe','C:\Lib\Notepad++\updater\GUP.exe'

# 查看规则
.\scripts\firewall.ps1 status

# 删除一个程序的规则
.\scripts\firewall.ps1 remove -Program 'C:\Lib\HeidiSQL\heidisql.exe'

# 删除全部规则
.\scripts\firewall.ps1 remove
```

从配置中删掉应用不会自动删除它的规则，需要用 `remove -Program` 清理。

### 7.2 用 probe 验证

分别在 VPN 连接和断开时执行：

| VPN 状态 | 受限程序 | 普通 curl |
|:---|:---|:---|
| 已连接 | 能联网 | 能联网 |
| 已断开 | **不能联网** | 能联网（本机可直接上网时） |

断开 VPN 会终止正在监控的应用，测试前请先保存并关闭它们。

### 7.3 规则的影响

规则**一直有效**，与 Launcher 是否运行无关：不通过 Launcher 直接打开这些应用时，它们同样只能使用 VPN，也不能访问局域网。本机回环地址（`127.0.0.1`）不受限制。

## 8. launcher-cli.exe：诊断

只检查和观察，不启动也不终止应用。读取同一份 `launcher.toml`，检查其中**全部**应用的防火墙规则。

```text
launcher-cli.exe --check system|menu|all|watch|programs
launcher-cli.exe --help
```

| `--check` 的值 | 作用 | 操作 Astrill 界面 |
|:---|:---|:---|
| `system` | 检查服务、Astrill、VPN 和防火墙规则 | 否 |
| `menu` | 打开 Astrill 菜单，把鼠标依次移到两个过滤器菜单项上，各停几秒，供核对位置；不点击菜单项 | 是 |
| `all` | 完整检查，与 `launcher.exe` 启动前相同 | 是 |
| `watch` | 持续显示服务、Astrill 和 VPN 的变化，并保存到当前目录的 `watch-<时间>.log`；按 Ctrl+C 结束 | 否 |
| `programs` | 列出需要防火墙规则的程序，供 `firewall.ps1` 使用 | 否 |

### 8.1 示例

```powershell
# 快速判断哪一项不符合
.\launcher-cli.exe --check system

# 完整检查，并查看退出码
.\launcher-cli.exe --check all
$LASTEXITCODE

# 观察切换服务器时发生了什么
.\launcher-cli.exe --check watch
```

| 退出码 | 含义 |
|:---|:---|
| 0 | 正常 |
| 1 | 检查未通过 |
| 2 | 参数或配置有误 |

## 9. 其他工具

这两个工具只读取信息，用于排查问题或适配新版 Astrill，平时用不到。它们不会安装到安装目录，请在**项目根目录**中运行。

### 9.1 vpn-snapshot.ps1：记录网络状态

```text
.\scripts\vpn-snapshot.ps1 [-Label] <标签>
```

记录 Astrill 相关进程、网卡、路由和注册表状态，保存到当前目录的 `snapshot-<标签>.txt`，同名文件会被覆盖。标签只能包含文字、数字、下划线和连字符。

```powershell
# 对比连接前后的差异
.\scripts\vpn-snapshot.ps1 off
.\scripts\vpn-snapshot.ps1 on
Compare-Object (Get-Content .\snapshot-off.txt) (Get-Content .\snapshot-on.txt)
```

### 9.2 uia-dump.exe：导出窗口控件

```text
uia-dump.exe [--process 进程名] [--delay 秒数] [--out 文件]
```

| 参数 | 默认值 | 说明 |
|:---|:---|:---|
| `--process` | `astrill.exe` | 目标进程名 |
| `--delay` | `5` | 开始读取前等待的秒数，用来切回目标窗口、展开菜单 |
| `--out` | 当前目录的 `uia-dump-<时间>.txt` | 输出文件 |

```powershell
.\target\release\uia-dump.exe --delay 10 --out .\app-filter.txt
```

导出结果中的邮箱会自动隐藏，但仍可能包含其他个人信息，分享前请先检查。

## 10. 常见问题

先看安装目录的 `launcher.log`，或运行 `launcher-cli.exe --check system` 看是哪一项没有通过。

| 提示 | 处理方法 |
|:---|:---|
| `防火墙规则不存在或已被修改` | 以管理员身份运行 `.\scripts\firewall.ps1 install` |
| `Windows 防火墙已关闭，规则不会生效` | 在 Windows 安全中心打开防火墙 |
| `任务栏上找不到 Astrill 图标` | 把 Astrill 图标从 “^” 中拖出来，固定显示在任务栏上 |
| `菜单大小与适配的布局不符` | 在 Astrill 菜单中展开 Settings、收起 Help |
| Astrill 版本不符 | 见 [Astrill 升级后](docs/design.md#astrill-升级后) |
| `检查期间网络设定发生变化` | 等 VPN 连接稳定后，从托盘菜单重新检查 |
| `已在运行，且不是由 Launcher 启动的` | 关闭该应用，再通过 Launcher 启动 |
| `目录不存在或无法访问` | 检查 `--location` 的目录；“此电脑”等虚拟文件夹没有实际目录，不能使用 |
| `没有名为 "xxx" 的应用` | 检查名称；提示中会列出可用的名称 |
| `[service] 或 [astrill] 已修改` | 从托盘退出 Launcher 后重新启动 |
| 编译时报 `拒绝访问 (os error 5)` | `target\release` 中的 Launcher 正在运行，占用了 exe；从托盘退出后再编译 |
| PowerShell 提示禁止运行脚本 | 先执行 `Set-ExecutionPolicy -Scope Process RemoteSigned`，只对当前窗口有效 |
