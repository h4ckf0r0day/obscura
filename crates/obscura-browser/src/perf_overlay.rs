use std::collections::VecDeque;
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::Serialize;

/// Estimated retained memory per DOM node (`size_of::<obscura_dom::Node>()`).
pub const DOM_NODE_ESTIMATED_BYTES: u64 = std::mem::size_of::<obscura_dom::Node>() as u64;
const RSS_WARN_THRESHOLD_BYTES: u64 = 384 * 1024 * 1024;
const FRAME_WARN_THRESHOLD_MS: f64 = 50.0;
const FPS_WINDOW: Duration = Duration::from_secs(1);
#[cfg(feature = "render")]
const MAX_FPS_SAMPLES: usize = 240;

// Sharp 0px HUD palette (obsidian glass, cyan hairline, champagne alert).
const COLOR_BG: [u8; 4] = [0x0B, 0x12, 0x18, 0xE0]; // #0B1218 @ 88% alpha
const COLOR_ACCENT: [u8; 4] = [0x6E, 0xE2, 0xF5, 0xFF]; // #6EE2F5
const COLOR_BORDER: [u8; 4] = [0x1E, 0x2E, 0x3D, 0xDC]; // #1E2E3D
const COLOR_DIVIDER: [u8; 4] = [0x1E, 0x2E, 0x3D, 0xC8];
const COLOR_LABEL: [u8; 4] = [0x8A, 0x9B, 0xB0, 0xFF]; // #8A9BB0
const COLOR_VALUE: [u8; 4] = [0xF7, 0xFA, 0xFC, 0xFF]; // #F7FAFC
const COLOR_WARN: [u8; 4] = [0xF6, 0xD2, 0x8B, 0xFF]; // #F6D28B champagne

/// Corner placement for the compositor performance overlay HUD.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PerfOverlayPosition {
    #[default]
    TopRight,
    TopLeft,
    BottomRight,
    BottomLeft,
}

impl PerfOverlayPosition {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "top-right" | "topright" | "tr" => Some(Self::TopRight),
            "top-left" | "topleft" | "tl" => Some(Self::TopLeft),
            "bottom-right" | "bottomright" | "br" => Some(Self::BottomRight),
            "bottom-left" | "bottomleft" | "bl" => Some(Self::BottomLeft),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::TopRight => "top-right",
            Self::TopLeft => "top-left",
            Self::BottomRight => "bottom-right",
            Self::BottomLeft => "bottom-left",
        }
    }
}

impl FromStr for PerfOverlayPosition {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s).ok_or_else(|| {
            format!("invalid perf overlay position '{s}': expected top-right, top-left, bottom-right, or bottom-left")
        })
    }
}

/// Read default overlay state from `OBSCURA_PERF_OVERLAY` and `OBSCURA_PERF_OVERLAY_POS`.
pub fn perf_overlay_from_env() -> (bool, PerfOverlayPosition) {
    let enabled = std::env::var("OBSCURA_PERF_OVERLAY")
        .ok()
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"));
    let pos = std::env::var("OBSCURA_PERF_OVERLAY_POS")
        .ok()
        .and_then(|v| PerfOverlayPosition::parse(&v))
        .unwrap_or_default();
    (enabled, pos)
}

/// Point-in-time snapshot of live page, renderer, JS heap, network, and OS counters.
/// Contains strictly numeric/structural metrics: zero URLs, titles, or PII.
#[derive(Debug, Clone, Default, Serialize)]
pub struct PerfMetricsSnapshot {
    /// Rolling 1 s compositor FPS (`None` on single static shot).
    pub fps: Option<f64>,
    pub paint_count: u64,
    pub layout_count: u64,
    pub last_layout_ms: f64,
    pub last_paint_ms: f64,
    pub frame_ms: f64,
    pub dom_mutations: u64,
    pub dom_nodes: usize,
    pub dom_est_bytes: u64,
    pub frame_count: usize,
    pub shadow_root_count: usize,
    pub stylesheet_count: usize,
    pub interactive_refs: Option<usize>,
    pub bytes_in: u64,
    pub bytes_out: u64,
    pub bytes_in_per_sec: u64,
    pub bytes_out_per_sec: u64,
    pub requests_completed: u64,
    pub requests_in_flight: u32,
    pub requests_blocked: u64,
    pub rss_bytes: Option<u64>,
    pub peak_rss_bytes: Option<u64>,
    pub v8_heap_used_bytes: u64,
    pub v8_heap_total_bytes: u64,
    pub nav_ms: Option<f64>,
}

