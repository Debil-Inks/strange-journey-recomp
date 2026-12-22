//! Native GUI (winit + softbuffer + cpal) and Headless Runner Frontend for Strange Journey.

use std::collections::VecDeque;
use std::fs::File;
use std::io::BufWriter;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Fullscreen, Window, WindowId};

use crate::cpu::RecompFn;
use crate::gamepad::Gamepad;
use crate::overlay::{
    draw_fps_badge, draw_paused_badge, OverlayAction, SettingsOverlay, UserSettings,
};
use crate::ppu::apply_master_brightness;
use crate::scheduler::NativeSystem;

/// NDS KEYINPUT (active-low bits 0..9) + EXTKEYIN (active-low bits 0..1 = X/Y)
pub use crate::overlay::{
    EXT_X, EXT_Y, KEY_A, KEY_B, KEY_DOWN, KEY_L, KEY_LEFT, KEY_R, KEY_RIGHT, KEY_SELECT,
    KEY_START, KEY_UP,
};

#[derive(Clone, Debug)]
pub struct RunConfig {
    pub rom_path: PathBuf,
    pub headless: bool,
    pub frames: u64,
    pub screenshot_dir: Option<PathBuf>,
    pub input_script: Option<String>,
    pub scale: Option<u32>,
    pub res_3d: Option<u8>,
}

#[derive(Clone, Debug)]
struct ScriptEvent {
    frame: u64,
    duration: u64,
    key_mask: u16,
    ext_mask: u16,
    touch: Option<(u8, u8)>,
}

fn parse_input_script(script: &str) -> Vec<ScriptEvent> {
    let mut events = Vec::new();
    for entry in script.split(',') {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        let Some((frame_str, action_str)) = entry.split_once(':') else {
            continue;
        };
        let Ok(frame) = frame_str.trim().parse::<u64>() else {
            continue;
        };
        let action = action_str.trim().to_uppercase();
        let mut key_mask = 0u16;
        let mut ext_mask = 0u16;
        let mut touch = None;

        if action.starts_with("TOUCH(") && action.ends_with(')') {
            let inner = &action[6..action.len() - 1];
            if let Some((xs, ys)) = inner.split_once(';') .or_else(|| inner.split_once(' ')) .or_else(|| inner.split_once('/')) {
                if let (Ok(x), Ok(y)) = (xs.trim().parse::<u8>(), ys.trim().parse::<u8>()) {
                    touch = Some((x, y));
                }
            }
        } else {
            for tok in action.split('+') {
                match tok.trim() {
                    "A" => key_mask |= KEY_A,
                    "B" => key_mask |= KEY_B,
                    "SELECT" => key_mask |= KEY_SELECT,
                    "START" => key_mask |= KEY_START,
                    "RIGHT" => key_mask |= KEY_RIGHT,
                    "LEFT" => key_mask |= KEY_LEFT,
                    "UP" => key_mask |= KEY_UP,
                    "DOWN" => key_mask |= KEY_DOWN,
                    "R" => key_mask |= KEY_R,
                    "L" => key_mask |= KEY_L,
                    "X" => ext_mask |= EXT_X,
                    "Y" => ext_mask |= EXT_Y,
                    _ => {}
                }
            }
        }

        events.push(ScriptEvent {
            frame,
            duration: 10,
            key_mask,
            ext_mask,
            touch,
        });
    }
    events
}

fn save_dual_screen_png(path: &Path, top: &[u32; 256 * 192], bottom: &[u32; 256 * 192]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create_dir_all failed: {e}"))?;
    }
    let file = File::create(path).map_err(|e| format!("create png failed: {e}"))?;
    let w = BufWriter::new(file);
    let mut encoder = png::Encoder::new(w, 256, 384);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| format!("png header failed: {e}"))?;

    let mut rgba = vec![0u8; 256 * 384 * 4];
    for (i, &px) in top.iter().enumerate() {
        let o = i * 4;
        rgba[o] = ((px >> 16) & 0xFF) as u8;
        rgba[o + 1] = ((px >> 8) & 0xFF) as u8;
        rgba[o + 2] = (px & 0xFF) as u8;
        rgba[o + 3] = 255;
    }
    for (i, &px) in bottom.iter().enumerate() {
        let o = (256 * 192 + i) * 4;
        rgba[o] = ((px >> 16) & 0xFF) as u8;
        rgba[o + 1] = ((px >> 8) & 0xFF) as u8;
        rgba[o + 2] = (px & 0xFF) as u8;
        rgba[o + 3] = 255;
    }

    writer
        .write_image_data(&rgba)
        .map_err(|e| format!("png write failed: {e}"))?;
    Ok(())
}

pub fn run(
    config: RunConfig,
    dispatch_arm9: fn(u32, Option<u32>) -> Option<RecompFn>,
    dispatch_arm7: fn(u32) -> Option<RecompFn>,
) -> Result<(), String> {
    let rom_bytes = std::fs::read(&config.rom_path)
        .map_err(|e| format!("Failed to read ROM {:?}: {e}", config.rom_path))?;
    let save_path = config.rom_path.with_extension("sav");
    let rom = sj_nds::NdsRom::from_bytes(rom_bytes)?;
    let mut sys = NativeSystem::from_rom(&rom, Some(save_path), dispatch_arm9, dispatch_arm7);

    if let Some(s3d) = config.res_3d {
        sys.set_3d_scale(s3d as usize);
    }
    if config.headless {
        run_headless(&mut sys, &config)
    } else {
        run_gui(sys, config)
    }
}

