//! LM-Series USB 传输层（rusb bulk）。

use super::protocol::{
    self, cmd_brightness, cmd_frame_header, cmd_init, FRAME_BYTES, INTERFACE, OUT_EP, PID_LM, VID,
};
use rusb::{Context, DeviceHandle, Direction, TransferType, UsbContext};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_millis(5000);

#[derive(Debug)]
pub enum UsbError {
    NoDevice,
    Open(String),
    Transfer(String),
}

impl std::fmt::Display for UsbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoDevice => write!(f, "未找到 LM-Series (3633:0026)"),
            Self::Open(s) | Self::Transfer(s) => write!(f, "{s}"),
        }
    }
}

pub struct LmUsb {
    handle: DeviceHandle<Context>,
    ep_out: u8,
}

impl LmUsb {
    pub fn open() -> Result<Self, UsbError> {
        let ctx = Context::new().map_err(|e| UsbError::Open(e.to_string()))?;
        let devices = ctx.devices().map_err(|e| UsbError::Open(e.to_string()))?;

        for device in devices.iter() {
            let desc = match device.device_descriptor() {
                Ok(d) => d,
                Err(_) => continue,
            };
            if desc.vendor_id() != VID || desc.product_id() != PID_LM {
                continue;
            }

            let handle = device
                .open()
                .map_err(|e| UsbError::Open(format!("打开设备失败: {e}（Windows 可能需 WinUSB/Zadig）")))?;

            // 尽力解除内核/旧驱动占用
            let _ = handle.set_auto_detach_kernel_driver(true);
            let _ = handle.claim_interface(INTERFACE);

            let ep_out = find_bulk_out(&handle).unwrap_or(OUT_EP);
            let mut lm = Self { handle, ep_out };
            lm.init()?;
            return Ok(lm);
        }

        Err(UsbError::NoDevice)
    }

    fn init(&mut self) -> Result<(), UsbError> {
        // 只发 init；亮度由 worker 按 device.json 下发，避免先写 70 再被覆盖造成「滑条没用」错觉
        self.write(&cmd_init())?;
        Ok(())
    }

    pub fn set_brightness(&mut self, level: u16) -> Result<(), UsbError> {
        self.write(&cmd_brightness(level))
    }

    /// 下发一帧 RGB565 LE framebuffer（必须恰好 153600 字节）。
    pub fn send_frame(&mut self, rgb565: &[u8]) -> Result<(), UsbError> {
        if rgb565.len() != FRAME_BYTES {
            return Err(UsbError::Transfer(format!(
                "帧大小错误: {} != {}",
                rgb565.len(),
                FRAME_BYTES
            )));
        }
        self.write(&cmd_frame_header())?;
        self.write(rgb565)?;
        Ok(())
    }

    fn write(&mut self, data: &[u8]) -> Result<(), UsbError> {
        let n = self
            .handle
            .write_bulk(self.ep_out, data, TIMEOUT)
            .map_err(|e| UsbError::Transfer(e.to_string()))?;
        if n != data.len() {
            return Err(UsbError::Transfer(format!(
                "USB 短写: {n}/{} bytes",
                data.len()
            )));
        }
        Ok(())
    }
}

fn find_bulk_out<T: UsbContext>(handle: &DeviceHandle<T>) -> Option<u8> {
    let device = handle.device();
    let config = device.active_config_descriptor().ok()?;
    for interface in config.interfaces() {
        for desc in interface.descriptors() {
            for ep in desc.endpoint_descriptors() {
                if ep.direction() == Direction::Out && ep.transfer_type() == TransferType::Bulk {
                    return Some(ep.address());
                }
            }
        }
    }
    let _ = protocol::OUT_EP;
    None
}
