# 随包 PawnIO

本目录保留 CPU 温度模块、许可说明，以及官方安装包。`PawnIO_setup.exe` **不要提交到 Git**。

发布 Windows 包时，把官方 PawnIO 2.2.0 安装包放到本目录：

```
vendor/pawnio/PawnIO_setup.exe
```

来源：

```
https://github.com/namazso/PawnIO.Setup/releases/download/2.2.0/PawnIO_setup.exe
```

SHA-256：

```
1F519A22E47187F70A1379A48CA604981C4FCF694F4E65B734AAA74A9FBA3032
```

`pack-windows.ps1` 若发现文件缺失，会按上面的地址下载并核对哈希和签名，再复制到 `dist/coolrs/`。安装 CoolRS 时只把这个文件放到程序目录，不会安装驱动。用户在设置里打开特权服务并确认管理员权限后，才会运行随包安装程序。