fn run_headless(sys: &mut NativeSystem, config: &RunConfig) -> Result<(), String> {
    let script = config
        .input_script
        .as_deref()
        .map(parse_input_script)
        .unwrap_or_default();

    let total_frames = config.frames.max(1);
    let start = Instant::now();

    for frame in 0..total_frames {
        let mut key_pressed = 0u16;
        let mut ext_pressed = 0u16;
        let mut touch_pt: Option<(u8, u8)> = None;

        for ev in &script {
            if frame >= ev.frame && frame < ev.frame + ev.duration {
                key_pressed |= ev.key_mask;
                ext_pressed |= ev.ext_mask;
                if ev.touch.is_some() {
                    touch_pt = ev.touch;
                }
            }
        }

        sys.set_keys(key_pressed, ext_pressed);
        sys.set_touch(touch_pt);
        sys.run_frame()?;

        if let Some(dir) = &config.screenshot_dir {
            if frame % 60 == 0 || frame + 1 == total_frames {
                let path = dir.join(format!("frame_{frame:05}.png"));
                let top = sys.framebuffer_top();
                let bot = sys.framebuffer_bottom();
                save_dual_screen_png(&path, top, bot)?;
            }
        }
    }

    let elapsed = start.elapsed().as_secs_f64().max(1e-6);
    let fps = total_frames as f64 / elapsed;
    let top_non_black = sys.framebuffer_top().iter().filter(|&&p| (p & 0x00FF_FFFF) != 0).count();
    let bot_non_black = sys.framebuffer_bottom().iter().filter(|&&p| (p & 0x00FF_FFFF) != 0).count();

    println!(
        "[Headless] {} frames in {:.2}s ({:.1} FPS) | Top non-black: {} | Bottom non-black: {} | IRQs(A9/A7): {}/{} | Audio samples: {} (non-zero: {}, peak: {})",
        total_frames,
        elapsed,
        fps,
        top_non_black,
        bot_non_black,
        sys.arm9_irq_count(),
        sys.arm7_irq_count(),
        sys.audio_samples_generated(),
        sys.audio_non_zero_samples(),
        sys.audio_peak_sample(),
    );
    println!(
        "  ARM9: PC=0x{:08X} CPSR=0x{:08X} HALT={} IME={} IE=0x{:X} IF=0x{:X} recent={:08X?}",
        sys.arm9.r[15], sys.arm9.cpsr, sys.arm9.halted, sys.bus.ime9, sys.bus.ie9, sys.bus.if9, sys.arm9.recent_trace()
    );
    println!(
        "  ARM7: PC=0x{:08X} CPSR=0x{:08X} HALT={} IME={} IE=0x{:X} IF=0x{:X} recent={:08X?}",
        sys.arm7.r[15], sys.arm7.cpsr, sys.arm7.halted, sys.bus.ime7, sys.bus.ie7, sys.bus.if7, sys.arm7.recent_trace()
    );
    println!(
        "  IPC_SYNC: A9->A7=0x{:X} A7->A9=0x{:X} | DISPCNT_A=0x{:08X} DISPCNT_B=0x{:08X} | MB_A=0x{:04X} MB_B=0x{:04X} | CAP=0x{:08X} POW=0x{:04X}",
        sys.bus.ipc.sync9_out, sys.bus.ipc.sync7_out,
        sys.bus.ppu.read_io(0, 0), sys.bus.ppu.read_io(1, 0),
        sys.bus.ppu.read_io(0, 0x6C) & 0xFFFF, sys.bus.ppu.read_io(1, 0x6C) & 0xFFFF,
        sys.bus.ppu.dispcapcnt, sys.bus.powcnt1
    );
    let nz = |v: &[u8]| v.iter().filter(|&&b| b != 0).count();
    println!(
        "  VRAM non-zero bytes: A={} B={} C={} D={} Pal={} | VRAMCNT={:02X?}",
        nz(&sys.bus.vram_a), nz(&sys.bus.vram_b), nz(&sys.bus.vram_c), nz(&sys.bus.vram_d),
        nz(&sys.bus.palette[..]), sys.bus.vramcnt
    );

    sys.flush_save();
    Ok(())
}

struct AudioRing {
    q: VecDeque<f32>,
    last_l: f32,
    last_r: f32,
}

impl AudioRing {
    fn pop_stereo(&mut self) -> (f32, f32) {
        if self.q.len() >= 2 {
            let l = self.q.pop_front().unwrap();
            let r = self.q.pop_front().unwrap();
            self.last_l = l;
            self.last_r = r;
            (l, r)
        } else {
            // Soft exponential decay on underrun instead of popping to 0.0
            self.last_l *= 0.992;
            self.last_r *= 0.992;
            (self.last_l, self.last_r)
        }
    }
}

struct AudioSink {
    stream: Option<cpal::Stream>,
    paused: bool,
    ring: Arc<Mutex<AudioRing>>,
    out_rate: u32,
    resample_pos: f64,
    prev_l: f32,
    prev_r: f32,
}

