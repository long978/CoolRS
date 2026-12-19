//! 视频：对齐 OpenCreative —— UI 只登记路径；daemon 用 FFmpeg 边播边解。

use super::media::{ensure_media_dir, Rgb565Frame};
use super::protocol::{FRAME_BYTES, HEIGHT, WIDTH};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use super::crop::VideoEdit;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const MAGIC: &[u8; 8] = b"DCVID1\0\0";
const HEADER_LEN: u64 = 24;
/// 烘焙/预览帧率上限；跟原片走，超过则压到此值。
pub const MAX_VIDEO_FPS: u32 = 60;
/// 探测失败时的回退帧率。
pub const DEFAULT_VIDEO_FPS: u32 = 30;

pub fn clamp_video_fps(fps: f64) -> u32 {
    if !fps.is_finite() || fps < 1.0 {
        return DEFAULT_VIDEO_FPS;
    }
    (fps.round() as u32).clamp(1, MAX_VIDEO_FPS)
}
const BUFFER: usize = 4;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 已转码的视频剪辑
#[derive(Clone, Debug)]
pub struct DcVidClip {
    pub path: PathBuf,
    pub frame_count: u32,
    pub delay_ms: u32,
}

impl DcVidClip {
    pub fn open(path: &Path) -> Result<Self, String> {
        let mut f = File::open(path).map_err(|e| e.to_string())?;
        let mut magic = [0u8; 8];
        f.read_exact(&mut magic).map_err(|e| e.to_string())?;
        if &magic != MAGIC {
            return Err("不是有效的 .dcvid".into());
        }
        let mut buf = [0u8; 16];
        f.read_exact(&mut buf).map_err(|e| e.to_string())?;
        let w = u32::from_le_bytes(buf[0..4].try_into().unwrap());
        let h = u32::from_le_bytes(buf[4..8].try_into().unwrap());
        let frame_count = u32::from_le_bytes(buf[8..12].try_into().unwrap());
        let delay_ms = u32::from_le_bytes(buf[12..16].try_into().unwrap());
        if w != WIDTH as u32 || h != HEIGHT as u32 || frame_count == 0 {
            return Err(format!(".dcvid 尺寸/帧数异常 {w}x{h} ×{frame_count}"));
        }
        Ok(Self {
            path: path.to_path_buf(),
            frame_count,
            delay_ms: delay_ms.max(20),
        })
    }

    pub fn delay(&self) -> Duration {
        Duration::from_millis(self.delay_ms as u64)
    }

    pub fn read_frame(&self, index: u32, out: &mut [u8]) -> Result<(), String> {
        if index >= self.frame_count {
            return Err("帧索引越界".into());
        }
        read_dcvid_frame(&self.path, index, out)
    }

    pub fn preview_frame(&self) -> Result<Rgb565Frame, String> {
        let mut pixels = vec![0u8; FRAME_BYTES];
        self.read_frame(0, &mut pixels)?;
        Ok(Rgb565Frame {
            pixels,
            delay: Some(self.delay()),
        })
    }
}

pub fn is_dcvid(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("dcvid"))
        .unwrap_or(false)
}

pub fn read_dcvid_frame(path: &Path, index: u32, out: &mut [u8]) -> Result<(), String> {
    let mut f = File::open(path).map_err(|e| e.to_string())?;
    read_dcvid_frame_at(&mut f, index, out)
}

/// 已打开文件上读帧（避免每帧重新 open）。
pub fn read_dcvid_frame_at(file: &mut File, index: u32, out: &mut [u8]) -> Result<(), String> {
    if out.len() != FRAME_BYTES {
        return Err("帧缓冲大小错误".into());
    }
    let offset = HEADER_LEN + index as u64 * FRAME_BYTES as u64;
    file.seek(SeekFrom::Start(offset))
        .map_err(|e| e.to_string())?;
    file.read_exact(out).map_err(|e| e.to_string())
}

fn ffmpeg_bin_dir() -> PathBuf {
    crate::paths::config_dir().join("bin")
}

