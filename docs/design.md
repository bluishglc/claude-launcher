# 设计与维护

使用方法见 [README](../README.md)。本文说明工作原理、已知限制和维护方法。

## 整体流程

```text
launcher.exe 应用名称
  ├─ 已有 Launcher 在运行 → 把请求交给它，自己退出
  └─ 没有 → 成为托盘程序
       1. 开始监听网络变化（先监听再检查，检查期间的变化也能发现）
       2. 后台检查：服务、Astrill、VPN、防火墙规则、对外 IP
       3. 操作 Astrill 界面，读取两个过滤器
       4. 启动应用，持续监控
            ├─ 有新请求     → 检查该应用的防火墙规则后启动
            ├─ 网络设定变化 → 终止所有应用
            └─ 应用全部关闭 → 退出
```

整个过程只需普通权限，只有安装和删除防火墙规则需要管理员。

## 启动前检查

| 检查项 | 方法 |
|:---|:---|
| 服务 | 查询 Windows 服务状态 |
| Astrill | 进程路径、文件版本、数字签名 |
| VPN 已连接 | VPN 网卡已启用，且 `0.0.0.0/1` 和 `128.0.0.0/1` 两条路由都指向它 |
| StealthVPN | `asovpnc.exe` 正在运行 |
| 防火墙规则 | 防火墙已开启；规则存在、已启用，且在所有网络类型和协议上阻止该程序出站 |
| 对外 IP | 通过 HTTPS 询问公共 IP 查询服务，结果必须等于 `proxy_ip` |
| 过滤器 | 打开 Astrill 对应页面，用 UI Automation 读取下拉框的值 |

### 对外 IP 检查

服务在运行不等于代理有效，所以再确认一次实际的出口。请求由 Launcher 自己发出，用 WinHTTP 直接连接，忽略系统代理设置，避免查到的不是 ProxiFyre 的出口。

有三个查询服务，前一个查询失败才用下一个。只要有一个返回了 IP，就以它为准，不符时不再询问其他服务；全部失败视为未通过。这一步放在操作 Astrill 界面之前，不符时可以尽早停止。

### 为什么要操作 Astrill 界面

Astrill 的配置文件是加密的，过滤器的值只能从界面读取。它的主窗口和菜单又是自绘的，UI Automation 读不到，所以只能按相对位置点击：

托盘图标 → 菜单按钮 → Application Filter → 菜单按钮 → Site Filter → OK → 关闭按钮（缩回托盘）

为避免点错，每一步都有确认，不符就停止：

- 点击前，确认该位置确实属于 Astrill 窗口，没有被遮挡。
- 点菜单项前，确认菜单大小与适配的布局一致。
- 点击后，根据下拉框的值确认打开的是正确的页面。
- 坐标按主窗口宽度换算，适应不同的屏幕缩放。

程序不会修改过滤器的值。只有 Site Filter 为 `Tunnel all sites` 时才点 OK，因为其他选项的页面布局没有核对过。最后返回主界面或缩回托盘失败，不影响检查结论，只在日志中记录“提示”。

## 运行期监控

以下任何一种变化都会触发终止，不区分原因：

- 服务状态变化
- Astrill 主程序退出
- VPN 路由被删除，或 VPN 网卡断开
- StealthVPN 进程消失

有两种发现方式：

- **系统通知**：服务、进程、路由和网卡变化时立即唤醒。
- **定时检查**：每 20 毫秒检查一次路由和服务，约每秒做一次完整检查。实测路由通知偶尔会晚到约 250 毫秒，所以定时检查不能省。

所有应用及其子进程都放在同一个 Windows 作业对象中，可以一次全部终止。Launcher 崩溃或被强制结束时，系统也会自动终止它们。

## 防火墙规则

监控再快，从 VPN 断开到应用被终止之间仍有短暂间隙。这段时间由防火墙规则负责：它由系统内核执行，不依赖 Launcher 的反应速度。

规则按**本机地址**阻止出站连接：除了回环地址和 Astrill VPN 使用的 `198.18.0.0/15`，其他 IPv4 地址和 IPv6 地址都不能使用。不按网卡名限制，因此以后新增的网卡也会被覆盖。

规则名为 `claude-launcher v1: <程序路径>`。`crates/launcher/src/firewall.rs` 和 `scripts/firewall.ps1` 中的前缀必须一致；修改规则内容时，两处的版本号要同时递增，使旧规则失效。

Launcher 检查规则时不核对地址范围，请不要在系统防火墙中手动修改这些规则。

## 已知限制