impl AudioSink {
    fn new() -> Self {
        let ring = Arc::new(Mutex::new(AudioRing {
            q: VecDeque::with_capacity(32768),
            last_l: 0.0,
            last_r: 0.0,
        }));
        let host = cpal::default_host();
        let mut out_rate = 48000u32;

        let stream = match host.default_output_device() {
            Some(dev) => match dev.default_output_config() {
                Ok(supported) => {
                    let sample_format = supported.sample_format();
                    let config: cpal::StreamConfig = supported.into();
                    out_rate = config.sample_rate.0;
                    let channels = config.channels as usize;
                    eprintln!(
                        "[Audio] Opening output device: {} Hz, {} ch, {:?}",
                        out_rate, channels, sample_format
                    );
                    let ring_cb = Arc::clone(&ring);
                    let build_res = match sample_format {
                        cpal::SampleFormat::F32 => dev.build_output_stream(
                            &config,
                            move |data: &mut [f32], _| {
                                if let Ok(mut ar) = ring_cb.lock() {
                                    for frame in data.chunks_mut(channels.max(1)) {
                                        let (l, r) = ar.pop_stereo();
                                        for (ci, s) in frame.iter_mut().enumerate() {
                                            *s = if ci == 0 { l } else if ci == 1 { r } else { (l + r) * 0.5 };
                                        }
                                    }
                                } else {
                                    data.fill(0.0);
                                }
                            },
                            |err| eprintln!("[Audio] Stream error: {err}"),
                            None,
                        ),
                        cpal::SampleFormat::I16 => dev.build_output_stream(
                            &config,
                            move |data: &mut [i16], _| {
                                if let Ok(mut ar) = ring_cb.lock() {
                                    for frame in data.chunks_mut(channels.max(1)) {
                                        let (lf, rf) = ar.pop_stereo();
                                        let l = (lf.clamp(-1.0, 1.0) * 32767.0) as i16;
                                        let r = (rf.clamp(-1.0, 1.0) * 32767.0) as i16;
                                        for (ci, s) in frame.iter_mut().enumerate() {
                                            *s = if ci == 0 { l } else if ci == 1 { r } else { ((l as i32 + r as i32) / 2) as i16 };
                                        }
                                    }
                                } else {
                                    data.fill(0);
                                }
                            },
                            |err| eprintln!("[Audio] Stream error: {err}"),
                            None,
                        ),
                        cpal::SampleFormat::U16 => dev.build_output_stream(
                            &config,
                            move |data: &mut [u16], _| {
                                if let Ok(mut ar) = ring_cb.lock() {
                                    for frame in data.chunks_mut(channels.max(1)) {
                                        let (lf, rf) = ar.pop_stereo();
                                        let l = ((lf.clamp(-1.0, 1.0) * 0.5 + 0.5) * 65535.0) as u16;
                                        let r = ((rf.clamp(-1.0, 1.0) * 0.5 + 0.5) * 65535.0) as u16;
                                        for (ci, s) in frame.iter_mut().enumerate() {
                                            *s = if ci == 0 { l } else if ci == 1 { r } else { ((l as u32 + r as u32) / 2) as u16 };
                                        }
                                    }
                                } else {
                                    data.fill(32768);
                                }
                            },
                            |err| eprintln!("[Audio] Stream error: {err}"),
                            None,
                        ),
                        _ => Err(cpal::BuildStreamError::StreamConfigNotSupported),
                    };
                    match build_res {
                        Ok(s) => {
                            if let Err(e) = s.play() {
                                eprintln!("[Audio] Failed to start stream: {e}");
                                None
                            } else {
                                Some(s)
                            }
                        }
                        Err(e) => {
                            eprintln!("[Audio] Failed to build stream: {e}");
                            None
                        }
                    }
                }
                Err(e) => {
                    eprintln!("[Audio] Failed to get default output config: {e}");
                    None
                }
            },
            None => {
                eprintln!("[Audio] No default output device found");
                None
            }
        };

        Self {
            stream,
            paused: false,
            ring,
            out_rate,
            resample_pos: 0.0,
            prev_l: 0.0,
            prev_r: 0.0,
        }
    }

    fn set_paused(&mut self, pause: bool) {
        if self.paused == pause {
            return;
        }
        self.paused = pause;
        if let Some(ref s) = self.stream {
            if pause {
                let _ = s.pause();
            } else {
                let _ = s.play();
            }
        }
    }