fn user_data_ffmpeg() -> PathBuf {
    let mut p = ffmpeg_bin_dir().join("ffmpeg");
    if cfg!(windows) {
        p.set_extension("exe");
    }
    p
}

/// 安装包/发布目录：与 coolrs.exe 同级，或同级 bin/。
fn install_dir_ffmpeg_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(mut exe) = std::env::current_exe() {
        exe.pop();
        #[cfg(windows)]
        {
            out.push(exe.join("ffmpeg.exe"));
            out.push(exe.join("bin").join("ffmpeg.exe"));
        }
        #[cfg(not(windows))]
        {
            out.push(exe.join("ffmpeg"));
            out.push(exe.join("bin").join("ffmpeg"));
        }
    }
    // 开发时：仓库 vendor/ffmpeg/
    out.push(PathBuf::from("vendor/ffmpeg/ffmpeg.exe"));
    out.push(PathBuf::from("vendor/ffmpeg/ffmpeg"));
    out
}

fn ffmpeg_on_path() -> bool {
    let mut cmd = Command::new("ffmpeg");
    cmd.arg("-version");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// 优先级：安装目录旁 → sidecar → 用户目录 → PATH
pub fn find_ffmpeg() -> Option<PathBuf> {
    for p in install_dir_ffmpeg_candidates() {
        if p.is_file() {
            return Some(p);
        }
    }
    if let Ok(path) = ffmpeg_sidecar::paths::sidecar_path() {
        if path.is_file() {
            return Some(path);
        }
    }
    let user = user_data_ffmpeg();
    if user.is_file() {
        return Some(user);
    }
    if ffmpeg_on_path() {
        return Some(PathBuf::from("ffmpeg"));
    }
    None
}

fn ffmpeg_missing_hint() -> String {
    format!(
        "未找到 FFmpeg。发布包应自带 ffmpeg.exe（与 coolrs.exe 同目录）。\n也可放到：{}",
        user_data_ffmpeg()
            .parent()
            .map(|p| p.display().to_string())
            .unwrap_or_default()
    )
}

/// 解析可用的 ffmpeg；仅在真正解码时调用。缺失时会尝试下载（可能较慢）。
pub fn ensure_ffmpeg() -> Result<PathBuf, String> {
    if let Some(p) = find_ffmpeg() {
        return Ok(p);
    }
    // 仅回落到用户目录；正式安装包应已自带 ffmpeg，一般走不到下载
    let dest = user_data_ffmpeg();
    download_ffmpeg(&dest)?;
    find_ffmpeg().ok_or_else(ffmpeg_missing_hint)
}

fn download_ffmpeg(dest_exe: &Path) -> Result<(), String> {
    let bin_dir = ffmpeg_bin_dir();
    fs::create_dir_all(&bin_dir).map_err(|e| e.to_string())?;
    let zip_path = bin_dir.join("ffmpeg-release-essentials.zip");
    // 清掉失败留下的 0 字节包
    if zip_path
        .metadata()
        .map(|m| m.len() < 1_000_000)
        .unwrap_or(false)
    {
        let _ = fs::remove_file(&zip_path);
    }

    // gyan 有时会返回空/跳转失败；备选 GitHub BtbN 构建
    let urls = [
        "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip",
        "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-win64-gpl-shared.zip",
    ];

    let mut downloaded = false;
    for url in urls {
        let _ = fs::remove_file(&zip_path);
        let status = {
            let mut cmd = Command::new("curl.exe");
            cmd.args([
                "-L",
                "-f",
                "--retry",
                "2",
                "--retry-delay",
                "1",
                "--connect-timeout",
                "15",
                "--max-time",
                "120",
                "-o",
                zip_path.to_str().unwrap_or("ffmpeg.zip"),
                url,
            ]);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(CREATE_NO_WINDOW);
            }
            cmd.status()
                .map_err(|e| format!("下载 FFmpeg 失败（需 curl）: {e}"))?
        };
        let ok_size = fs::metadata(&zip_path)
            .map(|m| m.len() > 1_000_000)
            .unwrap_or(false);
        if status.success() && ok_size {
            downloaded = true;
            break;
        }
        let _ = fs::remove_file(&zip_path);
    }
    if !downloaded {
        return Err(ffmpeg_missing_hint());
    }

    let unpack = bin_dir.join("ffmpeg_unpack");
    let _ = fs::remove_dir_all(&unpack);
    fs::create_dir_all(&unpack).map_err(|e| e.to_string())?;

    let zip_lit = zip_path.to_string_lossy().replace('\'', "''");
    let unpack_lit = unpack.to_string_lossy().replace('\'', "''");
    let ps = format!(
        "Expand-Archive -LiteralPath '{zip_lit}' -DestinationPath '{unpack_lit}' -Force"
    );
    let status = {
        let mut cmd = Command::new("powershell.exe");
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", &ps]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        cmd.status().map_err(|e| format!("解压失败: {e}"))?
    };
    if !status.success() {
        return Err("解压 FFmpeg 压缩包失败".into());
    }

    let found = find_ffmpeg_exe(&unpack).ok_or_else(|| "压缩包内未找到 ffmpeg.exe".to_string())?;
    if let Some(parent) = dest_exe.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::copy(&found, dest_exe).map_err(|e| e.to_string())?;
    let _ = fs::remove_file(&zip_path);
    let _ = fs::remove_dir_all(&unpack);
    Ok(())
}

