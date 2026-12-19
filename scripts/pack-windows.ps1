# 打包 Windows 发布目录：coolrs.exe + 随包 ffmpeg.exe
# 用法：在仓库根目录执行  .\scripts\pack-windows.ps1

$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
Set-Location $Root

Write-Host "==> cargo build --release"
cargo build --release
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$Dist = Join-Path $Root "dist\coolrs"
New-Item -ItemType Directory -Force -Path $Dist | Out-Null

Copy-Item -Force (Join-Path $Root "target\release\coolrs.exe") (Join-Path $Dist "coolrs.exe")

$VendorFf = Join-Path $Root "vendor\ffmpeg\ffmpeg.exe"
$WingetFf = @(
    "$env:LOCALAPPDATA\Microsoft\WinGet\Packages\Gyan.FFmpeg_Microsoft.Winget.Source_8wekyb3d8bbwe\ffmpeg-*\bin\ffmpeg.exe",
    "$env:ProgramFiles\ffmpeg\bin\ffmpeg.exe",
    "$env:ProgramFiles\Gyan\FFmpeg\bin\ffmpeg.exe"
)

$FfSrc = $null
if (Test-Path -LiteralPath $VendorFf) {
    $FfSrc = $VendorFf
} else {
    foreach ($pat in $WingetFf) {
        $hit = Get-Item $pat -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($hit) { $FfSrc = $hit.FullName; break }
    }
    if (-not $FfSrc) {
        $where = Get-Command ffmpeg -ErrorAction SilentlyContinue
        if ($where) { $FfSrc = $where.Source }
    }
}

if ($FfSrc) {
    Copy-Item -Force $FfSrc (Join-Path $Dist "ffmpeg.exe")
    Write-Host "==> bundled ffmpeg.exe from $FfSrc"
} else {
    Write-Warning "未找到 ffmpeg.exe。请先放到 vendor\ffmpeg\ffmpeg.exe 后重新打包。"
    Write-Warning "用户侧将无法预览/播放视频，直到自行安装 FFmpeg。"
}

Write-Host "==> 输出目录: $Dist"
Get-ChildItem $Dist | Format-Table Name, Length