    fn push_samples(&mut self, samples: &[i16], gain: f32, rate_mult: f64) {
        const NDS_RATE: f64 = 32728.5;
        const TARGET_FRAMES: f64 = 3072.0; // ~64ms at 48 kHz
        if rate_mult <= 0.0 {
            // Uncapped fast-forward: skip queuing to avoid buffer saturation & crackling
            return;
        }
        let base_step = (NDS_RATE * rate_mult) / (self.out_rate.max(1) as f64);
        let frames = samples.len() / 2;
        if frames == 0 {
            return;
        }
        let gain = gain.clamp(0.0, 2.0);
        if let Ok(mut ar) = self.ring.lock() {
            let cur_frames = (ar.q.len() / 2) as f64;
            // Adaptive rate control keeps ring near TARGET_FRAMES with zero drops/underruns
            let drift = ((cur_frames - TARGET_FRAMES) / TARGET_FRAMES) * 0.015;
            let step = base_step * (1.0 + drift.clamp(-0.02, 0.02));
            // Only drop if catastrophically backed up (> 12288 stereo frames = 24576 floats)
            while ar.q.len() > 24576 {
                ar.q.pop_front();
                ar.q.pop_front();
            }
            for i in 0..frames {
                let l = (samples[i * 2] as f32 / 32768.0) * gain;
                let r = (samples[i * 2 + 1] as f32 / 32768.0) * gain;
                while self.resample_pos < 1.0 {
                    let t = self.resample_pos as f32;
                    ar.q.push_back(self.prev_l + (l - self.prev_l) * t);
                    ar.q.push_back(self.prev_r + (r - self.prev_r) * t);
                    self.resample_pos += step;
                }
                self.resample_pos -= 1.0;
                self.prev_l = l;
                self.prev_r = r;
            }
        }
    }
}

#[derive(Clone, Copy)]
struct BilinearTap {
    i0: usize,
    i1: usize,
    w1: u32, // 0..=256 fixed-point weight for i1
}

fn build_bilinear_taps(dst_len: usize, src_len: usize) -> Vec<BilinearTap> {
    let denom = dst_len.saturating_sub(1).max(1) as u64;
    let src_max = src_len.saturating_sub(1);
    (0..dst_len)
        .map(|i| {
            let pos_fp = ((i as u64) * (src_max as u64) * 256) / denom;
            let i0 = ((pos_fp >> 8) as usize).min(src_max);
            let i1 = (i0 + 1).min(src_max);
            let w1 = (pos_fp & 0xFF) as u32;
            BilinearTap { i0, i1, w1 }
        })
        .collect()
}

#[inline]
fn sample_bilinear_fp(fb: &[u32; 256 * 192], xt: BilinearTap, yt: BilinearTap) -> u32 {
    let row0 = yt.i0 * 256;
    let row1 = yt.i1 * 256;
    let c00 = fb[row0 + xt.i0];
    let c10 = fb[row0 + xt.i1];
    let c01 = fb[row1 + xt.i0];
    let c11 = fb[row1 + xt.i1];
    let wx1 = xt.w1;
    let wx0 = 256 - wx1;
    let wy1 = yt.w1;
    let wy0 = 256 - wy1;
    let rb0 = ((c00 & 0x00FF_00FF) * wx0 + (c10 & 0x00FF_00FF) * wx1) >> 8;
    let rb1 = ((c01 & 0x00FF_00FF) * wx0 + (c11 & 0x00FF_00FF) * wx1) >> 8;
    let rb = (((rb0 & 0x00FF_00FF) * wy0 + (rb1 & 0x00FF_00FF) * wy1) >> 8) & 0x00FF_00FF;
    let g0 = (((c00 >> 8) & 0xFF) * wx0 + ((c10 >> 8) & 0xFF) * wx1) >> 8;
    let g1 = (((c01 >> 8) & 0xFF) * wx0 + ((c11 >> 8) & 0xFF) * wx1) >> 8;
    let g = ((g0 * wy0 + g1 * wy1) >> 8) & 0xFF;
    rb | (g << 8)
}

fn compute_screen_rects(
    w: usize,
    h: usize,
    side_by_side: bool,
    keep_aspect: bool,
) -> ((usize, usize, usize, usize), (usize, usize, usize, usize)) {
    if !keep_aspect {
        if side_by_side {
            let hw = w / 2;
            ((0, 0, hw, h), (hw, 0, w - hw, h))
        } else {
            let hh = h / 2;
            ((0, 0, w, hh), (0, hh, w, h - hh))
        }
    } else if side_by_side {
        // Total aspect 512:192
        let scale_w = w as f64 / 512.0;
        let scale_h = h as f64 / 192.0;
        let s = scale_w.min(scale_h);
        let tw = ((512.0 * s).round() as usize).clamp(2, w);
        let th = ((192.0 * s).round() as usize).clamp(1, h);
        let ox = (w - tw) / 2;
        let oy = (h - th) / 2;
        let hw = tw / 2;
        ((ox, oy, hw, th), (ox + hw, oy, tw - hw, th))
    } else {
        // Total aspect 256:384
        let scale_w = w as f64 / 256.0;
        let scale_h = h as f64 / 384.0;
        let s = scale_w.min(scale_h);
        let tw = ((256.0 * s).round() as usize).clamp(1, w);
        let th = ((384.0 * s).round() as usize).clamp(2, h);
        let ox = (w - tw) / 2;
        let oy = (h - th) / 2;
        let hh = th / 2;
        ((ox, oy, tw, hh), (ox, oy + hh, tw, th - hh))
    }
}

