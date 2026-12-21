# 编译并生成便携版压缩包 dist\claude-launcher-<版本>.zip。普通权限即可。
#   .\scripts\package.ps1
# 压缩包内容与 README 中“便携版安装”一节的说明一致，修改时两边同步。
$ErrorActionPreference = 'Stop'

$root = Split-Path $PSScriptRoot
$build = Join-Path $root 'target\release'
$dist = Join-Path $root 'dist'

cargo build --release --manifest-path (Join-Path $root 'Cargo.toml')
if ($LASTEXITCODE -ne 0) {
    throw '编译失败。如果提示“拒绝访问”，请先从托盘退出 target\release 中正在运行的 Launcher。'
}

$metadata = cargo metadata --format-version 1 --no-deps --manifest-path (Join-Path $root 'Cargo.toml') | ConvertFrom-Json
$version = ($metadata.packages | Where-Object name -eq 'launcher').version
$zip = Join-Path $dist "claude-launcher-$version.zip"

# 压缩包中的路径 = 源文件
$files = [ordered]@{
    'launcher.exe'          = Join-Path $build 'launcher.exe'
    'launcher-cli.exe'      = Join-Path $build 'launcher-cli.exe'
    'launcher.example.toml' = Join-Path $root 'launcher.example.toml'
    'README.md'             = Join-Path $root 'README.md'
    'docs\design.md'        = Join-Path $root 'docs\design.md'
    'scripts\firewall.ps1'  = Join-Path $PSScriptRoot 'firewall.ps1'
}

$stage = Join-Path ([IO.Path]::GetTempPath()) "claude-launcher-package-$PID"
try {
    foreach ($entry in $files.GetEnumerator()) {
        $target = Join-Path $stage $entry.Key
        New-Item -ItemType Directory -Force (Split-Path $target) | Out-Null
        Copy-Item -LiteralPath $entry.Value $target
    }
    # 确认打包的程序能运行。
    & (Join-Path $stage 'launcher-cli.exe') --help | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'launcher-cli.exe 无法运行。' }

    New-Item -ItemType Directory -Force $dist | Out-Null
    Compress-Archive -Path (Join-Path $stage '*') -DestinationPath $zip -Force
} finally {
    Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction SilentlyContinue
}
"已生成: $zip"
