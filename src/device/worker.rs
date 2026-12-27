//! 后台设备线程：数字模式 / 多媒体模式推帧。

use super::media::{
    build_playlist, collect_still_playlist, playlist_signature, MediaPlayer,
};
use super::protocol::FRAME_BYTES;
use super::render::{render_digital, Framebuffer};
use super::status_file::RuntimeStatus;
use super::usb::LmUsb;
use super::{LmDeviceState, LmMode};
use crate::monitor::SystemSnapshot;
use crate::settings::TempUnit;
use parking_lot::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct DeviceStatus {
    pub connected: bool,
    pub last_error: Option<String>,
    /// 累计推送帧（内部统计；UI 展示用瞬时 FPS）
    pub frames_sent: u64,
    /// 近一秒推送速率
    pub push_fps: f32,
}

impl Default for DeviceStatus {
    fn default() -> Self {
        Self {
            connected: false,
            last_error: None,
            frames_sent: 0,
            push_fps: 0.0,
        }
    }
}

pub struct DeviceWorker {
    pub status: Arc<RwLock<DeviceStatus>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl DeviceWorker {
    pub fn start(
        state: Arc<RwLock<LmDeviceState>>,
        snapshot: Arc<RwLock<SystemSnapshot>>,
        temp_unit: Arc<RwLock<TempUnit>>,
    ) -> Self {
        let status = Arc::new(RwLock::new(DeviceStatus::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let status_t = Arc::clone(&status);
        let stop_t = Arc::clone(&stop);

        let handle = thread::Builder::new()
            .name("lm-usb".into())
            .spawn(move || worker_loop(state, status_t, snapshot, temp_unit, stop_t))
            .ok();

        Self {
            status,
            stop,
            handle,
        }
    }

    /// 仅置停止标志，不阻塞等待（退出路径用，避免 USB/FFmpeg 卡住拖死托盘）。
    pub fn request_stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    pub fn shutdown(&mut self) {
        self.request_stop();
        if let Some(h) = self.handle.take() {
            // 最多等一会儿；超时则放弃 join，随进程退出回收
            let (tx, rx) = std::sync::mpsc::channel();
            thread::spawn(move || {
                let _ = h.join();
                let _ = tx.send(());
            });
            let _ = rx.recv_timeout(Duration::from_millis(800));
        }
    }
}

impl Drop for DeviceWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn worker_loop(
    state: Arc<RwLock<LmDeviceState>>,
    status: Arc<RwLock<DeviceStatus>>,
    snapshot: Arc<RwLock<SystemSnapshot>>,
    temp_unit: Arc<RwLock<TempUnit>>,
    stop: Arc<AtomicBool>,
) {
    let mut usb: Option<LmUsb> = None;
    let mut fb = Framebuffer::new();
    let mut media_out = vec![0u8; FRAME_BYTES];
    let mut last_sent = vec![0u8; FRAME_BYTES];
    let mut have_last_sent = false;
    let mut last_force_send = Instant::now();
    let mut player = MediaPlayer::new();
    let mut backoff_ms = 1000u64;
    let mut last_cfg_check = Instant::now();
    let mut last_status_write = Instant::now();
    let mut media_note: Option<String> = None;
    let mut fps_window_start = Instant::now();
    let mut fps_window_frames = 0u64;
    let mut applied_brightness: Option<u16> = None;

    while !stop.load(Ordering::Relaxed) {
        // 定期从磁盘热加载 UI 写入的配置
        if last_cfg_check.elapsed() >= Duration::from_millis(500) {
            last_cfg_check = Instant::now();
            let loaded = LmDeviceState::load();
            let mut st = state.write();
            let connected = st.connected;
            *st = loaded;
            st.connected = connected;
        }

        if usb.is_none() {
            match LmUsb::open() {
                Ok(dev) => {
                    {
                        let mut st = status.write();
                        st.connected = true;
                        st.last_error = None;
                    }
                    state.write().connected = true;
                    usb = Some(dev);
                    // 重连后强制重新下发亮度
                    applied_brightness = None;
                    backoff_ms = 1000;
                }
                Err(e) => {
                    {
                        let mut st = status.write();
                        st.connected = false;
                        st.last_error = Some(e.to_string());
                    }
                    state.write().connected = false;
                    thread::sleep(Duration::from_millis(backoff_ms.min(5000)));
                    backoff_ms = (backoff_ms + 500).min(5000);
                    continue;
                }
            }
        }

        let cfg = state.read().clone();
        let unit = *temp_unit.read();
        let snap = snapshot.read().clone();

        // 仅下发亮度。不发送开关屏（0x03）toggle：误拨会导致息屏且难恢复。
        if let Some(dev) = usb.as_mut() {
            let want_b = cfg.brightness.clamp(10, 100);
            if applied_brightness != Some(want_b) {
                if dev.set_brightness(want_b).is_ok() {
                    applied_brightness = Some(want_b);
                }
            }
        }

        let mut did_send = false;
        let (result, sleep_ms) = match cfg.mode {
            LmMode::Digital => {
                render_digital(&mut fb, &cfg, &snap, unit);
                did_send = true;
                (
                    usb.as_mut().unwrap().send_frame(&fb.pixels),
                    1000u64,
                )
            }
            LmMode::Multimedia => {
                let focus = cfg.focus_path.as_deref();
                let sig = playlist_signature(
                    &cfg.images,
                    &cfg.gifs,
                    &cfg.videos,
                    focus,
                    cfg.transition,
                    cfg.interval,
                    cfg.slideshow_epoch_ms,
                );
                if sig != player.signature() {
                    let frames = build_playlist(
                        &cfg.images,
                        &cfg.gifs,
                        &cfg.videos,
                        focus,
                        cfg.transition,
                    );
                    let start = if focus.is_some_and(|f| {
                        cfg.gifs.iter().any(|p| p == f) || cfg.videos.iter().any(|p| p == f)
                    }) {
                        0
                    } else {
                        let (_, paths) = collect_still_playlist(&cfg.images);
                        focus
                            .and_then(|f| paths.iter().position(|p| p == f))
                            .unwrap_or(0)
                    };
                    player.sync_playlist(
                        frames,
                        sig,
                        start,
                        cfg.interval,
                        cfg.slideshow_epoch_ms,
                    );
                    media_note = None;
                    have_last_sent = false;
                }

                if player.compose_into(&mut media_out, cfg.transition, cfg.interval) {
                    if let Some(err) = player.take_video_error() {
                        media_note = Some(err);
                    }
                    // 内容未变可跳过；静图也要定期刷新，否则部分屏会灭
                    let changed = !have_last_sent || media_out != last_sent;
                    let force = last_force_send.elapsed() >= Duration::from_millis(500);
                    let result = if changed || force {
                        last_sent.copy_from_slice(&media_out);
                        have_last_sent = true;
                        last_force_send = Instant::now();
                        did_send = true;
                        usb.as_mut().unwrap().send_frame(&media_out)
                    } else {
                        Ok(())
                    };
                    let sleep = player.suggested_sleep_ms(cfg.interval);
                    (result, sleep)
                } else {
                    // 合成失败时不要推黑帧，避免把屏刷灭
                    if have_last_sent {
                        did_send = true;
                        (
                            usb.as_mut().unwrap().send_frame(&last_sent),
                            50,
                        )
                    } else {
                        (Ok(()), 500)
                    }
                }
            }
        };

        match result {
            Ok(()) => {
                let mut st = status.write();
                if did_send {
                    st.frames_sent += 1;
                    fps_window_frames += 1;
                }
                st.last_error = None;
            }
            Err(e) => {
                {
                    let mut st = status.write();
                    st.connected = false;
                    st.last_error = Some(e.to_string());
                }
                state.write().connected = false;
                usb = None;
            }
        }

        let fps_elapsed = fps_window_start.elapsed();
        if fps_elapsed >= Duration::from_secs(1) {
            let fps = fps_window_frames as f32 / fps_elapsed.as_secs_f32();
            status.write().push_fps = fps;
            fps_window_start = Instant::now();
            fps_window_frames = 0;
        }

        if last_status_write.elapsed() >= Duration::from_millis(400) {
            last_status_write = Instant::now();
            let snap = status.read().clone();
            RuntimeStatus::from_device(&snap, media_note.clone()).save();
        }

        thread::sleep(Duration::from_millis(sleep_ms));
    }
}