/// Per-page overlay configuration and rolling FPS tracker.
#[derive(Debug)]
pub(crate) struct PerfOverlayState {
    pub enabled: bool,
    pub position: PerfOverlayPosition,
    pub interactive_refs: Option<usize>,
    frame_timestamps: VecDeque<Instant>,
}

impl Default for PerfOverlayState {
    fn default() -> Self {
        Self::new(false, PerfOverlayPosition::TopRight)
    }
}

impl PerfOverlayState {
    pub(crate) fn new(enabled: bool, position: PerfOverlayPosition) -> Self {
        Self { enabled, position, interactive_refs: None, frame_timestamps: VecDeque::new() }
    }

    #[cfg(feature = "render")]
    pub(crate) fn record_frame(&mut self) -> Option<f64> {
        let now = Instant::now();
        self.prune_frames(now);
        if self.frame_timestamps.len() >= MAX_FPS_SAMPLES {
            self.frame_timestamps.pop_front();
        }
        self.frame_timestamps.push_back(now);
        self.compute_fps(now)
    }

    pub(crate) fn current_fps(&mut self) -> Option<f64> {
        let now = Instant::now();
        self.prune_frames(now);
        self.compute_fps(now)
    }

    fn prune_frames(&mut self, now: Instant) {
        while let Some(&ts) = self.frame_timestamps.front() {
            if now.saturating_duration_since(ts) > FPS_WINDOW {
                self.frame_timestamps.pop_front();
            } else {
                break;
            }
        }
    }

    fn compute_fps(&self, now: Instant) -> Option<f64> {
        if self.frame_timestamps.len() < 2 {
            return None;
        }
        let oldest = *self.frame_timestamps.front()?;
        let span = now.saturating_duration_since(oldest).as_secs_f64().max(1e-3);
        Some((self.frame_timestamps.len() - 1) as f64 / span)
    }
}

static OBSERVED_PEAK_RSS: AtomicU64 = AtomicU64::new(0);

/// Sample live `(current_rss_bytes, peak_rss_bytes)` from the host OS.
pub fn sample_process_rss_bytes() -> (Option<u64>, Option<u64>) {
    let (current, os_peak) = read_os_rss_bytes();
    let mut peak = os_peak.or(current);
    if let Some(cur) = current {
        let max_seen = OBSERVED_PEAK_RSS.fetch_max(cur, Ordering::Relaxed).max(cur);
        peak = Some(peak.map_or(max_seen, |p| p.max(max_seen)));
    }
    if let Some(p) = peak {
        OBSERVED_PEAK_RSS.fetch_max(p, Ordering::Relaxed);
    }
    (current, peak)
}

#[cfg(target_os = "macos")]
fn read_os_rss_bytes() -> (Option<u64>, Option<u64>) {
    // Apple `<mach/task_info.h>`: `mach_task_basic_info` uses `#pragma pack(4)`
    // (`sizeof == 48`, `MACH_TASK_BASIC_INFO == 20`, `count == 12` u32 words).
    const MACH_TASK_BASIC_INFO: u32 = 20;
    const MACH_TASK_BASIC_INFO_COUNT: u32 = 12;

    #[repr(C, packed(4))]
    struct MachTaskBasicInfo {
        virtual_size: u64,
        resident_size: u64,
        resident_size_max: u64,
        user_time: [i32; 2],
        system_time: [i32; 2],
        policy: i32,
        suspend_count: i32,
    }

    extern "C" {
        static mach_task_self_: u32;
        fn task_info(task: u32, flavor: u32, out: *mut u32, cnt: *mut u32) -> i32;
    }

    let mut info = MachTaskBasicInfo {
        virtual_size: 0, resident_size: 0, resident_size_max: 0,
        user_time: [0; 2], system_time: [0; 2], policy: 0, suspend_count: 0,
    };
    let mut count = MACH_TASK_BASIC_INFO_COUNT;
    // SAFETY: `info` matches Apple's packed 48-byte (`12 * u32`) `mach_task_basic_info` ABI.
    let kr = unsafe {
        task_info(mach_task_self_, MACH_TASK_BASIC_INFO, (&mut info as *mut MachTaskBasicInfo).cast::<u32>(), &mut count)
    };
    if kr != 0 {
        return (None, None);
    }
    let resident = info.resident_size;
    let peak = info.resident_size_max;
    ((resident > 0).then_some(resident), (peak > 0).then_some(peak))
}