struct GuiApp {
    sys: NativeSystem,
    config: RunConfig,
    settings: UserSettings,
    settings_path: PathBuf,
    state_path: PathBuf,
    overlay: SettingsOverlay,
    gamepad: Gamepad,
    paused: bool,
    window: Option<Arc<Window>>,
    surface: Option<softbuffer::Surface<Arc<Window>, Arc<Window>>>,
    surface_size: (u32, u32),
    scale_layout: (usize, usize, bool, bool),
    top_rect: (usize, usize, usize, usize),
    bottom_rect: (usize, usize, usize, usize),
    top_sx: Vec<usize>,
    top_sy: Vec<usize>,
    bot_sx: Vec<usize>,
    bot_sy: Vec<usize>,
    top_bx: Vec<BilinearTap>,
    top_by: Vec<BilinearTap>,
    bot_bx: Vec<BilinearTap>,
    bot_by: Vec<BilinearTap>,
    is_fullscreen: bool,
    audio: AudioSink,
    keys: u16,
    ext_keys: u16,
    mouse_down: bool,
    mouse_pos: (f64, f64),
    touch: Option<(u8, u8)>,
    frame_count: u64,
    last_frame: Instant,
    fps_display: f64,
    fps_frames: u32,
    fps_timer: Instant,
    audio_scratch: Vec<i16>,
}

impl GuiApp {
    fn logical_dims(&self) -> (u32, u32) {
        self.settings.logical_dims()
    }

    fn clear_inputs(&mut self) {
        self.keys = 0;
        self.ext_keys = 0;
        self.mouse_down = false;
        self.touch = None;
    }

    fn sync_audio_pause(&mut self) {
        self.audio.set_paused(self.overlay.open || self.paused);
    }

    fn quick_save(&mut self) {
        match self.sys.save_state_to_file(&self.state_path) {
            Ok(()) => {
                eprintln!("[State] Saved to {}", self.state_path.display());
                self.overlay.set_status("Quick Save OK!");
            }
            Err(e) => {
                eprintln!("[State] Save error: {}", e);
                self.overlay.set_status("Quick Save failed");
            }
        }
    }

    fn quick_load(&mut self) {
        match self.sys.load_state_from_file(&self.state_path) {
            Ok(()) => {
                self.sys.set_3d_scale(self.settings.res_3d as usize);
                self.sys.set_spu_linear_interp(self.settings.spu_interp);
                self.last_frame = Instant::now();
                eprintln!("[State] Loaded from {}", self.state_path.display());
                self.overlay.set_status("Quick Load OK!");
            }
            Err(e) => {
                eprintln!("[State] Load error: {}", e);
                self.overlay.set_status("No save state found");
            }
        }
    }

    fn apply_video_settings(&mut self) {
        self.sys.set_3d_scale(self.settings.res_3d as usize);
        if let Some(win) = &self.window {
            if self.settings.fullscreen != self.is_fullscreen {
                if self.settings.fullscreen {
                    win.set_fullscreen(Some(Fullscreen::Borderless(None)));
                } else {
                    win.set_fullscreen(None);
                }
                self.is_fullscreen = self.settings.fullscreen;
            }
            if !self.settings.fullscreen {
                let (w, h) = self.logical_dims();
                let _ = win.request_inner_size(LogicalSize::new(w, h));
            }
            win.request_redraw();
        }
        self.scale_layout = (0, 0, false, false);
        self.settings.save(&self.settings_path);
    }

    fn handle_overlay_action(&mut self, action: OverlayAction) {
        match action {
            OverlayAction::None => {}
            OverlayAction::Close => {
                self.settings.save(&self.settings_path);
                self.last_frame = Instant::now();
                self.sync_audio_pause();
            }
            OverlayAction::ApplyVideo => {
                self.apply_video_settings();
            }
            OverlayAction::ApplyAudio => {
                self.sys.set_spu_linear_interp(self.settings.spu_interp);
                self.settings.save(&self.settings_path);
            }
            OverlayAction::SettingsChanged => {
                self.settings.save(&self.settings_path);
            }
            OverlayAction::FlushSave => {
                self.sys.flush_save();
            }
            OverlayAction::QuickSave => {
                self.quick_save();
            }
            OverlayAction::QuickLoad => {
                self.quick_load();
            }
            OverlayAction::SoftReset => {
                if let Err(e) = self.sys.soft_reset() {
                    eprintln!("[Reset] Failed: {}", e);
                }
                self.clear_inputs();
                self.paused = false;
                self.last_frame = Instant::now();
                self.sync_audio_pause();
            }
            OverlayAction::Screenshot => {
                let dir = self
                    .config
                    .screenshot_dir
                    .clone()
                    .unwrap_or_else(|| PathBuf::from("screenshots"));
                let path = dir.join(format!("screenshot_{:06}.png", self.frame_count));
                let _ = save_dual_screen_png(
                    &path,
                    self.sys.framebuffer_top(),
                    self.sys.framebuffer_bottom(),
                );
            }
        }
        if let Some(win) = &self.window {
            win.request_redraw();
        }
    }

    fn update_touch_from_mouse(&mut self) {
        if !self.mouse_down || self.overlay.open {
            self.touch = None;
            return;
        }
        let (bx, by, bw, bh) = self.bottom_rect;
        if bw == 0 || bh == 0 {
            self.touch = None;
            return;
        }
        let mx = self.mouse_pos.0;
        let my = self.mouse_pos.1;
        if mx >= bx as f64 && mx < (bx + bw) as f64 && my >= by as f64 && my < (by + bh) as f64 {
            let nx = (mx - bx as f64) / bw as f64;
            let ny = (my - by as f64) / bh as f64;
            let tx = (nx * 255.0).clamp(0.0, 255.0) as u8;
            let ty = (ny * 191.0).clamp(0.0, 191.0) as u8;
            self.touch = Some((tx, ty));
        } else {
            self.touch = None;
        }
    }

