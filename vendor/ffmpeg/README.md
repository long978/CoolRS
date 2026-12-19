# 随包 FFmpeg

本目录只保留说明。`ffmpeg.exe`、压缩包和其他二进制**不要提交到 Git**。

发布 Windows 包时，把 **ffmpeg.exe**（建议 essentials / GPL static，约 80–120MB）放到本目录：

```
vendor/ffmpeg/ffmpeg.exe
```

然后运行仓库根目录：

```powershell
.\scripts\pack-windows.ps1
```

会生成 `dist/coolrs/`，其中包含：

- `coolrs.exe`
- `ffmpeg.exe`（与主程序同目录，运行时优先使用，无需用户再下载）

也可手动把 `ffmpeg.exe` 复制到安装目录，与 `coolrs.exe` 放在一起。

FFmpeg 发行包按其自身许可使用（常见为 GPL / LGPL，取决于你下载的构建）。这与 CoolRS 的 MIT 许可分开；随包再分发时请同时保留 FFmpeg 的许可与对应源码获取方式。