#[cfg(target_os = "linux")]
fn read_os_rss_bytes() -> (Option<u64>, Option<u64>) {
    let Ok(status) = std::fs::read_to_string("/proc/self/status") else {
        return (None, None);
    };
    let parse_kib = |s: &str| {
        s.split_whitespace().next()?.parse::<u64>().ok().map(|k| k.saturating_mul(1024))
    };
    let (mut vm_rss, mut vm_hwm) = (None, None);
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            vm_rss = parse_kib(rest);
        } else if let Some(rest) = line.strip_prefix("VmHWM:") {
            vm_hwm = parse_kib(rest);
        }
    }
    (vm_rss, vm_hwm)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn read_os_rss_bytes() -> (Option<u64>, Option<u64>) {
    (None, None)
}

fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GIB { format!("{:.1}G", b / GIB) }
    else if b >= MIB { format!("{:.1}M", b / MIB) }
    else if b >= KIB { format!("{:.0}K", b / KIB) }
    else { format!("{bytes}B") }
}

fn format_opt_bytes(bytes: Option<u64>) -> String {
    bytes.map(format_bytes).unwrap_or_else(|| "--".to_string())
}

/// Composite the sharp `0px` HUD directly onto a straight-RGBA8 framebuffer.
/// Zero DOM injection, zero URL/PII content, bounds-safe on any viewport size.
pub fn composite_perf_overlay_rgba(
    width: u32,
    height: u32,
    pixels: &mut [u8],
    snapshot: &PerfMetricsSnapshot,
    position: PerfOverlayPosition,
) {
    let expected_len = (width as usize).saturating_mul(height as usize).saturating_mul(4);
    if width < 24 || height < 24 || pixels.len() < expected_len {
        return;
    }

    let fps_str = snapshot.fps.map(|v| format!("{v:.1}")).unwrap_or_else(|| "--".to_string());
    let frame_color = if snapshot.frame_ms > FRAME_WARN_THRESHOLD_MS { COLOR_WARN } else { COLOR_VALUE };
    let rss_color = if snapshot.rss_bytes.is_some_and(|r| r > RSS_WARN_THRESHOLD_BYTES) { COLOR_WARN } else { COLOR_VALUE };
    let css_refs = match snapshot.interactive_refs {
        Some(refs) => format!("{} / @{}", snapshot.stylesheet_count, refs),
        None => format!("{}", snapshot.stylesheet_count),
    };
    let nav_val = snapshot.nav_ms.map(|ms| format!("{ms:.0}ms")).unwrap_or_else(|| "--".to_string());

    let rows: [(&str, String, [u8; 4]); 12] = [
        ("REDRAW/LAY", format!("{} / {}", snapshot.paint_count, snapshot.layout_count), COLOR_VALUE),
        ("FRAME L+P", format!("{:.1}ms ({:.1}+{:.1})", snapshot.frame_ms, snapshot.last_layout_ms, snapshot.last_paint_ms), frame_color),
        ("DOM MUT", format!("{}", snapshot.dom_mutations), COLOR_VALUE),
        ("DOM NODES", format!("{} ({})", snapshot.dom_nodes, format_bytes(snapshot.dom_est_bytes)), COLOR_VALUE),
        ("FRM / SHDW", format!("{} / {}", snapshot.frame_count, snapshot.shadow_root_count), COLOR_VALUE),
        ("CSS / REFS", css_refs, COLOR_VALUE),
        ("BW IN", format!("{} ({}/s)", format_bytes(snapshot.bytes_in), format_bytes(snapshot.bytes_in_per_sec)), COLOR_VALUE),
        ("BW OUT", format!("{} ({}/s)", format_bytes(snapshot.bytes_out), format_bytes(snapshot.bytes_out_per_sec)), COLOR_VALUE),
        ("REQS C/F/B", format!("{} / {} / {}", snapshot.requests_completed, snapshot.requests_in_flight, snapshot.requests_blocked), COLOR_VALUE),
        ("RSS / PEAK", format!("{} / {}", format_opt_bytes(snapshot.rss_bytes), format_opt_bytes(snapshot.peak_rss_bytes)), rss_color),
        ("V8 HEAP", format!("{} / {}", format_bytes(snapshot.v8_heap_used_bytes), format_bytes(snapshot.v8_heap_total_bytes)), COLOR_VALUE),
        ("NAV", nav_val, COLOR_VALUE),
    ];

    const PAD_X: u32 = 8;
    const PAD_Y: u32 = 7;
    const LINE_H: u32 = 11;
    const HEADER_H: u32 = 14;
    const VALUE_COL_X: u32 = 76;
    const PANEL_W: u32 = 256;
    let panel_h: u32 = PAD_Y + HEADER_H + (rows.len() as u32) * LINE_H + PAD_Y;
    let margin: u32 = if width >= PANEL_W + 24 && height >= panel_h + 24 { 12 } else { 2 };

    let pw = PANEL_W.min(width.saturating_sub(margin * 2));
    let ph = panel_h.min(height.saturating_sub(margin * 2));
    if pw < 16 || ph < 16 {
        return;
    }

    let x0 = match position {
        PerfOverlayPosition::TopLeft | PerfOverlayPosition::BottomLeft => margin,
        PerfOverlayPosition::TopRight | PerfOverlayPosition::BottomRight => width.saturating_sub(pw + margin),
    };
    let y0 = match position {
        PerfOverlayPosition::TopLeft | PerfOverlayPosition::TopRight => margin,
        PerfOverlayPosition::BottomLeft | PerfOverlayPosition::BottomRight => height.saturating_sub(ph + margin),
    };

    let mut fb = RgbaCanvas { width, height, pixels };
    fb.fill_rect(x0, y0, pw, ph, COLOR_BG);
    fb.fill_rect(x0 + pw - 1, y0, 1, ph, COLOR_BORDER);
    fb.fill_rect(x0, y0 + ph - 1, pw, 1, COLOR_BORDER);
    fb.fill_rect(x0, y0, pw, 1, COLOR_ACCENT);
    fb.fill_rect(x0, y0, 1, ph, COLOR_ACCENT);

    let clip_right = x0 + pw.saturating_sub(PAD_X);
    let clip_bottom = y0 + ph.saturating_sub(3);

    let hy = y0 + PAD_Y;
    fb.draw_text(x0 + PAD_X, hy, "PERF", COLOR_ACCENT, clip_right, clip_bottom);
    let fps_label = format!("FPS {fps_str}");
    let fps_x = clip_right.saturating_sub((fps_label.len() as u32) * 6);
    if fps_x > x0 + PAD_X + 30 {
        fb.draw_text(fps_x, hy, &fps_label, COLOR_ACCENT, clip_right, clip_bottom);
    }
    if hy + 10 < clip_bottom {
        fb.fill_rect(x0 + 1, hy + 10, pw.saturating_sub(2), 1, COLOR_DIVIDER);
    }

    let mut ry = y0 + PAD_Y + HEADER_H;
    for (label, value, val_color) in &rows {
        if ry + 7 > clip_bottom {
            break;
        }
        fb.draw_text(x0 + PAD_X, ry, label, COLOR_LABEL, clip_right, clip_bottom);
        fb.draw_text(x0 + VALUE_COL_X, ry, value, *val_color, clip_right, clip_bottom);
        ry += LINE_H;
    }
}

