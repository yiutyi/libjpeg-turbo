# 收集 TurboView 运行日志，打成 zip 便于反馈问题。
# 提示：日志默认关闭；请先设置 TURBOVIEW_LOG=1 运行程序一次，或用 --smoke-test 生成日志。
# 用法（在 exe 所在目录或任意位置）：
#   powershell -ExecutionPolicy Bypass -File scripts\collect-logs.ps1
#   powershell -ExecutionPolicy Bypass -File scripts\collect-logs.ps1 -ExePath D:\apps\TurboView\turboview.exe
param(
    [string]$ExePath = (Join-Path (Split-Path -Parent $PSScriptRoot) "turboview.exe"),
    [string]$OutDir = ""
)

$ErrorActionPreference = "Stop"

$exeDir = Split-Path -Parent ([System.IO.Path]::GetFullPath($ExePath))
$exeName = Split-Path -Leaf $ExePath
$logDir = Join-Path $exeDir "logs"
if (-not (Test-Path $logDir)) {
    Write-Warning "未找到日志目录: $logDir（日志默认关闭：请设置 TURBOVIEW_LOG=1 运行一次，或用 --smoke-test）"
    New-Item -ItemType Directory -Force -Path $logDir | Out-Null
}
if ([string]::IsNullOrWhiteSpace($OutDir)) { $OutDir = $exeDir }
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

$stamp = Get-Date -Format "yyyyMMdd-HHmmss"
$staging = Join-Path ([System.IO.Path]::GetTempPath()) "turboview-logs-$stamp"
if (Test-Path $staging) { Remove-Item $staging -Recurse -Force }
New-Item -ItemType Directory -Force -Path $staging | Out-Null

# 1) 程序日志（app/error/panic/perf/smoke-ready/version 等）
Copy-Item -Path (Join-Path $logDir "*") -Destination $staging -Recurse -Force -ErrorAction SilentlyContinue

# 2) 环境摘要，便于定位系统/版本问题
$summary = Join-Path $staging "environment.txt"
$lines = @()
$lines += "collected_at: $(Get-Date -Format o)"
$lines += "os: $([System.Environment]::OSVersion.VersionString)"
$lines += "arch: $env:PROCESSOR_ARCHITECTURE"
$lines += "ps_version: $($PSVersionTable.PSVersion)"
$lines += "exe: $ExePath"
if (Test-Path $ExePath) {
    $fi = Get-Item $ExePath
    $lines += "exe_bytes: $($fi.Length)"
    $lines += "exe_modified: $($fi.LastWriteTime.ToString('o'))"
    try {
        $vi = $fi.VersionInfo
        $lines += "file_version: $($vi.FileVersion)"
        $lines += "product_version: $($vi.ProductVersion)"
        $lines += "file_description: $($vi.FileDescription)"
    } catch { $lines += "version_info: unavailable" }
} else {
    $lines += "exe: missing ($exeName)"
}
$lines | Set-Content -Path $summary -Encoding UTF8

# 3) 大文件保护：tvtrace.log 只保留末尾 2MB
$trace = Join-Path $staging "tvtrace.log"
if (Test-Path $trace) {
    $max = 2 * 1024 * 1024
    if ((Get-Item $trace).Length -gt $max) {
        $bytes = [System.IO.File]::ReadAllBytes($trace)
        [byte[]]$tail = $bytes[($bytes.Length - $max)..($bytes.Length - 1)]
        [System.IO.File]::WriteAllBytes($trace, $tail)
    }
}

$zip = Join-Path $OutDir "TurboView-logs-$stamp.zip"
Compress-Archive -Path (Join-Path $staging "*") -DestinationPath $zip -Force
Remove-Item $staging -Recurse -Force

Write-Host "日志已打包: $zip"
Write-Host "把该 zip 发给开发者即可；其中不包含图片内容，仅含运行日志与版本/系统摘要。"