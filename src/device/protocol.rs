//! LM-Series USB 协议（bulk OUT）。
//!
//! 来源（社区）：
//! - https://github.com/zazazaxky-m/deepcool-lcd/blob/main/docs/PROTOCOL.md
//! - https://github.com/daedlock/deepcool-lm
//!
//! 设备：VID:PID `3633:0026`，320×240 RGB565 LE，endpoint `0x01`。

pub const VID: u16 = 0x3633;
pub const PID_LM: u16 = 0x0026;
pub const OUT_EP: u8 = 0x01;
pub const INTERFACE: u8 = 0;

pub const WIDTH: usize = 320;
pub const HEIGHT: usize = 240;
pub const FRAME_BYTES: usize = WIDTH * HEIGHT * 2; // 153_600

/// CRC-16/XMODEM（poly 0x1021, init 0, no reflect, no xorout）
pub fn crc16_xmodem(data: &[u8]) -> u16 {
    let mut crc: u16 = 0;
    for &byte in data {
        crc ^= (byte as u16) << 8;
        for _ in 0..8 {
            if crc & 0x8000 != 0 {
                crc = (crc << 1) ^ 0x1021;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

pub fn build_packet(payload: &[u8]) -> Vec<u8> {
    let len = payload.len() as u16;
    let crc = crc16_xmodem(payload);
    let mut pkt = Vec::with_capacity(1 + 2 + payload.len() + 2);
    pkt.push(0xaa);
    pkt.extend_from_slice(&len.to_le_bytes());
    pkt.extend_from_slice(payload);
    pkt.extend_from_slice(&crc.to_le_bytes());
    pkt
}

pub fn cmd_init() -> Vec<u8> {
    build_packet(&[0x09])
}

pub fn cmd_brightness(level: u16) -> Vec<u8> {
    let level = level.clamp(10, 100);
    let mut payload = vec![0x06, 0x03];
    payload.extend_from_slice(&level.to_le_bytes());
    build_packet(&payload)
}

/// 屏开关 toggle（不可读回状态）。勿在运行时自动发送，误拨会导致息屏难恢复。
#[allow(dead_code)]
pub fn cmd_zen_toggle() -> Vec<u8> {
    build_packet(&[0x03, 0x00, 0x00, 0x00])
}

pub fn cmd_frame_header() -> Vec<u8> {
    let size = FRAME_BYTES as u32;
    let mut payload = vec![0x00, 0x01];
    payload.extend_from_slice(&size.to_le_bytes());
    payload.extend_from_slice(&300u16.to_le_bytes()); // trailing 0x2c 0x01
    build_packet(&payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_packet_matches_capture() {
        assert_eq!(cmd_init(), vec![0xaa, 0x01, 0x00, 0x09, 0x29, 0x91]);
    }

    #[test]
    fn brightness_97_matches_capture() {
        assert_eq!(
            cmd_brightness(97),
            vec![0xaa, 0x04, 0x00, 0x06, 0x03, 0x61, 0x00, 0xd2, 0x46]
        );
    }

    #[test]
    fn frame_header_matches_capture() {
        assert_eq!(
            cmd_frame_header(),
            vec![0xaa, 0x08, 0x00, 0x00, 0x01, 0x00, 0x58, 0x02, 0x00, 0x2c, 0x01, 0xbc, 0x11]
        );
    }
}