struct RgbaCanvas<'a> {
    width: u32,
    height: u32,
    pixels: &'a mut [u8],
}

impl RgbaCanvas<'_> {
    #[inline]
    fn blend_pixel(&mut self, x: u32, y: u32, src: [u8; 4]) {
        if x >= self.width || y >= self.height {
            return;
        }
        let idx = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        if idx + 3 >= self.pixels.len() {
            return;
        }
        let sa = u32::from(src[3]);
        if sa == 255 {
            self.pixels[idx..idx + 4].copy_from_slice(&src);
            return;
        }
        if sa == 0 {
            return;
        }
        let inv = 255 - sa;
        for c in 0..3 {
            self.pixels[idx + c] = ((u32::from(src[c]) * sa + u32::from(self.pixels[idx + c]) * inv + 127) / 255) as u8;
        }
        self.pixels[idx + 3] = (sa + (u32::from(self.pixels[idx + 3]) * inv + 127) / 255).min(255) as u8;
    }

    fn fill_rect(&mut self, x: u32, y: u32, w: u32, h: u32, color: [u8; 4]) {
        let x_end = x.saturating_add(w).min(self.width);
        let y_end = y.saturating_add(h).min(self.height);
        for py in y..y_end {
            for px in x..x_end {
                self.blend_pixel(px, py, color);
            }
        }
    }

    fn draw_text(&mut self, mut x: u32, y: u32, text: &str, color: [u8; 4], clip_right: u32, clip_bottom: u32) {
        if y + 7 > clip_bottom {
            return;
        }
        for ch in text.chars() {
            if x + 5 > clip_right {
                break;
            }
            for (row_idx, &bits) in glyph_5x7(ch).iter().enumerate() {
                for col in 0..5u32 {
                    if (bits & (1 << (4 - col))) != 0 {
                        self.blend_pixel(x + col, y + row_idx as u32, color);
                    }
                }
            }
            x += 6;
        }
    }
}

