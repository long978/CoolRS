# 生成 Windows 安装包：dist\CoolRS-Setup-<version>.exe
# 用法：在仓库根目录执行  .\scripts\build-installer.ps1
# 需要 Inno Setup 6（ISCC.exe）。

$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
Set-Location $Root

function Find-Iscc {
    $candidates = @(
        $env:COOLRS_ISCC,
        "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe",
        "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
        "$env:ProgramFiles\Inno Setup 6\ISCC.exe"
    )
    foreach ($path in $candidates) {
        if ($path -and (Test-Path -LiteralPath $path)) { return $path }
    }
    $cmd = Get-Command iscc -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    return $null
}

$Iscc = Find-Iscc
if (-not $Iscc) {
    throw "未找到 Inno Setup 6 的 ISCC.exe。请先安装：winget install --id JRSoftware.InnoSetup -e"
}

$Pack = Join-Path $Root "scripts\pack-windows.ps1"
& $Pack
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$Dist = Join-Path $Root "dist\coolrs"
foreach ($name in @("coolrs.exe", "ffmpeg.exe", "PawnIO_setup.exe", "LICENSE", "FFMPEG-NOTICE.txt", "GPL-3.0.txt", "GPL-2.0.txt", "FFMPEG-BUILD.txt", "PAWNIO-NOTICE.txt", "LGPL-2.1.txt", "coolrs.ico")) {
    $path = Join-Path $Dist $name
    if (-not (Test-Path -LiteralPath $path)) {
        throw "发布目录缺少 $name。安装包需要主程序和随包 FFmpeg。"
    }
}

$Version = "0.1.0"
$CargoToml = Get-Content -LiteralPath (Join-Path $Root "Cargo.toml") -Raw
if ($CargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
    $Version = $Matches[1]
}

Write-Host "==> ISCC $Iscc"
& $Iscc "/DMyAppVersion=$Version" (Join-Path $Root "installer\coolrs.iss")
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$Setup = Join-Path $Root "dist\CoolRS-Setup-$Version.exe"
if (-not (Test-Path -LiteralPath $Setup)) {
    throw "安装包未生成: $Setup"
}

Write-Host "==> 安装包: $Setup"
Get-Item -LiteralPath $Setup | Format-Table Name, Length, LastWriteTime