- **StealthVPN 用排除法判断**：`asovpnc.exe` 运行即认为是 StealthVPN。前提是本机不使用其他也会启动该进程的模式。
- **过滤器只在启动前读取一次**：运行期间依赖“修改过滤器会引起 VPN 重连”这一行为来发现变化。
- **对外 IP 只在启动前查询一次，且查的是 Launcher 自己的出口**：ProxiFyre 按程序分流，如果它代理了 Launcher 却没有代理应用，这项检查发现不了。运行期间代理的出口改变，只要服务没有停止或重启，也不会发现。
- **防火墙规则按程序生效**：应用启动的其他程序如果没有写进 `related`，就不受规则限制，但仍会随应用一起被终止。
- **通过系统服务等方式间接启动的进程**不是应用的子进程，不在监控范围内。
- **只适配了 Astrill 3.10.0.3073**，升级后需要重新适配。
- **检查过滤器时会占用鼠标**几秒。
- **环境变量取自第一次启动的 Launcher**：之后启动的实例由它创建，不会继承后来执行命令的窗口中临时设置的环境变量。
- **Launcher 的托盘提示不能包含 “Astrill”**，因为它按名称查找 Astrill 的托盘图标。

## 维护

### 项目结构

| 路径 | 内容 |
|:---|:---|
| `crates/launcher/src/main.rs` | `launcher.exe`：托盘、通知、菜单、请求交接 |
| `crates/launcher/src/bin/launcher-cli.rs` | `launcher-cli.exe`：诊断 |
| `crates/launcher/src/app.rs` | 检查与启动流程、日志、单实例 |
| `crates/launcher/src/config.rs` | 读取和校验配置 |
| `crates/launcher/src/system.rs` | 服务、进程、签名、网卡、路由的查询 |
| `crates/launcher/src/exit_ip.rs` | 查询对外暴露的 IP |
| `crates/launcher/src/ui.rs` | 操作 Astrill 界面；所有点击坐标都在这里 |
| `crates/launcher/src/monitor.rs` | 监听网络变化 |
| `crates/launcher/src/guard.rs` | 作业对象，启动和终止应用 |
| `crates/launcher/src/firewall.rs` | 检查防火墙规则 |
| `crates/launcher/tests/fake_window.rs` | 用模拟窗口测试点击流程 |
| `scripts/` | PowerShell 脚本：安装、打包、防火墙规则、网络快照 |
| `crates/uia-dump/` | 窗口控件导出工具 |
| `crates/launcher/assets/` | 图标及其原图、Windows 资源脚本 `app.rc` |
| `docs/research/` | 适配 Astrill 时的截图、控件导出、网络快照和观察日志 |
| `launcher.example.toml` | 示例配置，首次安装时复制到安装目录 |

### 开发时的配置

`cargo run` 使用项目根目录的 `dev.toml`，由 `.cargo/config.toml` 通过环境变量 `CLAUDE_LAUNCHER_CONFIG` 指定。这个文件需要自己创建，可以复制 `launcher.example.toml`，它已被 `.gitignore` 排除：

```powershell
Copy-Item .\launcher.example.toml .\dev.toml
cargo run --bin launcher -- notepad
cargo run --bin launcher-cli -- --check system
```

- 只有 `cargo run`、`cargo test` 会设置这个变量；直接运行 `target\debug` 中的 exe 时仍读 exe 旁边的配置。
- 不同的配置文件对应不同的托盘程序，所以开发版和安装版可以同时运行。但它们互不知晓，**请先退出安装版**，避免两者同时操作 Astrill。
- `cargo run --bin launcher` 也会真正检查 Astrill、启动应用。

### 测试

```powershell
cargo test --workspace

# 对外 IP 查询测试：需要联网，不接触 Astrill
cargo test -p launcher --lib exit_ip -- --ignored --nocapture

# 点击流程测试：使用模拟窗口，不接触 Astrill，但会移动鼠标几秒
cargo test -p launcher --test fake_window -- --ignored
```

自动化测试不接触真实的 Astrill。涉及真实 Astrill 的功能需要人工验证。

### Astrill 升级后

版本不一致时 Launcher 会拒绝启动。不要只改版本号，请按以下步骤确认：

1. 修改安装目录中 `launcher.toml` 的 `version`。
2. 运行 `launcher-cli.exe --check menu`，确认鼠标依次停在 Application Filter 和 Site Filter 上。
3. 运行 `launcher-cli.exe --check all`，确认读到的值正确，并且 Astrill 回到主界面、缩回托盘。
4. 运行 `launcher-cli.exe --check watch`，分别断开 VPN、切换服务器、修改过滤器，确认每次都显示 VPN 路由被删除。完成后恢复原来的设置。

如果第 2 或第 3 步的位置不对，需要参考 `docs/research/` 中的截图重新测量界面并修改 `crates/launcher/src/ui.rs` 开头的坐标。坐标以 150% 缩放下的窗口为准，程序会自动换算到其他缩放比例。改完后运行 `scripts\install.ps1` 更新。

### 更换图标

编译使用 `crates/launcher/assets/` 下的三个 ICO 文件，只替换同目录的 `icon.png` 不会生效：

| 文件 | 用途 |
|:---|:---|
| `icon.ico` | exe 文件、消息窗口、正在检查时的托盘图标 |
| `tray-ok.ico` | 绿色勾 |
| `tray-error.ico` | 红色叉 |

每个 ICO 应包含 16、20、24、32、40、48、64、256 像素的图像，替换后运行 `scripts\install.ps1` 更新。
