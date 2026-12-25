# 协议与数据来源

CoolRS 是非官方项目，与 DeepCool 无关联。文中的 DeepCool、DeepCreative、LM-Series 仅用于说明兼容硬件和对照对象。

官方 DeepCool / DeepCreative 是 **Electron** 应用，常见占用约 300MB+ 专用工作集、持续 ~1% CPU 与高上下文切换。本项目用原生 Rust + 低频采样，目标是把常驻开销压到同一数量级以下。

## LM-Series LCD（本仓库主路径）

| 项 | 值 |
|---|---|
| VID:PID | `3633:0026` |
| 传输 | USB Bulk OUT `0x01` |
| 分辨率 | 320×240，RGB565 little-endian |
| 帧大小 | 153 600 字节 |

协议文档（社区）：

- [zazazaxky-m/deepcool-lcd PROTOCOL.md](https://github.com/zazazaxky-m/deepcool-lcd/blob/main/docs/PROTOCOL.md)
- [daedlock/deepcool-lm](https://github.com/daedlock/deepcool-lm)（原始抓包驱动）
- [Nk-YMZ/deepcool-lm](https://github.com/Nk-YMZ/deepcool-lm)（中文 fork / AMD 传感器）

命令帧格式：`AA | len(LE16) | payload | CRC16-XMODEM(LE16)`，然后整帧 bulk 写出。

## 其他 DeepCool 线（后续可扩展）

| 产品线 | VID:PID 示例 | 参考 |
|---|---|---|
| Digital 数显（AK400 等） | `3633:0001` … | [Nortank12/deepcool-digital-linux](https://github.com/Nortank12/deepcool-digital-linux)（Rust + hidapi） |
| MYSTIQUE | `3633:0009` | [a7ex-turcan/deephack](https://github.com/a7ex-turcan/deephack)、[mymymy1303/qt-deepcool](https://github.com/mymymy1303/qt-deepcool) |

## 传感器数据

| 数据 | 当前来源 | 说明 |
|---|---|---|
| CPU 负载 / 频率 / 内存 / 磁盘 / 网络 | `sysinfo` | 保持 |
| CPU 功耗 | Windows PDH `Energy Meter` 封装功耗 | 本机 `RAPL_Package0_PKG`，单位毫瓦 |
| CPU 温度 | AMD `Platform.dll` 的 `GetRmCpuParameters`；APU 另试 ADL `TEMPERATURE_CPU` | 驱动 `AMDRyzenMasterDriver` 拒绝非管理员访问。读不到时显示 —，不再估算 |
| GPU 负载 / 频率 / 温度 / 功耗 / 显存 | AMD ADL、NVIDIA NVML、Intel IGCL | 按界面显示的显卡型号选后端。AMD 优先 PMLog，缺失时回退 Overdrive 5/6；温度用边缘温度，独显功耗用整卡功耗。NVIDIA 走 NVML。Intel 走 `ControlLib.dll` 的遥测、显存模块和能量计数；核显不把封装能量当成 GPU 功耗。厂商库缺项时，负载和已用显存回退 PDH，总显存回退注册表 |
| CPU 温度备选 | HWiNFO、Core Temp 共享内存 | 仅当这些程序正在运行时读取 |

## 低占用策略

1. **双进程**：托盘 daemon 常驻；`--ui` 按需拉起，关窗即退。
2. **USB 线程**：数字模式约 1 Hz 推帧；多媒体模式跟随 GIF / `.dcvid` 帧间隔。系统采样 1 Hz。
3. **Release 优化**：`opt-level = "z"`、LTO、strip、abort。
4. **字体**：仅 UI 进程加载较小的 `simhei.ttf`。
5. Windows 访问 `3633:0026` 时，若官方驱动独占接口，需用 [Zadig](https://zadig.akeo.ie/) 换成 WinUSB（与官方软件互斥）。
6. 配置与媒体目录：`%APPDATA%\coolrs\`。