/// Crisp 5x7 uppercase/ASCII bitmap monospace glyphs (MSB = leftmost pixel).
fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        '3' => [0x0E, 0x11, 0x01, 0x06, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        ':' => [0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x0C, 0x00],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        '-' | '\u{2014}' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        '@' => [0x0E, 0x11, 0x17, 0x15, 0x17, 0x10, 0x0E],
        '%' => [0x19, 0x19, 0x02, 0x04, 0x08, 0x13, 0x13],
        ',' => [0x00, 0x00, 0x00, 0x00, 0x04, 0x04, 0x08],
        _ => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn position_parses_all_corners_and_rejects_invalid() {
        assert_eq!(PerfOverlayPosition::parse("top-right"), Some(PerfOverlayPosition::TopRight));
        assert_eq!(PerfOverlayPosition::parse("TOP-LEFT"), Some(PerfOverlayPosition::TopLeft));
        assert_eq!(PerfOverlayPosition::parse("bottom-right"), Some(PerfOverlayPosition::BottomRight));
        assert_eq!(PerfOverlayPosition::parse("bottom-left"), Some(PerfOverlayPosition::BottomLeft));
        assert_eq!(PerfOverlayPosition::parse("center"), None);
    }

    #[test]
    fn hud_composites_accent_hairline_and_champagne_warn_pixels() {
        let (width, height) = (400u32, 240u32);
        let mut pixels = vec![255u8; (width * height * 4) as usize];
        let snapshot = PerfMetricsSnapshot {
            fps: None, paint_count: 3, layout_count: 2, last_layout_ms: 12.4, last_paint_ms: 45.0,
            frame_ms: 57.4, dom_mutations: 42, dom_nodes: 128, dom_est_bytes: 128 * DOM_NODE_ESTIMATED_BYTES,
            frame_count: 2, shadow_root_count: 1, stylesheet_count: 4, interactive_refs: Some(18),
            bytes_in: 65_536, bytes_out: 4_096, bytes_in_per_sec: 32_768, bytes_out_per_sec: 1_024,
            requests_completed: 7, requests_in_flight: 1, requests_blocked: 2,
            rss_bytes: Some(400 * 1024 * 1024), peak_rss_bytes: Some(420 * 1024 * 1024),
            v8_heap_used_bytes: 12 * 1024 * 1024, v8_heap_total_bytes: 24 * 1024 * 1024, nav_ms: Some(320.0),
        };
        composite_perf_overlay_rgba(width, height, &mut pixels, &snapshot, PerfOverlayPosition::TopRight);
        let accent_idx = (12 * width as usize + 132) * 4;
        assert_eq!(&pixels[accent_idx..accent_idx + 4], &COLOR_ACCENT);
        assert_eq!(&pixels[0..4], &[255, 255, 255, 255]);
        assert!(pixels.chunks_exact(4).any(|px| px == COLOR_WARN));
    }

    #[test]
    fn sample_process_rss_returns_live_bytes_on_unix() {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            let (rss, peak) = sample_process_rss_bytes();
            let rss = rss.expect("live RSS should be readable on macOS/Linux");
            let peak = peak.expect("live peak RSS should be readable on macOS/Linux");
            assert!(rss > 1024 * 1024);
            assert!(peak >= rss);
        }
    }

    #[test]
    fn tiny_viewport_does_not_panic() {
        let mut pixels = vec![0u8; 32 * 32 * 4];
        composite_perf_overlay_rgba(32, 32, &mut pixels, &PerfMetricsSnapshot::default(), PerfOverlayPosition::BottomLeft);
    }
}