    fn present(&mut self) {
        let (Some(win), Some(surface)) = (&self.window, &mut self.surface) else {
            return;
        };
        let size = win.inner_size();
        let w = size.width;
        let h = size.height;
        if w == 0 || h == 0 {
            return;
        }
        if self.surface_size != (w, h) {
            let _ = surface.resize(
                NonZeroU32::new(w).unwrap(),
                NonZeroU32::new(h).unwrap(),
            );
            self.surface_size = (w, h);
        }
        let Ok(mut buf) = surface.buffer_mut() else {
            return;
        };

        let wu = w as usize;
        let hu = h as usize;
        if self.scale_layout != (wu, hu, self.settings.side_by_side, self.settings.keep_aspect) {
            let (tr, br) = compute_screen_rects(
                wu,
                hu,
                self.settings.side_by_side,
                self.settings.keep_aspect,
            );
            self.top_rect = tr;
            self.bottom_rect = br;
            self.top_sx = (0..tr.2)
                .map(|x| (x * 256 / tr.2.max(1)).min(255))
                .collect();
            self.top_sy = (0..tr.3)
                .map(|y| (y * 192 / tr.3.max(1)).min(191))
                .collect();
            self.bot_sx = (0..br.2)
                .map(|x| (x * 256 / br.2.max(1)).min(255))
                .collect();
            self.bot_sy = (0..br.3)
                .map(|y| (y * 192 / br.3.max(1)).min(191))
                .collect();
            self.top_bx = build_bilinear_taps(tr.2, 256);
            self.top_by = build_bilinear_taps(tr.3, 192);
            self.bot_bx = build_bilinear_taps(br.2, 256);
            self.bot_by = build_bilinear_taps(br.3, 192);
            self.scale_layout = (wu, hu, self.settings.side_by_side, self.settings.keep_aspect);
        }

        let (tx, ty, tw, th) = self.top_rect;
        let (bx, by, bw, bh) = self.bottom_rect;
        if self.settings.keep_aspect && (tw * th + bw * bh < wu * hu) {
            buf[..wu * hu].fill(0);
        }

        let top = self.sys.framebuffer_top();
        let bot = self.sys.framebuffer_bottom();

        if self.settings.bilinear {
            for y in 0..th {
                let yt = self.top_by[y];
                let dst = &mut buf[(ty + y) * wu + tx..(ty + y) * wu + tx + tw];
                for x in 0..tw {
                    dst[x] = sample_bilinear_fp(top, self.top_bx[x], yt);
                }
            }
            for y in 0..bh {
                let yt = self.bot_by[y];
                let dst = &mut buf[(by + y) * wu + bx..(by + y) * wu + bx + bw];
                for x in 0..bw {
                    dst[x] = sample_bilinear_fp(bot, self.bot_bx[x], yt);
                }
            }
        } else {
            for y in 0..th {
                let row_off = self.top_sy[y] * 256;
                let dst = &mut buf[(ty + y) * wu + tx..(ty + y) * wu + tx + tw];
                for x in 0..tw {
                    dst[x] = top[row_off + self.top_sx[x]] & 0x00FF_FFFF;
                }
            }
            for y in 0..bh {
                let row_off = self.bot_sy[y] * 256;
                let dst = &mut buf[(by + y) * wu + bx..(by + y) * wu + bx + bw];
                for x in 0..bw {
                    dst[x] = bot[row_off + self.bot_sx[x]] & 0x00FF_FFFF;
                }
            }
        }

        // Composite internal HD 3D framebuffer onto Engine A's screen when 3D scale > 1x
        let (hd_fb, hd_scale) = self.sys.bus.gx.framebuffer_hd();
        if hd_scale > 1 && hd_fb.len() == (256 * hd_scale) * (192 * hd_scale) {
            let (ax, ay, aw, ah) = if self.sys.bus.ppu.presented_top_is_a {
                self.top_rect
            } else {
                self.bottom_rect
            };
            let hd_w = 256 * hd_scale;
            let hd_h = 192 * hd_scale;
            let meta = &self.sys.bus.ppu.presented_bg0_3d_meta;
            let under = &self.sys.bus.ppu.presented_under_3d;
            let mb_lines = &self.sys.bus.ppu.presented_mb_a_lines;
            for y in 0..ah {
                let sy_hd = (y * hd_h / ah.max(1)).min(hd_h - 1);
                let sy256 = sy_hd / hd_scale;
                let mb = mb_lines[sy256];
                let hd_row = sy_hd * hd_w;
                let p2d_row = sy256 * 256;
                let dst = &mut buf[(ay + y) * wu + ax..(ay + y) * wu + ax + aw];
                for x in 0..aw {
                    let sx_hd = (x * hd_w / aw.max(1)).min(hd_w - 1);
                    let p2d_idx = p2d_row + (sx_hd / hd_scale);
                    let m = meta[p2d_idx];
                    if m == 0 {
                        continue;
                    }
                    let px3d = hd_fb[hd_row + sx_hd];
                    let a = (px3d >> 24) & 0x1F;
                    let col = if a == 0 {
                        under[p2d_idx]
                    } else if a < 31 && m == 2 {
                        let aa = a + 1;
                        let inv = 32 - aa;
                        let u = under[p2d_idx];
                        let r = ((((px3d >> 16) & 0xFF) * aa + ((u >> 16) & 0xFF) * inv) >> 5).min(255);
                        let g = ((((px3d >> 8) & 0xFF) * aa + ((u >> 8) & 0xFF) * inv) >> 5).min(255);
                        let b = (((px3d & 0xFF) * aa + (u & 0xFF) * inv) >> 5).min(255);
                        (r << 16) | (g << 8) | b
                    } else {
                        px3d & 0x00FF_FFFF
                    };
                    dst[x] = apply_master_brightness(col, mb);
                }
            }
        }

        if self.settings.show_fps && !self.overlay.open {
            draw_fps_badge(&mut buf, wu, hu, self.fps_display);
        }
        if self.paused && !self.overlay.open {
            draw_paused_badge(&mut buf, wu, hu);
        }
        if self.overlay.open {
            self.overlay.draw_overlay(&mut buf, wu, hu, &self.settings);
        }

        let _ = buf.present();
    }
}