fn find_ffmpeg_exe(dir: &Path) -> Option<PathBuf> {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let entries = fs::read_dir(&d).ok()?;
        for ent in entries.flatten() {
            let p = ent.path();
            if p.is_dir() {
                stack.push(p);
            } else if p
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.eq_ignore_ascii_case("ffmpeg.exe"))
                .unwrap_or(false)
            {
                return Some(p);
            }
        }
    }
    None
}

fn rgb24_to_rgb565(rgb: &[u8], out: &mut [u8]) {
    for i in 0..(WIDTH * HEIGHT) {
        let r = rgb[i * 3];
        let g = rgb[i * 3 + 1];
        let b = rgb[i * 3 + 2];
        let c = (((r as u16) >> 3) << 11) | (((g as u16) >> 2) << 5) | ((b as u16) >> 3);
        out[i * 2] = (c & 0xff) as u8;
        out[i * 2 + 1] = (c >> 8) as u8;
    }
}

fn apply_no_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let _ = cmd;
}

/// 后台 FFmpeg 解码流（OpenCreative 同款：sync_channel 缓冲若干帧）。
pub struct VideoStream {
    child: Child,
    rx: Receiver<Vec<u8>>,
    ended: Arc<AtomicBool>,
    path: PathBuf,
    frame_time: Duration,
}

fn video_vf(path: &Path, fps: Option<u32>) -> String {
    let base = if let Some(edit) = super::crop::load_video_edit(path) {
        edit.rect().ffmpeg_vf()
    } else {
        format!(
            "scale={WIDTH}:{HEIGHT}:force_original_aspect_ratio=increase,crop={WIDTH}:{HEIGHT},setsar=1"
        )
    };
    match fps {
        Some(f) => format!("fps={f},{base}"),
        None => base,
    }
}

/// 只读容器头解析 Duration（不解码画面，通常 <100ms）。
pub fn probe_duration_secs(path: &Path) -> Result<f64, String> {
    Ok(probe_video_meta(path)?.0)
}

/// `(duration_secs, fps)`；一次 `ffmpeg -i`，不解码画面。
pub fn probe_video_meta(path: &Path) -> Result<(f64, f64), String> {
    let ffmpeg = find_ffmpeg().ok_or_else(ffmpeg_missing_hint)?;
    let mut cmd = Command::new(&ffmpeg);
    apply_no_window(&mut cmd);
    let out = cmd
        .args(["-hide_banner", "-i"])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| e.to_string())?;
    let err = String::from_utf8_lossy(&out.stderr);
    let duration = parse_duration_from_ffmpeg(&err).unwrap_or(0.0);
    let fps = parse_fps_from_ffmpeg(&err).unwrap_or(DEFAULT_VIDEO_FPS as f64);
    if duration <= 0.0 && parse_duration_from_ffmpeg(&err).is_none() {
        return Err("无法读取视频信息".into());
    }
    Ok((duration, fps))
}

