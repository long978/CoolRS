# 随包 FFmpeg

本目录只保留说明。`ffmpeg.exe`、压缩包和其他二进制**不要提交到 Git**。

发布 Windows 包时，把 **ffmpeg.exe**（建议 essentials / GPL static，约 80–120MB）放到本目录：

```
vendor/ffmpeg/ffmpeg.exe
```

然后运行仓库根目录：

```powershell
.\scripts\pack-windows.ps1
.\scripts\build-installer.ps1
```

`pack-windows.ps1` 会生成 `dist/coolrs/`，其中包含：

- `coolrs.exe`
- `ffmpeg.exe`（与主程序同目录，运行时优先使用，无需用户再下载）

`build-installer.ps1` 会再生成 `dist/CoolRS-Setup-<版本>.exe`，把上述文件装到 `%LOCALAPPDATA%\Programs\CoolRS`。

也可手动把 `ffmpeg.exe` 复制到安装目录，与 `coolrs.exe` 放在一起。

当前随包使用的是 Gyan FFmpeg 9.0.2 essentials（`9.0.2-essentials_build-www.gyan.dev`），按 GPLv3 或更新版本使用。这与 CoolRS 的 MIT 许可分开。

随包再分发时，安装包和 GitHub Release 需同时提供：

- `installer/GPL-3.0.txt`
- `installer/FFMPEG-NOTICE.txt`
- `installer/FFMPEG-BUILD.txt`
- 对应源码：https://github.com/FFmpeg/FFmpeg/tree/n9.0.2
- 该 Windows 构建页面：https://github.com/GyanD/codexffmpeg/releases/tag/9.0.2
