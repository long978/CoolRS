# 打包 Windows 发布目录：coolrs.exe + 随包 ffmpeg.exe + PawnIO_setup.exe
# 用法：在仓库根目录执行  .\scripts\pack-windows.ps1

$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
Set-Location $Root

Write-Host "==> cargo build --release"
cargo build --release
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$Meta = cargo metadata --no-deps --format-version 1 | ConvertFrom-Json
if (-not $Meta) { throw "无法读取 cargo metadata。" }
$ReleaseExe = Join-Path $Meta.target_directory "release\coolrs.exe"
if (-not (Test-Path -LiteralPath $ReleaseExe)) {
    throw "未找到发布程序: $ReleaseExe"
}

$Dist = Join-Path $Root "dist\coolrs"
if (Test-Path -LiteralPath $Dist) {
    Remove-Item -LiteralPath $Dist -Recurse -Force
}
New-Item -ItemType Directory -Force -Path $Dist | Out-Null

Copy-Item -Force $ReleaseExe (Join-Path $Dist "coolrs.exe")
Copy-Item -Force (Join-Path $Root "LICENSE") (Join-Path $Dist "LICENSE")
Copy-Item -Force (Join-Path $Root "installer\FFMPEG-NOTICE.txt") (Join-Path $Dist "FFMPEG-NOTICE.txt")
Copy-Item -Force (Join-Path $Root "installer\GPL-3.0.txt") (Join-Path $Dist "GPL-3.0.txt")
Copy-Item -Force (Join-Path $Root "installer\FFMPEG-BUILD.txt") (Join-Path $Dist "FFMPEG-BUILD.txt")
Copy-Item -Force (Join-Path $Root "vendor\pawnio\NOTICE.txt") (Join-Path $Dist "PAWNIO-NOTICE.txt")
Copy-Item -Force (Join-Path $Root "vendor\pawnio\LGPL-2.1.txt") (Join-Path $Dist "LGPL-2.1.txt")
Copy-Item -Force (Join-Path $Root "vendor\pawnio\GPL-2.0.txt") (Join-Path $Dist "GPL-2.0.txt")
Copy-Item -Force (Join-Path $Root "installer\coolrs.ico") (Join-Path $Dist "coolrs.ico")

$PawnSetup = Join-Path $Root "vendor\pawnio\PawnIO_setup.exe"
$PawnUrl = "https://github.com/namazso/PawnIO.Setup/releases/download/2.2.0/PawnIO_setup.exe"
$PawnHash = "1F519A22E47187F70A1379A48CA604981C4FCF694F4E65B734AAA74A9FBA3032"
if (-not (Test-Path -LiteralPath $PawnSetup)) {
    Write-Host "==> downloading official PawnIO 2.2.0 installer"
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $PawnSetup) | Out-Null
    curl.exe -L --fail --silent --show-error --output $PawnSetup $PawnUrl
    if ($LASTEXITCODE -ne 0) { throw "下载 PawnIO_setup.exe 失败。" }
}
$ActualPawnHash = (Get-FileHash -LiteralPath $PawnSetup -Algorithm SHA256).Hash
if ($ActualPawnHash -ne $PawnHash) {
    throw "PawnIO_setup.exe 的 SHA-256 不匹配：$ActualPawnHash"
}
$PawnSig = Get-AuthenticodeSignature -LiteralPath $PawnSetup
if ($PawnSig.Status -ne "Valid") {
    throw "PawnIO_setup.exe 签名无效：$($PawnSig.Status)"
}
Copy-Item -Force $PawnSetup (Join-Path $Dist "PawnIO_setup.exe")
Write-Host "==> bundled PawnIO_setup.exe"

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
