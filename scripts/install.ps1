# 编译并安装 claude-launcher，也用于更新已安装的版本。普通权限即可。
#   .\scripts\install.ps1                         安装到 %APPDATA%\claude-launcher
#   .\scripts\install.ps1 -Destination D:\Tools\claude-launcher
# 已有的 launcher.toml 和 launcher.log 会保留。防火墙规则需另外用 firewall.ps1 安装。
param([ValidatePattern('^[A-Za-z]:\\.')][string]$Destination = (Join-Path $env:APPDATA 'claude-launcher'))
$ErrorActionPreference = 'Stop'

$root = Split-Path $PSScriptRoot
$build = Join-Path $root 'target\release'
$programs = 'launcher.exe', 'launcher-cli.exe'
$target = { param($name) Join-Path $Destination $name }

if (-not (Test-Path (Join-Path $root 'Cargo.toml'))) { throw '请在项目目录中运行 scripts\install.ps1。' }

# 正在运行的程序无法覆盖。不替用户结束它，因为那样会连带关闭所有应用。
$installed = $programs | ForEach-Object { & $target $_ }
if (Get-Process launcher, launcher-cli -ErrorAction SilentlyContinue | Where-Object Path -in $installed) {
    throw "$Destination 中的 Launcher 正在运行，请保存应用内容并从托盘退出后重试。"
}

cargo build --release --manifest-path (Join-Path $root 'Cargo.toml')
if ($LASTEXITCODE -ne 0) {
    throw '编译失败。如果提示“拒绝访问”，请先从托盘退出 target\release 中正在运行的 Launcher。'
}

New-Item -ItemType Directory -Force (& $target 'scripts') | Out-Null
foreach ($name in $programs) { Copy-Item -LiteralPath (Join-Path $build $name) (& $target $name) -Force }
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'firewall.ps1') (& $target 'scripts\firewall.ps1') -Force

$config = & $target 'launcher.toml'
if (Test-Path -LiteralPath $config) {
    "保留已有配置: $config"
} else {
    # 优先使用编译目录中正在用的配置，其次是示例配置。
    $source = (Join-Path $build 'launcher.toml'), (Join-Path $root 'launcher.example.toml') |
        Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
    if (-not $source) { throw '找不到可以复制的 launcher.toml。' }
    Copy-Item -LiteralPath $source $config
    "已复制配置: $source"
}

# 确认安装后的程序能运行，且配置有效。
& (& $target 'launcher-cli.exe') --check programs | Out-Null
if ($LASTEXITCODE -ne 0) { throw "文件已安装，但配置有误，请修改 $config" }
"安装完成: $Destination"

if (Get-Process launcher -ErrorAction SilentlyContinue | Where-Object Path -notin $installed) {
    Write-Warning '另一个目录中的 Launcher 仍在运行。请先从托盘退出它，再启动新安装的版本，避免同时操作 Astrill。'
}
