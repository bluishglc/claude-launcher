# 管理 claude-launcher 的防火墙规则：禁止应用使用 VPN 以外的本机地址联网。
#   .\scripts\firewall.ps1 install   创建或更新规则，不影响其他应用的规则（需要管理员）
#   .\scripts\firewall.ps1 remove    删除规则；不带参数时删除全部（需要管理员）
#   .\scripts\firewall.ps1 status    查看规则
#   .\scripts\firewall.ps1 probe     用受限的测试程序和普通 curl 各联网一次，对比结果
# install 默认处理 launcher.toml 中全部应用的 path 和 related。
# 在安装目录中运行时使用安装目录的配置，在项目目录中运行时使用 target\release 的配置。
# -Program 改为只处理指定的程序（用于 install 和 remove）：一个或多个完整路径，用逗号分隔。
[CmdletBinding()]
param(
    [Parameter(Mandatory, Position = 0)][ValidateSet('install', 'remove', 'status', 'probe')][string]$Action,
    [string[]]$Program
)
$ErrorActionPreference = 'Stop'

$root = Split-Path $PSScriptRoot
$bin = if (Test-Path (Join-Path $root 'Cargo.toml')) { Join-Path $root 'target\release' } else { $root }
$launcher = Join-Path $bin 'launcher-cli.exe'
$probe = Join-Path $bin 'firewall-probe.exe'

# 必须与 crates/launcher/src/firewall.rs 一致；规则内容改变时两边同时递增版本号。
$prefix = 'claude-launcher v1: '
# Astrill VPN 网卡的地址在 198.18.0.0/15 内。禁止回环和该地址段以外的所有 IPv4 地址，
# 以及所有 IPv6 地址。按地址而不是按网卡名限制，以后新增的网卡也会被覆盖。
$blocked = '0.0.0.0-126.255.255.255,128.0.0.0-198.17.255.255,198.20.0.0-255.255.255.255,' +
    '2000::/3,fc00::/7,fe80::/10'

$policy = New-Object -ComObject HNetCfg.FwPolicy2
function Get-LauncherRule { @($policy.Rules | Where-Object { $_.Name -like 'claude-launcher v*' }) }
function Remove-LauncherRule([string[]]$Programs) {
    Get-LauncherRule | Where-Object { -not $Programs -or $_.ApplicationName -in $Programs } |
        ForEach-Object { $policy.Rules.Remove($_.Name) }
}
# 返回 -Program 指定的程序，不指定时返回配置中全部应用的程序。
function Get-TargetProgram {
    if ($Program) {
        $relative = $Program | Where-Object { $_ -notmatch '^[A-Za-z]:\\' }
        if ($relative) { throw "请使用完整路径: $($relative -join ', ')" }
        return $Program
    }
    [Console]::OutputEncoding = [Text.Encoding]::UTF8
    $list = @(& $launcher --check programs | Select-Object -Unique)
    if ($LASTEXITCODE -ne 0 -or -not $list) { throw "无法从 launcher.toml 读取程序列表。" }
    $list
}

if ($Action -in 'install', 'remove') {
    $identity = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
    if (-not $identity.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        throw '请在以管理员身份运行的 PowerShell 中执行。'
    }
}

switch ($Action) {
    'install' {
        $programs = @(Get-TargetProgram)
        $missing = $programs | Where-Object { -not (Test-Path -LiteralPath $_ -PathType Leaf) }
        if ($missing) { throw "程序不存在: $($missing -join ', ')" }

        Copy-Item "$env:SystemRoot\System32\curl.exe" $probe -Force
        $programs += $probe
        Remove-LauncherRule $programs
        foreach ($item in $programs) {
            $rule = New-Object -ComObject HNetCfg.FWRule
            $rule.Name = $prefix + $item
            $rule.Description = '由 claude-launcher 创建：禁止使用 VPN 以外的网络。'
            $rule.ApplicationName = $item
            $rule.Direction = 2          # 出站
            $rule.Action = 0             # 阻止
            $rule.Profiles = 0x7fffffff  # 所有网络类型
            $rule.LocalAddresses = $blocked
            $rule.Enabled = $true
            $policy.Rules.Add($rule)
        }
        Get-LauncherRule | Select-Object Name, Enabled | Format-Table -AutoSize
    }
    'remove' {
        if ($Program) {
            Remove-LauncherRule @(Get-TargetProgram)
        } else {
            Remove-LauncherRule
            Remove-Item $probe -ErrorAction SilentlyContinue
        }
        "剩余规则: $((Get-LauncherRule).Count)"
    }
    'status' {
        $rules = Get-LauncherRule
        if ($rules) { $rules | Select-Object Name, Enabled, LocalAddresses | Format-List } else { '没有规则' }
    }
    'probe' {
        if (-not (Test-Path $probe)) { throw '请先运行 install。' }
        foreach ($curl in @(@{ Name = '受限程序'; Path = $probe }, @{ Name = '普通 curl'; Path = "$env:SystemRoot\System32\curl.exe" })) {
            $output = & $curl.Path -sS -m 10 -o NUL -w '%{local_ip}' 'http://www.msftconnecttest.com/connecttest.txt' 2>&1
            $result = if ($LASTEXITCODE -eq 0) { '能联网' } else { "不能联网（curl 错误 $LASTEXITCODE）" }
            "$($curl.Name): $result  $($output -join ' ')"
        }
    }
}