fn parse_duration_from_ffmpeg(stderr: &str) -> Option<f64> {
    let key = "Duration: ";
    let i = stderr.find(key)?;
    let rest = &stderr[i + key.len()..];
    let token = rest.split([',', ' ']).next()?;
    let parts: Vec<&str> = token.split(':').collect();
    if parts.len() != 3 {
        return None;
    }
    let h: f64 = parts[0].parse().ok()?;
    let m: f64 = parts[1].parse().ok()?;
    let s: f64 = parts[2].parse().ok()?;
    Some(h * 3600.0 + m * 60.0 + s)
}

/// 从 `Stream #0:0: Video: ... 30 fps, 30 tbr` 取帧率，优先 `fps` 再 `tbr`。
fn parse_fps_from_ffmpeg(stderr: &str) -> Option<f64> {
    for line in stderr.lines() {
        if !line.contains("Video:") {
            continue;
        }
        if let Some(v) = parse_rate_token(line, " fps") {
            return Some(v);
        }
        if let Some(v) = parse_rate_token(line, " tbr") {
            return Some(v);
        }
    }
    None
}

fn parse_rate_token(line: &str, suffix: &str) -> Option<f64> {
    let lower = line.to_ascii_lowercase();
    let suf = suffix.trim().to_ascii_lowercase();
    // 找 "29.97 fps" / "30 fps"
    let mut best: Option<f64> = None;
    for (i, _) in lower.match_indices(&suf) {
        let before = &lower[..i];
        let num: String = before
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        if let Ok(v) = num.parse::<f64>() {
            if v.is_finite() && v >= 1.0 && v <= 240.0 {
                best = Some(v);
            }
        }
    }
    best
}