impl ApplicationHandler for GuiApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let (w, h) = self.logical_dims();
        let mut attrs = Window::default_attributes()
            .with_title("Shin Megami Tensei: Strange Journey (Native Recomp) [Esc: Settings]")
            .with_inner_size(LogicalSize::new(w, h));
        if self.settings.fullscreen {
            attrs = attrs.with_fullscreen(Some(Fullscreen::Borderless(None)));
        }
        if let Ok(win) = event_loop.create_window(attrs) {
            let win = Arc::new(win);
            if let Ok(ctx) = softbuffer::Context::new(Arc::clone(&win)) {
                if let Ok(surface) = softbuffer::Surface::new(&ctx, Arc::clone(&win)) {
                    self.surface = Some(surface);
                }
            }
            self.window = Some(win);
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                self.settings.save(&self.settings_path);
                self.sys.flush_save();
                event_loop.exit();
            }
            WindowEvent::Focused(false) | WindowEvent::CursorLeft { .. } => {
                self.clear_inputs();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let pressed = event.state == ElementState::Pressed;
                let fresh_press = pressed && !event.repeat;
                if let PhysicalKey::Code(code) = event.physical_key {
                    if self.overlay.open {
                        let allow_repeat = matches!(
                            code,
                            KeyCode::ArrowUp | KeyCode::ArrowDown | KeyCode::ArrowLeft | KeyCode::ArrowRight
                        ) && self.overlay.rebinding.is_none();
                        if fresh_press || (pressed && allow_repeat) {
                            let action = self.overlay.handle_key(code, &mut self.settings);
                            self.handle_overlay_action(action);
                        }
                        return;
                    }
                    if fresh_press && (code == KeyCode::Escape || code == KeyCode::F1) {
                        self.overlay.toggle();
                        self.clear_inputs();
                        self.sync_audio_pause();
                        if let Some(win) = &self.window {
                            win.request_redraw();
                        }
                    } else if fresh_press && code == KeyCode::Tab {
                        self.settings.side_by_side = !self.settings.side_by_side;
                        self.apply_video_settings();
                    } else if fresh_press && code == KeyCode::F5 {
                        self.quick_save();
                    } else if fresh_press && code == KeyCode::F8 {
                        self.quick_load();
                        if let Some(win) = &self.window {
                            win.request_redraw();
                        }
                    } else if fresh_press
                        && (code == KeyCode::Pause
                            || (code == KeyCode::KeyP
                                && self.settings.bindings.mask_for_key(KeyCode::KeyP) == (0, 0)))
                    {
                        self.paused = !self.paused;
                        if self.paused {
                            self.clear_inputs();
                        } else {
                            self.last_frame = Instant::now();
                        }
                        self.sync_audio_pause();
                        if let Some(win) = &self.window {
                            win.request_redraw();
                        }
                    } else if fresh_press && code == KeyCode::F12 {
                        let dir = self
                            .config
                            .screenshot_dir
                            .clone()
                            .unwrap_or_else(|| PathBuf::from("screenshots"));
                        let path = dir.join(format!("screenshot_{:06}.png", self.frame_count));
                        let _ = save_dual_screen_png(
                            &path,
                            self.sys.framebuffer_top(),
                            self.sys.framebuffer_bottom(),
                        );
                    } else if !self.paused {
                        let (km, em) = self.settings.bindings.mask_for_key(code);
                        if pressed {
                            self.keys |= km;
                            self.ext_keys |= em;
                        } else {
                            self.keys &= !km;
                            self.ext_keys &= !em;
                        }
                    }
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.mouse_pos = (position.x, position.y);
                if self.overlay.open {
                    if self.overlay.handle_mouse_move(position.x, position.y) {
                        if let Some(win) = &self.window {
                            win.request_redraw();
                        }
                    }
                } else {
                    self.update_touch_from_mouse();
                }
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => {
                if self.overlay.open {
                    if state == ElementState::Pressed {
                        let action = self.overlay.handle_mouse_click(
                            self.mouse_pos.0,
                            self.mouse_pos.1,
                            &mut self.settings,
                        );
                        self.handle_overlay_action(action);
                    }
                } else {
                    self.mouse_down = state == ElementState::Pressed;
                    self.update_touch_from_mouse();
                }
            }
            WindowEvent::RedrawRequested => {
                self.present();
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let gp = if self.settings.gamepad {
            self.gamepad.poll()
        } else {
            Default::default()
        };
        if gp.menu_pressed {
            self.overlay.toggle();
            self.clear_inputs();
            self.sync_audio_pause();
            if !self.overlay.open {
                self.last_frame = Instant::now();
            }
            if let Some(win) = &self.window {
                win.request_redraw();
            }
        }

        if self.overlay.open || self.paused {
            if self.overlay.open && self.overlay.tick_status() {
                if let Some(win) = &self.window {
                    win.request_redraw();
                }
            }
            event_loop.set_control_flow(ControlFlow::WaitUntil(
                Instant::now() + Duration::from_millis(50),
            ));
            return;
        }
        let frame_dur = self.settings.speed.frame_duration();
        let now = Instant::now();
        let should_run = frame_dur.is_zero() || now.duration_since(self.last_frame) >= frame_dur;
        if should_run {
            if frame_dur.is_zero() {
                self.last_frame = now;
            } else {
                self.last_frame += frame_dur;
                if now.duration_since(self.last_frame) > frame_dur * 3 {
                    self.last_frame = now;
                }
            }
            self.sys
                .set_keys(self.keys | gp.key_mask, self.ext_keys | gp.ext_mask);
            self.sys.set_touch(self.touch);
            if let Err(e) = self.sys.run_frame() {
                eprintln!("Frame error: {}", e);
                self.settings.save(&self.settings_path);
                self.sys.flush_save();
                event_loop.exit();
                return;
            }
            self.frame_count += 1;
            self.fps_frames += 1;
            let fps_elapsed = now.duration_since(self.fps_timer).as_secs_f64();
            if fps_elapsed >= 0.5 {
                self.fps_display = self.fps_frames as f64 / fps_elapsed;
                self.fps_frames = 0;
                self.fps_timer = now;
            }

            self.audio_scratch.clear();
            self.sys.drain_audio_samples(&mut self.audio_scratch);
            if !self.audio_scratch.is_empty() {
                self.audio.push_samples(
                    &self.audio_scratch,
                    self.settings.audio_gain(),
                    self.settings.speed.audio_rate_multiplier(),
                );
            }

            if let Some(win) = &self.window {
                win.request_redraw();
            }
        }
        if frame_dur.is_zero() {
            event_loop.set_control_flow(ControlFlow::Poll);
        } else {
            let next_frame = self.last_frame + frame_dur;
            if next_frame <= Instant::now() {
                event_loop.set_control_flow(ControlFlow::Poll);
            } else {
                event_loop.set_control_flow(ControlFlow::WaitUntil(next_frame));
            }
        }
    }
}

fn run_gui(mut sys: NativeSystem, config: RunConfig) -> Result<(), String> {
    let settings_path = config.rom_path.with_file_name("strange-journey.cfg");
    let state_path = config.rom_path.with_extension("state");
    let mut settings = UserSettings::load(&settings_path).unwrap_or_default();
    if let Some(sc) = config.scale {
        settings.scale = sc.clamp(1, 5);
    }
    if let Some(s3d) = config.res_3d {
        settings.res_3d = s3d.clamp(1, 4);
    }
    sys.set_3d_scale(settings.res_3d as usize);
    sys.set_spu_linear_interp(settings.spu_interp);

    let event_loop = EventLoop::new().map_err(|e| format!("winit EventLoop failed: {e}"))?;
    let now = Instant::now();
    let is_fullscreen = settings.fullscreen;
    let mut app = GuiApp {
        sys,
        config,
        settings,
        settings_path,
        state_path,
        overlay: SettingsOverlay::new(),
        gamepad: Gamepad::new(),
        paused: false,
        window: None,
        surface: None,
        surface_size: (0, 0),
        scale_layout: (0, 0, false, false),
        top_rect: (0, 0, 0, 0),
        bottom_rect: (0, 0, 0, 0),
        top_sx: Vec::new(),
        top_sy: Vec::new(),
        bot_sx: Vec::new(),
        bot_sy: Vec::new(),
        top_bx: Vec::new(),
        top_by: Vec::new(),
        bot_bx: Vec::new(),
        bot_by: Vec::new(),
        is_fullscreen,
        audio: AudioSink::new(),
        keys: 0,
        ext_keys: 0,
        mouse_down: false,
        mouse_pos: (0.0, 0.0),
        touch: None,
        frame_count: 0,
        last_frame: now,
        fps_display: 60.0,
        fps_frames: 0,
        fps_timer: now,
        audio_scratch: Vec::with_capacity(2048),
    };
    event_loop
        .run_app(&mut app)
        .map_err(|e| format!("winit run_app failed: {e}"))
}
