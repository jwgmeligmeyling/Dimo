//! Native Windows remote screen helper for Dimo (`dimo-screen-helper.exe`).
//!
//! Speaks the exact same binary framing + JSON control protocol as the macOS helper:
//! - `--list-sources` -> prints `{ displays, windows, permissions }` JSON to stdout
//! - `--request-permissions` -> prints `{ screenRecording: true, accessibility: true }` JSON
//! - `--stream --source-kind display|window --source-id ID --max-width W --fps F --bitrate B`
//!   -> emits 26-byte framed H.264 Annex-B packets (`codec=1`) and cursorContext JSON (`codec=2`)
//!      on stdout while reading newline-delimited JSON input commands from stdin.

use std::{
    io::{self, BufRead, Write},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

const PACKET_MAGIC: [u8; 2] = *b"DS";
const PACKET_VERSION: u8 = 1;
const CODEC_H264: u8 = 1;
const CODEC_CONTROL_JSON: u8 = 2;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScreenSourceInfo {
    id: String,
    kind: String,
    title: String,
    app_name: String,
    width: i32,
    height: i32,
    is_primary: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct PermissionsInfo {
    screen_recording: bool,
    accessibility: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct SourcesResponse {
    displays: Vec<ScreenSourceInfo>,
    windows: Vec<ScreenSourceInfo>,
    permissions: PermissionsInfo,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InputCommand {
    #[serde(rename = "type")]
    kind: String,
    x: Option<f64>,
    y: Option<f64>,
    dx_px: Option<f64>,
    dy_px: Option<f64>,
    button: Option<String>,
    dx: Option<f64>,
    dy: Option<f64>,
    key: Option<String>,
    modifiers: Option<Vec<String>>,
    text: Option<String>,
    source_kind: Option<String>,
    source_id: Option<String>,
    max_width: Option<u32>,
    fps: Option<u32>,
    bitrate: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CursorContextPacket<'a> {
    #[serde(rename = "type")]
    kind_tag: &'static str,
    kind: &'a str,
    label: &'a str,
    is_password: bool,
}

struct FrameWriter {
    out: Mutex<io::BufWriter<io::Stdout>>,
    seq: AtomicU32,
}

impl FrameWriter {
    fn new() -> Self {
        Self {
            out: Mutex::new(io::BufWriter::with_capacity(256 * 1024, io::stdout())),
            seq: AtomicU32::new(1),
        }
    }

    fn write_packet(&self, codec: u8, flags: u8, width: u16, height: u16, payload: &[u8]) -> io::Result<()> {
        if payload.is_empty() {
            return Ok(());
        }
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let ts_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;

        let mut header = [0u8; 26];
        header[0..2].copy_from_slice(&PACKET_MAGIC);
        header[2] = PACKET_VERSION;
        header[3] = codec;
        header[4] = flags;
        header[5] = 0;
        header[6..8].copy_from_slice(&width.to_be_bytes());
        header[8..10].copy_from_slice(&height.to_be_bytes());
        header[10..14].copy_from_slice(&seq.to_be_bytes());
        header[14..22].copy_from_slice(&ts_ms.to_be_bytes());
        header[22..26].copy_from_slice(&(payload.len() as u32).to_be_bytes());

        let mut guard = self.out.lock().unwrap();
        guard.write_all(&header)?;
        guard.write_all(payload)?;
        guard.flush()
    }

    fn write_cursor_context(&self, kind: &str, label: &str, is_password: bool) {
        let pkt = CursorContextPacket {
            kind_tag: "cursorContext",
            kind,
            label,
            is_password,
        };
        if let Ok(bytes) = serde_json::to_vec(&pkt) {
            let _ = self.write_packet(CODEC_CONTROL_JSON, 0, 0, 0, &bytes);
        }
    }
}

fn arg_value(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|idx| args.get(idx + 1))
        .cloned()
}

// The host passes its effective UI language when launching the helper.
#[cfg(windows)]
fn localized(en: &str, zh: &str) -> String {
    let tag = std::env::var("DIMO_SYSTEM_LOCALE").unwrap_or_default();
    let primary = tag.trim().split(['-', '_', '.']).next().unwrap_or("");
    if primary.eq_ignore_ascii_case("zh") {
        zh.to_owned()
    } else {
        en.to_owned()
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();

    if args.iter().any(|a| a == "--list-sources") {
        let resp = platform::list_sources();
        if let Ok(json) = serde_json::to_string(&resp) {
            println!("{json}");
        }
        return;
    }

    if args.iter().any(|a| a == "--request-permissions") {
        // Windows does not require macOS-style TCC Screen Recording / Accessibility prompts.
        let resp = serde_json::json!({
            "screenRecording": true,
            "accessibility": true,
            "platform": "windows"
        });
        println!("{resp}");
        return;
    }

    if args.iter().any(|a| a == "--stream") {
        let source_kind = arg_value(&args, "--source-kind").unwrap_or_else(|| "display".to_string());
        let source_id = arg_value(&args, "--source-id");
        let max_width = arg_value(&args, "--max-width")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(1920)
            .clamp(320, 3840);
        let fps = arg_value(&args, "--fps")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(60)
            .clamp(15, 120);
        let bitrate = arg_value(&args, "--bitrate")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(10_000_000)
            .clamp(500_000, 30_000_000);

        if let Err(err) = platform::run_stream(source_kind, source_id, max_width, fps, bitrate) {
            eprintln!("dimo-screen-helper-win stream error: {err}");
            std::process::exit(1);
        }
        return;
    }

    eprintln!(
        "Usage: dimo-screen-helper --list-sources | --request-permissions | --stream [--source-kind display|window] [--source-id ID] [--max-width 1920] [--fps 60] [--bitrate 10000000]"
    );
    std::process::exit(2);
}

// MARK: - Windows Native Implementation

#[cfg(windows)]
mod platform {
    use super::*;
    use openh264::{
        encoder::{BitRate, Encoder, EncoderConfig, FrameRate, RateControlMode},
        formats::YUVBuffer,
    };
    use windows::{
        Win32::{
            Foundation::{BOOL, HWND, LPARAM, POINT, RECT},
            Graphics::{
                Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
                Gdi::{
                    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleBitmap,
                    CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, EnumDisplayMonitors,
                    GetDC, GetDIBits, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW, ReleaseDC,
                    SRCCOPY, SelectObject,
                },
            },
            System::{
                Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx},
                Threading::{
                    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                    QueryFullProcessImageNameW,
                },
            },
            UI::{
                Accessibility::{
                    CUIAutomation, IUIAutomation, UIA_ButtonControlTypeId,
                    UIA_DocumentControlTypeId, UIA_EditControlTypeId, UIA_HyperlinkControlTypeId,
                    UIA_ListItemControlTypeId, UIA_MenuItemControlTypeId, UIA_TabItemControlTypeId,
                    UIA_TextControlTypeId, UIA_TitleBarControlTypeId, UIA_TreeItemControlTypeId,
                },
                HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
                Input::KeyboardAndMouse::*,
                WindowsAndMessaging::*,
            },
        },
        core::PWSTR,
    };

    #[derive(Clone)]
    struct StreamConfigState {
        source_kind: String,
        source_id: Option<String>,
        max_width: u32,
        fps: u32,
        bitrate: u32,
        bounds: RECT,
        dirty: bool,
    }

    fn init_dpi_awareness() {
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
    }

    pub(super) fn list_sources() -> SourcesResponse {
        init_dpi_awareness();
        let displays = enumerate_displays();
        let windows = enumerate_windows();
        SourcesResponse {
            displays,
            windows,
            permissions: PermissionsInfo {
                screen_recording: true,
                accessibility: true,
            },
        }
    }

    fn enumerate_displays() -> Vec<ScreenSourceInfo> {
        let mut results: Vec<ScreenSourceInfo> = Vec::new();
        unsafe extern "system" fn enum_proc(
            hmon: HMONITOR,
            _hdc: HDC,
            _lprc: *mut RECT,
            lparam: LPARAM,
        ) -> BOOL {
            let list = &mut *(lparam.0 as *mut Vec<ScreenSourceInfo>);
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
            if GetMonitorInfoW(hmon, &mut info.monitorInfo as *mut _ as *mut _).as_bool() {
                let r = info.monitorInfo.rcMonitor;
                let is_primary = (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0;
                let idx = list.len() + 1;
                let title = if is_primary {
                    localized("Primary display", "主显示器")
                } else {
                    format!("{} {idx}", localized("Display", "显示器"))
                };
                list.push(ScreenSourceInfo {
                    id: (hmon.0 as isize).to_string(),
                    kind: "display".to_string(),
                    title,
                    app_name: "Windows".to_string(),
                    width: (r.right - r.left).max(1),
                    height: (r.bottom - r.top).max(1),
                    is_primary,
                });
            }
            BOOL(1)
        }

        unsafe {
            let _ = EnumDisplayMonitors(
                HDC::default(),
                None,
                Some(enum_proc),
                LPARAM(&mut results as *mut _ as isize),
            );
        }
        results.sort_by_key(|d| !d.is_primary);
        results
    }

    fn process_name_for_hwnd(hwnd: HWND) -> String {
        unsafe {
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == 0 {
                return "App".to_string();
            }
            if let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                let mut buf = [0u16; 512];
                let mut len = buf.len() as u32;
                let ok = QueryFullProcessImageNameW(
                    handle,
                    PROCESS_NAME_WIN32,
                    PWSTR(buf.as_mut_ptr()),
                    &mut len,
                );
                let _ = windows::Win32::Foundation::CloseHandle(handle);
                if ok.is_ok() && len > 0 {
                    let full = String::from_utf16_lossy(&buf[..len as usize]);
                    if let Some(stem) = std::path::Path::new(&full).file_stem() {
                        return stem.to_string_lossy().to_string();
                    }
                }
            }
            "App".to_string()
        }
    }

    fn enumerate_windows() -> Vec<ScreenSourceInfo> {
        let mut results: Vec<ScreenSourceInfo> = Vec::new();
        unsafe extern "system" fn enum_win_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let list = &mut *(lparam.0 as *mut Vec<ScreenSourceInfo>);
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                return BOOL(1);
            }
            // Filter out cloaked UWP background windows
            let mut cloaked: u32 = 0;
            let _ = DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                &mut cloaked as *mut _ as *mut _,
                std::mem::size_of::<u32>() as u32,
            );
            if cloaked != 0 {
                return BOOL(1);
            }
            let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
                return BOOL(1);
            }

            let mut title_buf = [0u16; 256];
            let title_len = GetWindowTextW(hwnd, &mut title_buf);
            if title_len <= 0 {
                return BOOL(1);
            }
            let title = String::from_utf16_lossy(&title_buf[..title_len as usize])
                .trim()
                .to_string();
            if title.is_empty() || title == "Program Manager" || title == "Windows Input Experience" {
                return BOOL(1);
            }

            let mut rect = RECT::default();
            if GetWindowRect(hwnd, &mut rect).is_err() {
                return BOOL(1);
            }
            let w = rect.right - rect.left;
            let h = rect.bottom - rect.top;
            if w < 180 || h < 120 {
                return BOOL(1);
            }

            let app_name = process_name_for_hwnd(hwnd);
            if app_name.eq_ignore_ascii_case("TextInputHost")
                || app_name.eq_ignore_ascii_case("ApplicationFrameHost")
            {
                return BOOL(1);
            }

            list.push(ScreenSourceInfo {
                id: (hwnd.0 as isize).to_string(),
                kind: "window".to_string(),
                title,
                app_name,
                width: w,
                height: h,
                is_primary: false,
            });
            BOOL(1)
        }

        unsafe {
            let _ = EnumWindows(Some(enum_win_proc), LPARAM(&mut results as *mut _ as isize));
        }
        results
    }

    fn resolve_target_rect(source_kind: &str, source_id: Option<&str>) -> (RECT, Option<HWND>) {
        if source_kind == "window" {
            if let Some(raw_id) = source_id.and_then(|s| s.parse::<isize>().ok()) {
                let hwnd = HWND(raw_id as *mut _);
                let mut rect = RECT::default();
                unsafe {
                    if IsWindow(hwnd).as_bool() && GetWindowRect(hwnd, &mut rect).is_ok() {
                        if rect.right > rect.left && rect.bottom > rect.top {
                            return (rect, Some(hwnd));
                        }
                    }
                }
            }
        }

        // Display capture rect
        if let Some(raw_id) = source_id.and_then(|s| s.parse::<isize>().ok()) {
            let hmon = HMONITOR(raw_id as *mut _);
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
            unsafe {
                if GetMonitorInfoW(hmon, &mut info.monitorInfo as *mut _ as *mut _).as_bool() {
                    return (info.monitorInfo.rcMonitor, None);
                }
            }
        }

        unsafe {
            let w = GetSystemMetrics(SM_CXSCREEN).max(640);
            let h = GetSystemMetrics(SM_CYSCREEN).max(480);
            (
                RECT {
                    left: 0,
                    top: 0,
                    right: w,
                    bottom: h,
                },
                None,
            )
        }
    }

    /// Capture BGRA pixels of a display or single window (PrintWindow supports occluded windows).
    fn capture_bgra(rect: RECT, target_hwnd: Option<HWND>) -> Option<(usize, usize, Vec<u8>)> {
        let w = (rect.right - rect.left).max(2) as i32;
        let h = (rect.bottom - rect.top).max(2) as i32;
        unsafe {
            let screen_dc = GetDC(HWND::default());
            if screen_dc.0.is_null() {
                return None;
            }
            let mem_dc = CreateCompatibleDC(screen_dc);
            let bmp = CreateCompatibleBitmap(screen_dc, w, h);
            let old = SelectObject(mem_dc, bmp);

            let captured = if let Some(hwnd) = target_hwnd {
                // PW_RENDERFULLCONTENT (0x00000002) captures DWM/Chromium/Electron hardware windows cleanly
                let ok = PrintWindow(hwnd, mem_dc, PRINT_WINDOW_FLAGS(2)).as_bool();
                if !ok {
                    BitBlt(mem_dc, 0, 0, w, h, screen_dc, rect.left, rect.top, SRCCOPY).is_ok()
                } else {
                    true
                }
            } else {
                BitBlt(mem_dc, 0, 0, w, h, screen_dc, rect.left, rect.top, SRCCOPY).is_ok()
            };

            let mut pixels = vec![0u8; (w as usize) * (h as usize) * 4];
            let mut ok_bits = false;
            if captured {
                let mut bmi = BITMAPINFO::default();
                bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
                bmi.bmiHeader.biWidth = w;
                bmi.bmiHeader.biHeight = -h; // top-down
                bmi.bmiHeader.biPlanes = 1;
                bmi.bmiHeader.biBitCount = 32;
                bmi.bmiHeader.biCompression = BI_RGB.0;
                ok_bits = GetDIBits(
                    mem_dc,
                    bmp,
                    0,
                    h as u32,
                    Some(pixels.as_mut_ptr() as *mut _),
                    &mut bmi,
                    DIB_RGB_COLORS,
                ) > 0;
            }

            SelectObject(mem_dc, old);
            let _ = DeleteObject(bmp);
            let _ = DeleteDC(mem_dc);
            ReleaseDC(HWND::default(), screen_dc);

            if ok_bits {
                Some((w as usize, h as usize, pixels))
            } else {
                None
            }
        }
    }

    /// Bilinear/nearest downscale + BT.601 BGRA -> I420 YUV conversion into preallocated buffer.
    fn bgra_to_i420_scaled(
        src: &[u8],
        src_w: usize,
        src_h: usize,
        dst_w: usize,
        dst_h: usize,
        yuv_out: &mut Vec<u8>,
    ) {
        let y_len = dst_w * dst_h;
        let uv_w = dst_w / 2;
        let uv_h = dst_h / 2;
        let uv_len = uv_w * uv_h;
        yuv_out.resize(y_len + uv_len * 2, 0);

        let (y_plane, uv_planes) = yuv_out.split_at_mut(y_len);
        let (u_plane, v_plane) = uv_planes.split_at_mut(uv_len);

        for dy in 0..dst_h {
            let sy = (dy * src_h) / dst_h;
            let src_row = sy * src_w * 4;
            let y_row = dy * dst_w;
            for dx in 0..dst_w {
                let sx = (dx * src_w) / dst_w;
                let off = src_row + sx * 4;
                let b = src[off] as i32;
                let g = src[off + 1] as i32;
                let r = src[off + 2] as i32;
                let y = ((66 * r + 129 * g + 25 * b + 128) >> 8) + 16;
                y_plane[y_row + dx] = y.clamp(0, 255) as u8;
                if (dy & 1) == 0 && (dx & 1) == 0 {
                    let u = ((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128;
                    let v = ((112 * r - 94 * g - 18 * b + 128) >> 8) + 128;
                    let uv_idx = (dy >> 1) * uv_w + (dx >> 1);
                    u_plane[uv_idx] = u.clamp(0, 255) as u8;
                    v_plane[uv_idx] = v.clamp(0, 255) as u8;
                }
            }
        }
    }

    pub(super) fn run_stream(
        source_kind: String,
        source_id: Option<String>,
        max_width: u32,
        fps: u32,
        bitrate: u32,
    ) -> Result<(), String> {
        init_dpi_awareness();
        let writer = Arc::new(FrameWriter::new());
        let (initial_rect, _) = resolve_target_rect(&source_kind, source_id.as_deref());

        let state = Arc::new(Mutex::new(StreamConfigState {
            source_kind,
            source_id,
            max_width,
            fps,
            bitrate,
            bounds: initial_rect,
            dirty: true,
        }));
        let force_keyframe = Arc::new(AtomicBool::new(true));
        let stop_flag = Arc::new(AtomicBool::new(false));
        let probe_trigger = Arc::new(AtomicBool::new(false));

        // Background UI Automation cursor context probe thread
        {
            let writer_probe = Arc::clone(&writer);
            let stop_probe = Arc::clone(&stop_flag);
            let trigger_probe = Arc::clone(&probe_trigger);
            std::thread::spawn(move || {
                run_uia_probe_loop(writer_probe, stop_probe, trigger_probe);
            });
        }

        // Stdin JSON input & control command reader thread
        {
            let state_in = Arc::clone(&state);
            let force_kf_in = Arc::clone(&force_keyframe);
            let stop_in = Arc::clone(&stop_flag);
            let trigger_in = Arc::clone(&probe_trigger);
            std::thread::spawn(move || {
                let stdin = io::stdin();
                for line in stdin.lock().lines().map_while(Result::ok) {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let Ok(cmd) = serde_json::from_str::<InputCommand>(trimmed) else {
                        continue;
                    };
                    match cmd.kind.as_str() {
                        "requestKeyFrame" => {
                            force_kf_in.store(true, Ordering::Relaxed);
                        }
                        "switchSource" | "reconfigure" => {
                            let mut st = state_in.lock().unwrap();
                            if let Some(sk) = cmd.source_kind {
                                st.source_kind = sk;
                            }
                            if cmd.source_id.is_some() {
                                st.source_id = cmd.source_id;
                            }
                            if let Some(mw) = cmd.max_width {
                                st.max_width = mw.clamp(320, 3840);
                            }
                            if let Some(f) = cmd.fps {
                                st.fps = f.clamp(15, 120);
                            }
                            if let Some(br) = cmd.bitrate {
                                st.bitrate = br.clamp(500_000, 30_000_000);
                            }
                            st.dirty = true;
                            force_kf_in.store(true, Ordering::Relaxed);
                        }
                        _ => {
                            let bounds = state_in.lock().unwrap().bounds;
                            inject_input(&cmd, bounds);
                            if matches!(
                                cmd.kind.as_str(),
                                "move" | "click" | "doubleClick" | "mouseUp"
                            ) {
                                trigger_in.store(true, Ordering::Relaxed);
                            }
                        }
                    }
                }
                stop_in.store(true, Ordering::Relaxed);
            });
        }

        // Main capture & H.264 encode loop
        let mut encoder: Option<Encoder> = None;
        let mut enc_w: usize = 0;
        let mut enc_h: usize = 0;
        let mut enc_bitrate: u32 = 0;
        let mut enc_fps: u32 = 0;
        let mut yuv_buf: Vec<u8> = Vec::new();
        let mut annex_b_buf: Vec<u8> = Vec::with_capacity(256 * 1024);

        while !stop_flag.load(Ordering::Relaxed) {
            let loop_start = Instant::now();
            let (sk, sid, mw, target_fps, target_bitrate) = {
                let mut st = state.lock().unwrap();
                let (rect, _) = resolve_target_rect(&st.source_kind, st.source_id.as_deref());
                st.bounds = rect;
                let cfg = (
                    st.source_kind.clone(),
                    st.source_id.clone(),
                    st.max_width,
                    st.fps,
                    st.bitrate,
                );
                st.dirty = false;
                cfg
            };

            let (rect, target_hwnd) = resolve_target_rect(&sk, sid.as_deref());
            if let Some((src_w, src_h, bgra)) = capture_bgra(rect, target_hwnd) {
                let mut dst_w = src_w.min(mw as usize);
                dst_w = (dst_w & !1).max(320);
                let aspect = src_h as f64 / src_w.max(1) as f64;
                let mut dst_h = ((dst_w as f64) * aspect).round() as usize;
                dst_h = (dst_h & !1).max(240);

                if encoder.is_none()
                    || enc_w != dst_w
                    || enc_h != dst_h
                    || enc_bitrate != target_bitrate
                    || enc_fps != target_fps
                {
                    let cfg = EncoderConfig::new()
                        .bitrate(BitRate::from_bps(target_bitrate))
                        .max_frame_rate(FrameRate::from_hz(target_fps as f32))
                        .rate_control_mode(RateControlMode::Bitrate)
                        .enable_skip_frame(false);
                    encoder = Encoder::with_api_config(openh264::OpenH264API::from_source(), cfg).ok();
                    enc_w = dst_w;
                    enc_h = dst_h;
                    enc_bitrate = target_bitrate;
                    enc_fps = target_fps;
                    force_keyframe.store(true, Ordering::Relaxed);
                }

                if let Some(enc) = encoder.as_mut() {
                    if force_keyframe.swap(false, Ordering::Relaxed) {
                        enc.force_intra_frame();
                    }
                    bgra_to_i420_scaled(&bgra, src_w, src_h, dst_w, dst_h, &mut yuv_buf);
                    let yuv = YUVBuffer::from_vec(yuv_buf.clone(), dst_w, dst_h);
                    if let Ok(bitstream) = enc.encode(&yuv) {
                        annex_b_buf.clear();
                        bitstream.write_vec(&mut annex_b_buf);
                        if !annex_b_buf.is_empty() {
                            let is_kf = matches!(
                                bitstream.frame_type(),
                                openh264::encoder::FrameType::IDR | openh264::encoder::FrameType::I
                            );
                            let flags = if is_kf { 1u8 } else { 0u8 };
                            if writer
                                .write_packet(CODEC_H264, flags, dst_w as u16, dst_h as u16, &annex_b_buf)
                                .is_err()
                            {
                                break;
                            }
                        }
                    }
                }
            }

            let frame_budget = Duration::from_secs_f64(1.0 / (target_fps.max(15) as f64));
            let elapsed = loop_start.elapsed();
            if elapsed < frame_budget {
                std::thread::sleep(frame_budget - elapsed);
            }
        }

        Ok(())
    }

    // MARK: - Windows UI Automation Cursor Context Probe

    fn run_uia_probe_loop(
        writer: Arc<FrameWriter>,
        stop_flag: Arc<AtomicBool>,
        trigger: Arc<AtomicBool>,
    ) {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let Ok(uia): Result<IUIAutomation, _> =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
            else {
                return;
            };
            let mut last_key = String::new();
            while !stop_flag.load(Ordering::Relaxed) {
                if !trigger.swap(false, Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(60));
                    continue;
                }
                std::thread::sleep(Duration::from_millis(85));
                let mut pt = POINT::default();
                if GetCursorPos(&mut pt).is_err() {
                    continue;
                }
                let (kind, label, is_pwd) = match uia.ElementFromPoint(pt) {
                    Ok(elem) => {
                        let ct = elem.CurrentControlType().unwrap_or_default();
                        let is_pwd = elem.CurrentIsPassword().map(|b| b.as_bool()).unwrap_or(false);
                        let raw_name = elem
                            .CurrentName()
                            .map(|s| s.to_string())
                            .unwrap_or_default();
                        let short: String = raw_name.trim().chars().take(16).collect();
                        if ct == UIA_EditControlTypeId || ct == UIA_DocumentControlTypeId || is_pwd {
                            (
                                "textInput",
                                if is_pwd {
                                    localized("Password input", "密码输入")
                                } else if short.is_empty() {
                                    localized("Text input", "输入框")
                                } else {
                                    short
                                },
                                is_pwd,
                            )
                        } else if ct == UIA_ListItemControlTypeId
                            || ct == UIA_TreeItemControlTypeId
                            || ct == UIA_TabItemControlTypeId
                        {
                            (
                                "file",
                                if short.is_empty() {
                                    localized("Item", "项目")
                                } else {
                                    short
                                },
                                false,
                            )
                        } else if ct == UIA_ButtonControlTypeId
                            || ct == UIA_HyperlinkControlTypeId
                            || ct == UIA_MenuItemControlTypeId
                        {
                            ("button", short, false)
                        } else if ct == UIA_TitleBarControlTypeId {
                            ("titleBar", short, false)
                        } else if ct == UIA_TextControlTypeId {
                            ("textSelect", short, false)
                        } else {
                            ("none", String::new(), false)
                        }
                    }
                    Err(_) => ("none", String::new(), false),
                };

                let key = format!("{kind}|{label}|{is_pwd}");
                if key != last_key {
                    last_key = key;
                    writer.write_cursor_context(kind, &label, is_pwd);
                }
            }
        }
    }

    // MARK: - Win32 SendInput Injection

    fn send_mouse_flags(flags: MOUSE_EVENT_FLAGS, mouse_data: u32) {
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: mouse_data,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        unsafe {
            SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
        }
    }

    fn send_vk(vk: VIRTUAL_KEY, key_up: bool) {
        let mut flags = KEYBD_EVENT_FLAGS(0);
        if key_up {
            flags |= KEYEVENTF_KEYUP;
        }
        let input = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        unsafe {
            SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
        }
    }

    fn send_unicode_text(text: &str) {
        let mut inputs: Vec<INPUT> = Vec::with_capacity(text.len() * 2);
        for unit in text.encode_utf16() {
            inputs.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(0),
                        wScan: unit,
                        dwFlags: KEYEVENTF_UNICODE,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            });
            inputs.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(0),
                        wScan: unit,
                        dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            });
        }
        if !inputs.is_empty() {
            unsafe {
                SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
            }
        }
    }

    fn inject_input(cmd: &InputCommand, bounds: RECT) {
        let right = cmd.button.as_deref() == Some("right");
        match cmd.kind.as_str() {
            "move" => unsafe {
                if let (Some(dx), Some(dy)) = (cmd.dx_px, cmd.dy_px) {
                    let mut pt = POINT::default();
                    if GetCursorPos(&mut pt).is_ok() {
                        let nx = (pt.x + dx.round() as i32).clamp(bounds.left, bounds.right - 1);
                        let ny = (pt.y + dy.round() as i32).clamp(bounds.top, bounds.bottom - 1);
                        let _ = SetCursorPos(nx, ny);
                    }
                } else if let (Some(nx), Some(ny)) = (cmd.x, cmd.y) {
                    let w = (bounds.right - bounds.left).max(1) as f64;
                    let h = (bounds.bottom - bounds.top).max(1) as f64;
                    let px = bounds.left + (nx.clamp(0.0, 1.0) * w).round() as i32;
                    let py = bounds.top + (ny.clamp(0.0, 1.0) * h).round() as i32;
                    let _ = SetCursorPos(px, py);
                }
            },
            "click" => {
                if right {
                    send_mouse_flags(MOUSEEVENTF_RIGHTDOWN, 0);
                    send_mouse_flags(MOUSEEVENTF_RIGHTUP, 0);
                } else {
                    send_mouse_flags(MOUSEEVENTF_LEFTDOWN, 0);
                    send_mouse_flags(MOUSEEVENTF_LEFTUP, 0);
                }
            }
            "doubleClick" => {
                send_mouse_flags(MOUSEEVENTF_LEFTDOWN, 0);
                send_mouse_flags(MOUSEEVENTF_LEFTUP, 0);
                send_mouse_flags(MOUSEEVENTF_LEFTDOWN, 0);
                send_mouse_flags(MOUSEEVENTF_LEFTUP, 0);
            }
            "mouseDown" => {
                send_mouse_flags(if right { MOUSEEVENTF_RIGHTDOWN } else { MOUSEEVENTF_LEFTDOWN }, 0);
            }
            "mouseUp" => {
                send_mouse_flags(if right { MOUSEEVENTF_RIGHTUP } else { MOUSEEVENTF_LEFTUP }, 0);
            }
            "scroll" => {
                let dy = cmd.dy.unwrap_or(0.0);
                let dx = cmd.dx.unwrap_or(0.0);
                if dy.abs() >= 0.5 {
                    let delta = (dy * 12.0).round() as i32;
                    send_mouse_flags(MOUSEEVENTF_WHEEL, delta as u32);
                }
                if dx.abs() >= 0.5 {
                    let delta = (-dx * 12.0).round() as i32;
                    send_mouse_flags(MOUSEEVENTF_HWHEEL, delta as u32);
                }
            }
            "key" => {
                let Some(key_name) = cmd.key.as_deref() else { return };
                let Some(vk) = vk_for_name(key_name) else { return };
                let mods = parse_mod_vks(cmd.modifiers.as_deref().unwrap_or(&[]));
                for m in &mods {
                    send_vk(*m, false);
                }
                send_vk(vk, false);
                send_vk(vk, true);
                for m in mods.iter().rev() {
                    send_vk(*m, true);
                }
            }
            "text" => {
                if let Some(t) = cmd.text.as_deref() {
                    if !t.is_empty() {
                        send_unicode_text(t);
                    }
                }
            }
            _ => {}
        }
    }

    fn parse_mod_vks(modifiers: &[String]) -> Vec<VIRTUAL_KEY> {
        let mut out = Vec::new();
        for m in modifiers {
            match m.to_lowercase().as_str() {
                "ctrl" | "control" => out.push(VK_CONTROL),
                "alt" | "option" => out.push(VK_MENU),
                "shift" => out.push(VK_SHIFT),
                "win" | "super" | "meta" | "cmd" | "command" => out.push(VK_LWIN),
                _ => {}
            }
        }
        out
    }

    fn vk_for_name(name: &str) -> Option<VIRTUAL_KEY> {
        let lower = name.to_lowercase();
        if lower.len() == 1 {
            let b = lower.as_bytes()[0];
            if b.is_ascii_lowercase() {
                return Some(VIRTUAL_KEY((b - b'a' + 0x41) as u16));
            }
            if b.is_ascii_digit() {
                return Some(VIRTUAL_KEY(b as u16));
            }
        }
        match lower.as_str() {
            "enter" | "return" => Some(VK_RETURN),
            "tab" => Some(VK_TAB),
            "space" | " " => Some(VK_SPACE),
            "backspace" | "delete" => Some(VK_BACK),
            "forwarddelete" | "del" => Some(VK_DELETE),
            "escape" | "esc" => Some(VK_ESCAPE),
            "capslock" => Some(VK_CAPITAL),
            "home" => Some(VK_HOME),
            "end" => Some(VK_END),
            "pageup" | "pgup" => Some(VK_PRIOR),
            "pagedown" | "pgdn" => Some(VK_NEXT),
            "left" | "arrowleft" => Some(VK_LEFT),
            "right" | "arrowright" => Some(VK_RIGHT),
            "up" | "arrowup" => Some(VK_UP),
            "down" | "arrowdown" => Some(VK_DOWN),
            "f1" => Some(VK_F1),
            "f2" => Some(VK_F2),
            "f3" => Some(VK_F3),
            "f4" => Some(VK_F4),
            "f5" => Some(VK_F5),
            "f6" => Some(VK_F6),
            "f7" => Some(VK_F7),
            "f8" => Some(VK_F8),
            "f9" => Some(VK_F9),
            "f10" => Some(VK_F10),
            "f11" => Some(VK_F11),
            "f12" => Some(VK_F12),
            "-" | "minus" => Some(VK_OEM_MINUS),
            "=" | "equal" => Some(VK_OEM_PLUS),
            "[" | "bracketleft" => Some(VK_OEM_4),
            "]" | "bracketright" => Some(VK_OEM_6),
            "\\" | "backslash" => Some(VK_OEM_5),
            ";" | "semicolon" => Some(VK_OEM_1),
            "'" | "quote" => Some(VK_OEM_7),
            "," | "comma" => Some(VK_OEM_COMMA),
            "." | "period" => Some(VK_OEM_PERIOD),
            "/" | "slash" => Some(VK_OEM_2),
            "`" | "backquote" | "grave" => Some(VK_OEM_3),
            _ => None,
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use super::*;

    pub(super) fn list_sources() -> SourcesResponse {
        SourcesResponse {
            displays: vec![],
            windows: vec![],
            permissions: PermissionsInfo {
                screen_recording: false,
                accessibility: false,
            },
        }
    }

    pub(super) fn run_stream(
        _source_kind: String,
        _source_id: Option<String>,
        _max_width: u32,
        _fps: u32,
        _bitrate: u32,
    ) -> Result<(), String> {
        Err("dimo-screen-helper-win is only runnable on Windows".to_string())
    }
}