impl VideoStream {
    pub fn open(path: &Path) -> Result<Self, String> {
        let ffmpeg = ensure_ffmpeg()?;
        let (duration, src_fps) = probe_video_meta(path).unwrap_or((0.0, DEFAULT_VIDEO_FPS as f64));
        let fps = clamp_video_fps(src_fps);
        let frame_time = Duration::from_secs(1) / fps;
        let vf = video_vf(path, Some(fps));
        let edit = super::crop::load_video_edit(path);
        let need_trim = edit.is_some_and(|e| e.start > 0.001 || e.end < 0.999);

        let mut cmd = Command::new(&ffmpeg);
        apply_no_window(&mut cmd);
        cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-an"]);
        if need_trim {
            if let Some(edit) = edit {
                if duration > 0.05 {
                    let ss = edit.start_secs(duration);
                    let t = edit.duration_secs(duration);
                    cmd.args(["-ss", &format!("{ss:.3}"), "-t", &format!("{t:.3}")]);
                }
            }
        }
        let mut child = cmd
            .arg("-i")
            .arg(path)
            .args(["-vf", &vf, "-f", "rawvideo", "-pix_fmt", "rgb24", "pipe:1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("启动 FFmpeg 失败: {e}"))?;

        let mut stdout = child.stdout.take().ok_or("FFmpeg 无 stdout")?;
        let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(BUFFER);
        let ended = Arc::new(AtomicBool::new(false));
        let ended_t = Arc::clone(&ended);
        let expected = WIDTH * HEIGHT * 3;

        thread::Builder::new()
            .name("video-decode".into())
            .spawn(move || {
                let mut rgb = vec![0u8; expected];
                while stdout.read_exact(&mut rgb).is_ok() {
                    let mut frame = vec![0u8; FRAME_BYTES];
                    rgb24_to_rgb565(&rgb, &mut frame);
                    if tx.send(frame).is_err() {
                        break;
                    }
                }
                ended_t.store(true, Ordering::SeqCst);
            })
            .map_err(|e| format!("解码线程启动失败: {e}"))?;

        Ok(Self {
            child,
            rx,
            ended,
            path: path.to_path_buf(),
            frame_time,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn frame_time(&self) -> Duration {
        self.frame_time
    }

    pub fn default_frame_time() -> Duration {
        Duration::from_secs(1) / DEFAULT_VIDEO_FPS
    }

    pub fn try_next(&self) -> Option<Vec<u8>> {
        match self.rx.try_recv() {
            Ok(f) => Some(f),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => None,
        }
    }

    pub fn recv_timeout(&self, timeout: Duration) -> Option<Vec<u8>> {
        match self.rx.recv_timeout(timeout) {
            Ok(f) => Some(f),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => None,
        }
    }

    pub fn ended(&self) -> bool {
        self.ended.load(Ordering::SeqCst) && self.rx.try_recv().is_err()
    }
}

impl Drop for VideoStream {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// 导入时一次性转成 `.dcvid`（裁剪+时间裁切已烘焙）。
/// 之后播放/预览只读帧，**不再需要 FFmpeg**。
/// 单次最长烘焙 120 秒，避免文件过大。
pub fn bake_dcvid(src: &Path, edit: VideoEdit) -> Result<PathBuf, String> {
    if !src.is_file() {
        return Err("视频文件不存在".into());
    }
    let ffmpeg = find_ffmpeg().ok_or_else(ffmpeg_missing_hint)?;
    let edit = edit.clamp_trim();
    let (duration, src_fps) = probe_video_meta(src).unwrap_or((0.0, DEFAULT_VIDEO_FPS as f64));
    let fps = clamp_video_fps(src_fps);
    let ss = if duration > 0.05 {
        edit.start_secs(duration)
    } else {
        0.0
    };
    let t = if duration > 0.05 {
        edit.duration_secs(duration).min(120.0)
    } else {
        30.0_f64.min(120.0)
    };
    let vf = format!(
        "fps={fps},crop=iw*{:.6}:ih*{:.6}:iw*{:.6}:ih*{:.6},scale={WIDTH}:{HEIGHT},setsar=1",
        edit.w, edit.h, edit.x, edit.y
    );

    let dir = ensure_media_dir();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let dest = dir.join(format!("{stamp}.dcvid"));
    let tmp = dir.join(format!("{stamp}.dcvid.tmp"));

    let mut cmd = Command::new(&ffmpeg);
    apply_no_window(&mut cmd);
    let mut child = cmd
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-an",
            "-ss",
            &format!("{ss:.3}"),
            "-t",
            &format!("{t:.3}"),
            "-i",
        ])
        .arg(src)
        .args(["-vf", &vf, "-f", "rawvideo", "-pix_fmt", "rgb24", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("启动转码失败: {e}"))?;

    let mut stdout = child.stdout.take().ok_or("FFmpeg 无 stdout")?;
    let mut file = File::create(&tmp).map_err(|e| e.to_string())?;
    file.write_all(MAGIC).map_err(|e| e.to_string())?;
    file.write_all(&(WIDTH as u32).to_le_bytes())
        .map_err(|e| e.to_string())?;
    file.write_all(&(HEIGHT as u32).to_le_bytes())
        .map_err(|e| e.to_string())?;
    file.write_all(&0u32.to_le_bytes())
        .map_err(|e| e.to_string())?; // frame_count 占位
    let delay_ms = ((1000 + fps / 2) / fps).max(1);
    file.write_all(&delay_ms.to_le_bytes())
        .map_err(|e| e.to_string())?;

    let expected = WIDTH * HEIGHT * 3;
    let mut rgb = vec![0u8; expected];
    let mut count = 0u32;
    let max_frames = fps.saturating_mul(120);
    while count < max_frames && stdout.read_exact(&mut rgb).is_ok() {
        let mut frame = vec![0u8; FRAME_BYTES];
        rgb24_to_rgb565(&rgb, &mut frame);
        file.write_all(&frame).map_err(|e| e.to_string())?;
        count += 1;
    }
    let _ = child.kill();
    let _ = child.wait();

    if count == 0 {
        let _ = fs::remove_file(&tmp);
        return Err("转码未得到有效帧（请确认 FFmpeg 可用且视频可读）".into());
    }

    file.seek(SeekFrom::Start(16)).map_err(|e| e.to_string())?;
    file.write_all(&count.to_le_bytes())
        .map_err(|e| e.to_string())?;
    drop(file);
    fs::rename(&tmp, &dest).map_err(|e| e.to_string())?;
    Ok(dest)
}

pub fn spawn_bake_dcvid(
    src: PathBuf,
    edit: VideoEdit,
) -> Receiver<Result<PathBuf, String>> {
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("bake-dcvid".into())
        .spawn(move || {
            let _ = tx.send(bake_dcvid(&src, edit));
        })
        .ok();
    rx
}

/// 后台抽一帧预览（RGBA），供 UI 异步贴图。
pub fn spawn_preview_rgba(path: PathBuf) -> Receiver<Result<(u32, u32, Vec<u8>), String>> {
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("video-preview".into())
        .spawn(move || {
            let _ = tx.send(extract_preview_rgba(&path));
        })
        .ok();
    rx
}

fn extract_preview_rgba(path: &Path) -> Result<(u32, u32, Vec<u8>), String> {
    if is_dcvid(path) {
        let frame = DcVidClip::open(path)?.preview_frame()?;
        let img = frame.to_rgba_preview();
        return Ok((img.width(), img.height(), img.into_raw()));
    }

    let ffmpeg = ensure_ffmpeg()?;
    let vf = video_vf(path, None);
    let ss = super::crop::load_video_edit(path)
        .and_then(|e| {
            let d = probe_duration_secs(path).ok()?;
            Some(format!("{:.3}", e.start_secs(d)))
        })
        .unwrap_or_else(|| "0".into());
    let mut cmd = Command::new(&ffmpeg);
    apply_no_window(&mut cmd);
    let mut child = cmd
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-ss",
            &ss,
            "-i",
        ])
        .arg(path)
        .args([
            "-an",
            "-vf",
            &vf,
            "-frames:v",
            "1",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("预览解码失败: {e}"))?;

    let mut stdout = child.stdout.take().ok_or("无输出")?;
    let mut buf = vec![0u8; WIDTH * HEIGHT * 4];
    let result = stdout.read_exact(&mut buf).map_err(|e| e.to_string());
    let _ = child.kill();
    let _ = child.wait();
    result?;
    Ok((WIDTH as u32, HEIGHT as u32, buf))
}

/// 裁剪编辑器：抽一帧并保持比例（长边 ≤960），不做屏比例裁切。
pub fn extract_editor_rgba(path: &Path) -> Result<(u32, u32, Vec<u8>), String> {
    extract_editor_rgba_at(path, 0.0)
}

fn read_child_stdout_timeout(child: &mut Child, timeout: Duration) -> Result<Vec<u8>, String> {
    let mut stdout = child.stdout.take().ok_or("无输出")?;
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.read_to_end(&mut bytes);
        let _ = tx.send(bytes);
    });
    match rx.recv_timeout(timeout) {
        Ok(bytes) => {
            let _ = child.wait();
            Ok(bytes)
        }
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            Err("抽取超时".into())
        }
    }
}

pub fn extract_editor_rgba_at(path: &Path, secs: f64) -> Result<(u32, u32, Vec<u8>), String> {
    if is_dcvid(path) {
        let frame = DcVidClip::open(path)?.preview_frame()?;
        let img = frame.to_rgba_preview();
        return Ok((img.width(), img.height(), img.into_raw()));
    }
    if !path.is_file() {
        return Err("视频文件不存在".into());
    }
    // 编辑预览禁止走自动下载，否则网络卡住时 UI 会一直「正在加载」
    let ffmpeg = find_ffmpeg().ok_or_else(ffmpeg_missing_hint)?;
    let ss = format!("{:.3}", secs.max(0.0));
    // Windows 下不要写 scale='min(...)' 带引号，容易解析失败/挂起
    // 固定缩到宽 480，足够编辑预览
    let mut cmd = Command::new(&ffmpeg);
    apply_no_window(&mut cmd);
    let mut child = cmd
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-ss",
            &ss,
            "-i",
        ])
        .arg(path)
        .args([
            "-an",
            "-frames:v",
            "1",
            "-vf",
            "scale=480:-2",
            "-f",
            "image2pipe",
            "-vcodec",
            "png",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("编辑帧解码失败: {e}"))?;

    let bytes = read_child_stdout_timeout(&mut child, Duration::from_secs(8))?;
    if bytes.is_empty() {
        return Err("未能抽取视频帧（请确认已安装 FFmpeg）".into());
    }
    let img = image::load_from_memory(&bytes).map_err(|e| format!("预览图解码失败: {e}"))?;
    let rgba = img.to_rgba8();
    Ok((rgba.width(), rgba.height(), rgba.into_raw()))
}

