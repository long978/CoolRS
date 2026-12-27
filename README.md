# CoolRS

CoolRS 是非官方的轻量 DeepCool LM-Series 控制端，与 DeepCool 无关联。`DeepCool`、`LM-Series`、`DeepCreative` 是其权利人的商标或产品名，这里只用来说明兼容硬件和对照对象。

用 Rust 编写：页面结构参考 DeepCreative，视觉偏 Argus 深色数据面板。目标是把官方 Electron 客户端常见的 **~300MB 内存 / 持续 CPU** 压下来。

## 为什么更轻

| | 官方 DeepCool.exe | CoolRS |
|---|---|---|
| 运行时 | Electron（多进程） | **托盘 daemon** + 按需 UI 子进程 |
| 关窗后 | 仍占数百 MB | 只留 daemon（无 OpenGL/字体） |
| LCD 推送 | 应用内轮询 | 数字模式约 1 FPS；多媒体跟 GIF / 视频帧率 |
| 协议 | 闭源 | 社区 USB bulk |

默认启动 = 托盘常驻；`--ui` = 仅界面。关掉窗口不会退出托盘。手动打开或安装后勾选运行时，会弹出托盘通知，说明程序已在托盘运行。开机自启不弹这个通知。

## 功能

- 数字仪表盘 / 电脑配置 / 设备列表 / LM-Series 详情 / 设置
- CPU 温度：设置页可开关本机特权服务，由该服务通过随包 PawnIO 读取处理器温度。主程序仍以普通权限运行
- LM-Series：数字模式，以及多媒体模式（图片、GIF、视频）
- USB：`3633:0026`，320×240 RGB565（见 `docs/SOURCES.md`）
- 配置、媒体和运行状态写在 `%APPDATA%\coolrs\`

## 运行

```bash
cargo run --release
```

上面这条命令只启动托盘 daemon。打开界面：从托盘选择「显示界面」，或再运行：

```bash
cargo run --release -- --ui
```

无设备时 UI 仍可预览；插入 LM-Series 后后台线程会自动枚举并推帧。

### 视频（导入转 `.dcvid`）

- **导入/编辑**时需要 FFmpeg（裁剪、时间轴、转码）。
- **确认后**烘焙为 `.dcvid`（320×240 RGB565，帧率跟原片、上限 60fps）；之后播放与预览**不再依赖 FFmpeg**。
- 开发：把 `ffmpeg.exe` 放到 `vendor/ffmpeg/` 或 PATH。这些二进制不进入 Git 仓库，说明见 `vendor/ffmpeg/README.md`。
- 发布可用 `.\scripts\pack-windows.ps1` 把转码用 FFmpeg 放进 `dist\coolrs\`（仅导入需要）。
- 安装包用 `.\scripts\build-installer.ps1` 生成 `dist\CoolRS-Setup-<版本>.exe`。需要 [Inno Setup 6](https://jrsoftware.org/isinfo.php)。安装为当前用户，默认目录 `%LOCALAPPDATA%\Programs\CoolRS`，无需管理员。
- 安装包会带上官方 PawnIO 2.2.0 安装程序，大约 3.3 MB。安装 CoolRS 时只复制这个文件，不安装驱动。读取 CPU 温度时，在设置页打开特权服务并确认管理员权限即可，不必再下载。关闭开关只停止服务，不删除服务。退出 CoolRS 时特权服务也会一起停，下次启动再拉起。特权服务没开且读不到温度时，界面会提示去设置开启。主程序本身不要求管理员。

### Windows USB 注意

若打不开设备，多半是官方驱动占用了接口。可用 Zadig 为 `DC LM-Series` 安装 **WinUSB**（与官方软件互斥）。

## 协议致谢

USB 命令与 CRC 来自 [deepcool-lcd](https://github.com/zazazaxky-m/deepcool-lcd) / [deepcool-lm](https://github.com/daedlock/deepcool-lm) 的公开逆向文档。

## 项目地址

https://github.com/long978/CoolRS

## 许可证

本项目以 [MIT](LICENSE) 发布。FFmpeg 若随发行包提供，按其自身许可使用，与本仓库 MIT 分开。

Windows 安装包发布在 [GitHub Releases](https://github.com/long978/CoolRS/releases)。随包 `ffmpeg.exe` 是 Gyan 的 GPLv3 构建；安装目录和 Release 中同时提供 `GPL-3.0.txt`、`FFMPEG-NOTICE.txt`、`FFMPEG-BUILD.txt`，以及对应的 FFmpeg 源码获取方式。
