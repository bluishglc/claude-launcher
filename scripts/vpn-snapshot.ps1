# 只读快照：记录 Astrill 相关进程、网卡、路由和注册表状态。不改动任何设置。
# 用法: .\scripts\vpn-snapshot.ps1 <标签>
param([Parameter(Mandatory)][ValidatePattern('^[\w-]+$')][string]$Label)

$out = "snapshot-$Label.txt"
& {
    "label=$Label time=$(Get-Date -Format 'yyyy-MM-dd HH:mm:ss')"

    "`n--- processes"
    Get-Process astrill, openweb, asovpnc, aswgvpnc, ASProxy, astrillssh, asdhcp -ErrorAction SilentlyContinue |
        Sort-Object ProcessName | ForEach-Object { $_.ProcessName }

    "`n--- adapters"
    Get-NetAdapter | Where-Object { $_.Status -eq 'Up' -or $_.Name -match 'astrill' } |
        Sort-Object Name | ForEach-Object { "$($_.Name) | $($_.InterfaceDescription) | $($_.Status)" }

    "`n--- ipv4 routes"
    $routes = @(Get-NetRoute -AddressFamily IPv4)
    $routes | Group-Object InterfaceAlias | Sort-Object Name | ForEach-Object { "count $($_.Name) = $($_.Count)" }
    $routes | Where-Object DestinationPrefix -in '0.0.0.0/0', '0.0.0.0/1', '128.0.0.0/1' |
        Sort-Object DestinationPrefix, InterfaceAlias |
        ForEach-Object { "$($_.DestinationPrefix) via $($_.InterfaceAlias) metric=$($_.RouteMetric)" }

    "`n--- registry"
    $key = Get-Item 'HKLM:\SOFTWARE\WOW6432Node\Astrill' -ErrorAction SilentlyContinue
    if ($key) {
        foreach ($name in $key.GetValueNames() | Sort-Object) {
            "$name ($($key.GetValueKind($name))) = $(@($key.GetValue($name)) -join ' ')"
        }
    } else { '(not found)' }
} | Tee-Object -FilePath $out
"`n已保存: $((Resolve-Path $out).Path)"