pub fn spawn_editor_rgba(path: PathBuf) -> Receiver<Result<(u32, u32, Vec<u8>), String>> {
    let (tx, rx) = mpsc::channel();
    if thread::Builder::new()
        .name("video-editor-frame".into())
        .spawn(move || {
            let _ = tx.send(extract_editor_rgba(&path));
        })
        .is_err()
    {
        // 通道会在 drop 时断开，UI 侧可感知
    }
    rx
}

/// 时间轴胶片：`(时长秒, [(相对位置0..=1, w, h, rgba)])`
pub type Filmstrip = (f64, Vec<(f32, u32, u32, Vec<u8>)>);

const STRIP_W: u32 = 72;
const STRIP_H: u32 = 48;

/// 单次 FFmpeg 抽 N 帧（均布），避免反复启动进程。
pub fn extract_filmstrip(path: &Path, count: usize) -> Result<Filmstrip, String> {
    let duration = probe_duration_secs(path)?.max(0.1);
    let n = count.clamp(4, 12);
    let fps = n as f64 / duration;
    let ffmpeg = find_ffmpeg().ok_or_else(ffmpeg_missing_hint)?;
    // 简化滤镜，兼容 Windows FFmpeg
    let vf = format!("fps={fps:.6},scale={STRIP_W}:{STRIP_H},format=rgba");

    let mut cmd = Command::new(&ffmpeg);
    apply_no_window(&mut cmd);
    let mut child = cmd
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-an", "-i"])
        .arg(path)
        .args([
            "-vf",
            &vf,
            "-frames:v",
            &n.to_string(),
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("时间轴生成失败: {e}"))?;

    let frame_bytes = (STRIP_W * STRIP_H * 4) as usize;
    let need = frame_bytes * n;
    let bytes = match read_child_stdout_timeout(&mut child, Duration::from_secs(15)) {
        Ok(b) => b,
        Err(_) => return Err("时间轴生成超时".into()),
    };
    let mut frames = Vec::with_capacity(n);
    let mut off = 0;
    while off + frame_bytes <= bytes.len() && frames.len() < n {
        let t = if n <= 1 {
            0.0
        } else {
            frames.len() as f32 / (n - 1) as f32
        };
        frames.push((
            t,
            STRIP_W,
            STRIP_H,
            bytes[off..off + frame_bytes].to_vec(),
        ));
        off += frame_bytes;
    }
    let _ = need;
    if frames.is_empty() {
        return Err("无法生成视频时间轴".into());
    }
    Ok((duration, frames))
}

pub fn spawn_filmstrip(path: PathBuf) -> Receiver<Result<Filmstrip, String>> {
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("video-filmstrip".into())
        .spawn(move || {
            let _ = tx.send(extract_filmstrip(&path, 8));
        })
        .ok();
    rx
}

pub fn spawn_editor_rgba_at(
    path: PathBuf,
    secs: f64,
) -> Receiver<Result<(u32, u32, Vec<u8>), String>> {
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("video-editor-seek".into())
        .spawn(move || {
            let _ = tx.send(extract_editor_rgba_at(&path, secs));
        })
        .ok();
    rx
}

