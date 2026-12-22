//! Nintendo DS 2D Picture Processing Unit (PPU) — Engine A (Main) and Engine B (Sub)
//!
//! Supports:
//! - Display modes 0..5, Display Off, Direct VRAM LCDC display
//! - Text BGs (4bpp, 8bpp, extended palettes)
//! - Affine BGs (rotation/scaling)
//! - Extended BGs (16-bit direct bitmap, 256-color bitmap, extended affine tilemap)
//! - BG0 3D layer compositing on Engine A
//! - OBJ sprites (normal & affine, 1D/2D mapping, 4bpp/8bpp/16-bit bitmap, semi-transparent, ext palettes)
//! - Color Special Effects (Alpha blending, Brightness Increase, Brightness Decrease)
//! - Master Brightness (+/-)
//! - POWCNT1 display swap

use crate::bus::VramBanks;

/// Convert NDS 15-bit BGR555 to 0x00RRGGBB (softbuffer format)
#[inline]
pub fn rgb555_to_u32(c: u16) -> u32 {
    let r = (c & 0x1F) as u32;
    let g = ((c >> 5) & 0x1F) as u32;
    let b = ((c >> 10) & 0x1F) as u32;
    let r8 = (r << 3) | (r >> 2);
    let g8 = (g << 3) | (g >> 2);
    let b8 = (b << 3) | (b >> 2);
    (r8 << 16) | (g8 << 8) | b8
}

#[inline]
pub fn apply_master_brightness(color: u32, master_bright: u16) -> u32 {
    let mb_mode = ((master_bright >> 14) & 3) as u32;
    let mb_factor = (master_bright & 0x1F) as u32;
    apply_brightness(color, mb_mode, mb_factor)
}

#[inline]
fn apply_brightness(color: u32, mode: u32, factor: u32) -> u32 {
    if factor == 0 || mode == 0 || mode == 3 {
        return color;
    }
    let f = factor.min(16);
    let r = (color >> 16) & 0xFF;
    let g = (color >> 8) & 0xFF;
    let b = color & 0xFF;
    if mode == 1 {
        // Increase
        let nr = r + (((255 - r) * f) >> 4);
        let ng = g + (((255 - g) * f) >> 4);
        let nb = b + (((255 - b) * f) >> 4);
        (nr << 16) | (ng << 8) | nb
    } else {
        // Decrease
        let nr = r - ((r * f) >> 4);
        let ng = g - ((g * f) >> 4);
        let nb = b - ((b * f) >> 4);
        (nr << 16) | (ng << 8) | nb
    }
}

#[inline]
fn blend_colors(c1: u32, c2: u32, eva: u32, evb: u32) -> u32 {
    let ea = eva.min(16);
    let eb = evb.min(16);
    let r = ((((c1 >> 16) & 0xFF) * ea + ((c2 >> 16) & 0xFF) * eb) >> 4).min(255);
    let g = ((((c1 >> 8) & 0xFF) * ea + ((c2 >> 8) & 0xFF) * eb) >> 4).min(255);
    let b = (((c1 & 0xFF) * ea + (c2 & 0xFF) * eb) >> 4).min(255);
    (r << 16) | (g << 8) | b
}

#[derive(Clone, Copy, Default)]
struct PixelLayer {
    color: u32,
    prio: u8,
    layer: u8, // 0..3 = BG0..3, 4 = OBJ, 5 = Backdrop (matches BLDCNT bit indices)
    semi_transparent: bool,
    alpha: u8,        // For 3D layer alpha (0..31)
    bitmap_alpha: u8, // For 16-bit bitmap OBJ alpha (1..=16, 0 = not bitmap OBJ)
}

/// Tie-break order at equal priority: OBJ (4) beats BG0..3 (0..3), which beat Backdrop (5).
#[inline]
fn layer_sort_key(layer: u8) -> u8 {
    match layer {
        4 => 0,
        0..=3 => layer + 1,
        _ => 5,
    }
}

#[derive(Clone)]
pub(crate) struct PpuEngine {
    pub(crate) dispcnt: u32,
    pub(crate) bgcnt: [u16; 4],
    pub(crate) bghofs: [u16; 4],
    pub(crate) bgvofs: [u16; 4],
    // Affine parameters for BG2 (idx 0) and BG3 (idx 1)
    pub(crate) bgpa: [i16; 2],
    pub(crate) bgpb: [i16; 2],
    pub(crate) bgpc: [i16; 2],
    pub(crate) bgpd: [i16; 2],
    pub(crate) bgx: [i32; 2],
    pub(crate) bgy: [i32; 2],
    pub(crate) bgx_ref: [i32; 2],
    pub(crate) bgy_ref: [i32; 2],
    pub(crate) win0h: u16,
    pub(crate) win1h: u16,
    pub(crate) win0v: u16,
    pub(crate) win1v: u16,
    pub(crate) winin: u16,
    pub(crate) winout: u16,
    pub(crate) mosaic: u16,
    pub(crate) bldcnt: u16,
    pub(crate) bldalpha: u16,
    pub(crate) bldy: u16,
    pub(crate) master_bright: u16,
}

impl Default for PpuEngine {
    fn default() -> Self {
        Self {
            dispcnt: 0,
            bgcnt: [0; 4],
            bghofs: [0; 4],
            bgvofs: [0; 4],
            bgpa: [0x100; 2],
            bgpb: [0; 2],
            bgpc: [0; 2],
            bgpd: [0x100; 2],
            bgx: [0; 2],
            bgy: [0; 2],
            bgx_ref: [0; 2],
            bgy_ref: [0; 2],
            win0h: 0,
            win1h: 0,
            win0v: 0,
            win1v: 0,
            winin: 0,
            winout: 0,
            mosaic: 0,
            bldcnt: 0,
            bldalpha: 0,
            bldy: 0,
            master_bright: 0,
        }
    }
}

impl PpuEngine {
    fn read_io(&self, off: u32) -> u32 {
        match off {
            0x00 => self.dispcnt,
            0x08 => (self.bgcnt[0] as u32) | ((self.bgcnt[1] as u32) << 16),
            0x0C => (self.bgcnt[2] as u32) | ((self.bgcnt[3] as u32) << 16),
            0x48 => (self.winin as u32) | ((self.winout as u32) << 16),
            0x50 => (self.bldcnt as u32) | ((self.bldalpha as u32) << 16),
            0x6C => self.master_bright as u32,
            _ => 0,
        }
    }

    fn write_io(&mut self, off: u32, val: u32, mask: u32) {
        match off {
            0x00 => {
                self.dispcnt = (self.dispcnt & !mask) | (val & mask);
            }
            0x08 => {
                let cur = (self.bgcnt[0] as u32) | ((self.bgcnt[1] as u32) << 16);
                let next = (cur & !mask) | (val & mask);
                self.bgcnt[0] = next as u16;
                self.bgcnt[1] = (next >> 16) as u16;
            }
            0x0C => {
                let cur = (self.bgcnt[2] as u32) | ((self.bgcnt[3] as u32) << 16);
                let next = (cur & !mask) | (val & mask);
                self.bgcnt[2] = next as u16;
                self.bgcnt[3] = (next >> 16) as u16;
            }
            0x10..=0x1C => {
                let idx = ((off - 0x10) >> 2) as usize;
                let cur = (self.bghofs[idx] as u32) | ((self.bgvofs[idx] as u32) << 16);
                let next = (cur & !mask) | (val & mask);
                self.bghofs[idx] = next as u16 & 0x1FF;
                self.bgvofs[idx] = (next >> 16) as u16 & 0x1FF;
            }
            0x20 => {
                let cur = (self.bgpa[0] as u16 as u32) | ((self.bgpb[0] as u16 as u32) << 16);
                let next = (cur & !mask) | (val & mask);
                self.bgpa[0] = next as i16;
                self.bgpb[0] = (next >> 16) as i16;
            }
            0x24 => {
                let cur = (self.bgpc[0] as u16 as u32) | ((self.bgpd[0] as u16 as u32) << 16);
                let next = (cur & !mask) | (val & mask);
                self.bgpc[0] = next as i16;
                self.bgpd[0] = (next >> 16) as i16;
            }
            0x28 => {
                let next = ((self.bgx[0] as u32) & !mask) | (val & mask);
                self.bgx[0] = ((next as i32) << 4) >> 4;
                self.bgx_ref[0] = self.bgx[0];
            }
            0x2C => {
                let next = ((self.bgy[0] as u32) & !mask) | (val & mask);
                self.bgy[0] = ((next as i32) << 4) >> 4;
                self.bgy_ref[0] = self.bgy[0];
            }
            0x30 => {
                let cur = (self.bgpa[1] as u16 as u32) | ((self.bgpb[1] as u16 as u32) << 16);
                let next = (cur & !mask) | (val & mask);
                self.bgpa[1] = next as i16;
                self.bgpb[1] = (next >> 16) as i16;
            }
            0x34 => {
                let cur = (self.bgpc[1] as u16 as u32) | ((self.bgpd[1] as u16 as u32) << 16);
                let next = (cur & !mask) | (val & mask);
                self.bgpc[1] = next as i16;
                self.bgpd[1] = (next >> 16) as i16;
            }
            0x38 => {
                let next = ((self.bgx[1] as u32) & !mask) | (val & mask);
                self.bgx[1] = ((next as i32) << 4) >> 4;
                self.bgx_ref[1] = self.bgx[1];
            }
            0x3C => {
                let next = ((self.bgy[1] as u32) & !mask) | (val & mask);
                self.bgy[1] = ((next as i32) << 4) >> 4;
                self.bgy_ref[1] = self.bgy[1];
            }
            0x40 => {
                let cur = (self.win0h as u32) | ((self.win1h as u32) << 16);
                let next = (cur & !mask) | (val & mask);
                self.win0h = next as u16;
                self.win1h = (next >> 16) as u16;
            }
            0x44 => {
                let cur = (self.win0v as u32) | ((self.win1v as u32) << 16);
                let next = (cur & !mask) | (val & mask);
                self.win0v = next as u16;
                self.win1v = (next >> 16) as u16;
            }
            0x48 => {
                let cur = (self.winin as u32) | ((self.winout as u32) << 16);
                let next = (cur & !mask) | (val & mask);
                self.winin = next as u16;
                self.winout = (next >> 16) as u16;
            }
            0x4C => {
                let next = ((self.mosaic as u32) & !mask) | (val & mask);
                self.mosaic = next as u16;
            }
            0x50 => {
                let cur = (self.bldcnt as u32) | ((self.bldalpha as u32) << 16);
                let next = (cur & !mask) | (val & mask);
                self.bldcnt = next as u16;
                self.bldalpha = (next >> 16) as u16;
            }
            0x54 => {
                let next = ((self.bldy as u32) & !mask) | (val & mask);
                self.bldy = next as u16 & 0x1F;
            }
            0x6C => {
                let next = ((self.master_bright as u32) & !mask) | (val & mask);
                self.master_bright = next as u16;
            }
            _ => {}
        }
    }
}

pub struct Ppu {
    pub(crate) engines: [PpuEngine; 2],
    pub powcnt1: u16,
    pub dispcapcnt: u32,
    pub fb_a: Box<[u32; 256 * 192]>,
    pub fb_a_capture: Box<[u32; 256 * 192]>,
    pub fb_b: Box<[u32; 256 * 192]>,
    pub presented_top: Box<[u32; 256 * 192]>,
    pub presented_bottom: Box<[u32; 256 * 192]>,
    // Main Memory Display (Mode 3) FIFO (256 16-bit pixels = 128 u32 words per line)
    mmem_fifo: [u32; 128],
    mmem_fifo_len: usize,
    // Engine A HD 3D compositing metadata (0 = 2D wins, 1 = 3D allowed, 2 = 3D allowed w/ alpha blend)
    bg0_3d_meta: Box<[u8; 256 * 192]>,
    under_3d: Box<[u32; 256 * 192]>,
    mb_a_lines: [u16; 192],
    pub presented_bg0_3d_meta: Box<[u8; 256 * 192]>,
    pub presented_under_3d: Box<[u32; 256 * 192]>,
    pub presented_mb_a_lines: [u16; 192],
    pub presented_top_is_a: bool,
}

impl Default for Ppu {
    fn default() -> Self {
        Self::new()
    }
}

impl Ppu {
    pub fn new() -> Self {
        Self {
            engines: [PpuEngine::default(), PpuEngine::default()],
            powcnt1: 0x820F,
            dispcapcnt: 0,
            fb_a: Box::new([0u32; 256 * 192]),
            fb_a_capture: Box::new([0u32; 256 * 192]),
            fb_b: Box::new([0u32; 256 * 192]),
            presented_top: Box::new([0u32; 256 * 192]),
            presented_bottom: Box::new([0u32; 256 * 192]),
            mmem_fifo: [0u32; 128],
            mmem_fifo_len: 0,
            bg0_3d_meta: Box::new([0u8; 256 * 192]),
            under_3d: Box::new([0u32; 256 * 192]),
            mb_a_lines: [0u16; 192],
            presented_bg0_3d_meta: Box::new([0u8; 256 * 192]),
            presented_under_3d: Box::new([0u32; 256 * 192]),
            presented_mb_a_lines: [0u16; 192],
            presented_top_is_a: true,
        }
    }

    pub fn push_mmem_fifo(&mut self, val: u32) {
        if self.mmem_fifo_len < self.mmem_fifo.len() {
            self.mmem_fifo[self.mmem_fifo_len] = val;
            self.mmem_fifo_len += 1;
        }
    }

    pub fn clear_mmem_fifo(&mut self) {
        self.mmem_fifo_len = 0;
    }

    #[inline]
    pub fn engine_a_disp_mode(&self) -> u32 {
        (self.engines[0].dispcnt >> 16) & 3
    }

    pub fn read_io(&self, engine: usize, off: u32) -> u32 {
        if engine == 0 && off == 0x64 {
            return self.dispcapcnt;
        }
        self.engines[engine.min(1)].read_io(off)
    }

    pub fn write_io(&mut self, engine: usize, off: u32, val: u32, mask: u32) {
        if engine == 0 && off == 0x64 {
            self.dispcapcnt = (self.dispcapcnt & !mask) | (val & mask);
            return;
        }
        self.engines[engine.min(1)].write_io(off, val, mask);
    }

    /// Snapshot the completed frame buffers according to current `POWCNT1` bit 15
    /// BEFORE the VBlank handler modifies registers for the next frame.
    pub fn latch_frame(&mut self) {
        self.presented_top_is_a = (self.powcnt1 & 0x8000) != 0;
        if self.presented_top_is_a {
            self.presented_top.copy_from_slice(&self.fb_a[..]);
            self.presented_bottom.copy_from_slice(&self.fb_b[..]);
        } else {
            self.presented_top.copy_from_slice(&self.fb_b[..]);
            self.presented_bottom.copy_from_slice(&self.fb_a[..]);
        }
        self.presented_bg0_3d_meta.copy_from_slice(&self.bg0_3d_meta[..]);
        self.presented_under_3d.copy_from_slice(&self.under_3d[..]);
        self.presented_mb_a_lines = self.mb_a_lines;
    }

    pub fn framebuffer_top(&self) -> &[u32; 256 * 192] {
        &self.presented_top
    }

    pub fn framebuffer_bottom(&self) -> &[u32; 256 * 192] {
        &self.presented_bottom
    }

    pub fn render_scanline(
        &mut self,
        y: u16,
        vram: &VramBanks<'_>,
        palette: &[u8; 0x800],
        oam: &[u8; 0x800],
        gx_line: &[u32; 256],
    ) {
        if y >= 192 {
            return;
        }
        let line_off = (y as usize) * 256;

        // Render Engine A (Display Capture Source A samples pre-MASTER_BRIGHT graphics output)
        let capture_active = (self.dispcapcnt & 0x8000_0000) != 0;
        let disp_mode_a = (self.engines[0].dispcnt >> 16) & 3;
        if capture_active && disp_mode_a == 2 {
            let mut cap_line = [0u32; 256];
            let mut dummy_post = [0u32; 256];
            let saved = self.engines[0].dispcnt;
            self.engines[0].dispcnt = (saved & !(3 << 16)) | (1 << 16);
            Self::render_engine_line(
                0,
                &mut self.engines[0],
                y,
                vram,
                &palette[0x000..0x400],
                &oam[0x000..0x400],
                Some(gx_line),
                None,
                &mut dummy_post,
                Some(&mut cap_line),
                None,
            );
            self.engines[0].dispcnt = saved;
            self.fb_a_capture[line_off..line_off + 256].copy_from_slice(&cap_line);
        }
        let mut line_a = [0u32; 256];
        let mut cap_pre = [0u32; 256];
        let mut hd_meta = [0u8; 256];
        let mut hd_under = [0u32; 256];
        let capture_this = capture_active && disp_mode_a != 2;
        self.mb_a_lines[y as usize] = self.engines[0].master_bright;
        Self::render_engine_line(
            0,
            &mut self.engines[0],
            y,
            vram,
            &palette[0x000..0x400],
            &oam[0x000..0x400],
            Some(gx_line),
            Some(&self.mmem_fifo[..self.mmem_fifo_len]),
            &mut line_a,
            if capture_this { Some(&mut cap_pre) } else { None },
            Some((&mut hd_meta, &mut hd_under)),
        );
        if capture_this {
            self.fb_a_capture[line_off..line_off + 256].copy_from_slice(&cap_pre);
        }
        self.fb_a[line_off..line_off + 256].copy_from_slice(&line_a);
        self.bg0_3d_meta[line_off..line_off + 256].copy_from_slice(&hd_meta);
        self.under_3d[line_off..line_off + 256].copy_from_slice(&hd_under);

        // Render Engine B
        let mut line_b = [0u32; 256];
        Self::render_engine_line(
            1,
            &mut self.engines[1],
            y,
            vram,
            &palette[0x400..0x800],
            &oam[0x400..0x800],
            None,
            None,
            &mut line_b,
            None,
            None,
        );
        self.fb_b[line_off..line_off + 256].copy_from_slice(&line_b);
    }

    #[allow(clippy::too_many_arguments)]
    fn render_engine_line(
        engine_id: usize,
        eng: &mut PpuEngine,
        y: u16,
        vram: &VramBanks<'_>,
        pal: &[u8],
        oam: &[u8],
        gx_line: Option<&[u32; 256]>,
        mmem_fifo: Option<&[u32]>,
        out: &mut [u32; 256],
        mut out_pre_bright: Option<&mut [u32; 256]>,
        mut hd_out: Option<(&mut [u8; 256], &mut [u32; 256])>,
    ) {
        if y == 0 {
            eng.bgx_ref = eng.bgx;
            eng.bgy_ref = eng.bgy;
        }

        let disp_mode = (eng.dispcnt >> 16) & 3;
        let mb_mode = ((eng.master_bright >> 14) & 3) as u32;
        let mb_factor = (eng.master_bright & 0x1F) as u32;

        // Display mode 0: Display Off (white screen)
        if disp_mode == 0 {
            if let Some(ref mut pre) = out_pre_bright {
                pre.fill(0x00FFFFFF);
            }
            let c = apply_brightness(0x00FFFFFF, mb_mode, mb_factor);
            out.fill(c);
            return;
        }

        // Display mode 2 (Engine A only): Direct VRAM display (LCDC)
        if disp_mode == 2 && engine_id == 0 {
            let bank = ((eng.dispcnt >> 18) & 3) as usize;
            let base = (y as u32) * 256 * 2;
            for x in 0..256usize {
                let raw = vram.read_lcdc_u16(bank, base + (x as u32) * 2);
                let c = rgb555_to_u32(raw);
                if let Some(ref mut pre) = out_pre_bright {
                    pre[x] = c;
                }
                out[x] = apply_brightness(c, mb_mode, mb_factor);
            }
            return;
        }

        // Display mode 3 (Engine A only): Main Memory Display FIFO
        if disp_mode == 3 && engine_id == 0 {
            let fifo = mmem_fifo.unwrap_or(&[]);
            for x in 0..256usize {
                let word = fifo.get(x >> 1).copied().unwrap_or(0);
                let raw = if (x & 1) == 0 { word as u16 } else { (word >> 16) as u16 };
                let c = rgb555_to_u32(raw);
                if let Some(ref mut pre) = out_pre_bright {
                    pre[x] = c;
                }
                out[x] = apply_brightness(c, mb_mode, mb_factor);
            }
            return;
        }

        // Normal 2D/3D display (mode 1)
        let backdrop_raw = u16::from_le_bytes([pal[0], pal[1]]);
        let backdrop_col = rgb555_to_u32(backdrop_raw);

        let mut top = [PixelLayer {
            color: backdrop_col,
            prio: 4,
            layer: 5,
            semi_transparent: false,
            alpha: 31,
            bitmap_alpha: 0,
        }; 256];
        let mut bot = top;

        let push_pixel = |x: usize,
                          color: u32,
                          prio: u8,
                          layer: u8,
                          semi: bool,
                          alpha: u8,
                          top: &mut [PixelLayer; 256],
                          bot: &mut [PixelLayer; 256]| {
            let new_key = layer_sort_key(layer);
            let cur_top = top[x];
            if prio < cur_top.prio || (prio == cur_top.prio && new_key < layer_sort_key(cur_top.layer)) {
                bot[x] = cur_top;
                top[x] = PixelLayer {
                    color,
                    prio,
                    layer,
                    semi_transparent: semi,
                    alpha,
                    bitmap_alpha: 0,
                };
            } else {
                let cur_bot = bot[x];
                if prio < cur_bot.prio || (prio == cur_bot.prio && new_key < layer_sort_key(cur_bot.layer)) {
                    bot[x] = PixelLayer {
                        color,
                        prio,
                        layer,
                        semi_transparent: semi,
                        alpha,
                        bitmap_alpha: 0,
                    };
                }
            }
        };

        let bg_mode = eng.dispcnt & 7;
        let bg0_3d = engine_id == 0 && (eng.dispcnt & (1 << 3)) != 0;

        // Render BGs 0..3
        for bg in 0..4usize {
            if (eng.dispcnt & (1 << (8 + bg))) == 0 {
                continue;
            }
            let cnt = eng.bgcnt[bg];
            let prio = (cnt & 3) as u8;

            if bg == 0 && bg0_3d {
                if let Some(gx) = gx_line {
                    for x in 0..256 {
                        let px = gx[x];
                        let a = (px >> 24) as u8;
                        if a > 0 {
                            push_pixel(x, px & 0x00FF_FFFF, prio, 0, a < 31, a, &mut top, &mut bot);
                        }
                    }
                }
                continue;
            }

            let is_text = match bg_mode {
                0 => true,
                1 => bg < 3,
                2 => bg < 2,
                3 => bg < 3,
                4 => bg < 2,
                5 => bg < 2,
                _ => false,
            };

            let is_affine = match bg_mode {
                1 => bg == 3,
                2 => bg == 2 || bg == 3,
                4 => bg == 2,
                _ => false,
            };

            let is_extended = match bg_mode {
                3 => bg == 3,
                4 => bg == 3,
                5 => bg == 2 || bg == 3,
                _ => false,
            };

            if is_text {
                Self::render_text_bg(engine_id, eng, bg, y, vram, pal, prio, &mut top, &mut bot, &push_pixel);
            } else if is_affine {
                Self::render_affine_bg(engine_id, eng, bg, vram, pal, prio, &mut top, &mut bot, &push_pixel);
            } else if is_extended {
                Self::render_extended_bg(engine_id, eng, bg, vram, pal, prio, &mut top, &mut bot, &push_pixel);
            }
        }

        // Advance affine reference points for BG2 and BG3
        for i in 0..2 {
            eng.bgx_ref[i] = eng.bgx_ref[i].wrapping_add(eng.bgpb[i] as i32);
            eng.bgy_ref[i] = eng.bgy_ref[i].wrapping_add(eng.bgpd[i] as i32);
        }

        // Render OBJs if enabled
        if (eng.dispcnt & (1 << 12)) != 0 {
            Self::render_objs(engine_id, eng, y, vram, pal, oam, &mut top, &mut bot, &push_pixel);
        }

        // Color special effects & master brightness
        let bld_mode = (eng.bldcnt >> 6) & 3;
        let eva = (eng.bldalpha & 0x1F) as u32;
        let evb = ((eng.bldalpha >> 8) & 0x1F) as u32;
        let evy = (eng.bldy & 0x1F) as u32;

        let bg0_enabled_3d = bg0_3d && (eng.dispcnt & (1 << 8)) != 0;
        let bg0_prio = (eng.bgcnt[0] & 3) as u8;
        let bg0_key = layer_sort_key(0);

        for x in 0..256 {
            let t = top[x];
            let b = bot[x];
            let target1 = (eng.bldcnt & (1 << t.layer)) != 0;
            let target2 = (eng.bldcnt & (1 << (8 + b.layer))) != 0;

            let mut color = t.color;

            if t.layer == 0 && bg0_3d && t.alpha < 31 && target2 {
                // 3D alpha blending with 2D layer below
                let a = (t.alpha as u32) + 1;
                let inv = 32 - a;
                let r = ((((t.color >> 16) & 0xFF) * a + ((b.color >> 16) & 0xFF) * inv) >> 5).min(255);
                let g = ((((t.color >> 8) & 0xFF) * a + ((b.color >> 8) & 0xFF) * inv) >> 5).min(255);
                let bl = (((t.color & 0xFF) * a + (b.color & 0xFF) * inv) >> 5).min(255);
                color = (r << 16) | (g << 8) | bl;
            } else if t.layer == 4 && t.bitmap_alpha > 0 && t.bitmap_alpha < 16 && target2 {
                let bmp_eva = t.bitmap_alpha as u32;
                color = blend_colors(t.color, b.color, bmp_eva, 16 - bmp_eva);
            } else if t.semi_transparent && target2 {
                color = blend_colors(t.color, b.color, eva, evb);
            } else if target1 {
                match bld_mode {
                    1 if target2 => color = blend_colors(t.color, b.color, eva, evb),
                    2 => color = apply_brightness(t.color, 1, evy),
                    3 => color = apply_brightness(t.color, 2, evy),
                    _ => {}
                }
            }

            if let Some((ref mut meta, ref mut under)) = hd_out {
                if bg0_enabled_3d {
                    if t.layer == 0 {
                        meta[x] = if target2 { 2 } else { 1 };
                        under[x] = b.color;
                    } else if bg0_prio < t.prio || (bg0_prio == t.prio && bg0_key < layer_sort_key(t.layer)) {
                        let t_is_target2 = (eng.bldcnt & (1 << (8 + t.layer))) != 0;
                        meta[x] = if t_is_target2 { 2 } else { 1 };
                        under[x] = color;
                    }
                }
            }

            if let Some(ref mut pre) = out_pre_bright {
                pre[x] = color;
            }
            out[x] = apply_brightness(color, mb_mode, mb_factor);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_text_bg<F>(
        engine_id: usize,
        eng: &PpuEngine,
        bg: usize,
        y: u16,
        vram: &VramBanks<'_>,
        pal: &[u8],
        prio: u8,
        top: &mut [PixelLayer; 256],
        bot: &mut [PixelLayer; 256],
        push_pixel: &F,
    ) where
        F: Fn(usize, u32, u8, u8, bool, u8, &mut [PixelLayer; 256], &mut [PixelLayer; 256]),
    {
        let cnt = eng.bgcnt[bg];
        let char_base = (((cnt >> 2) & 0xF) as u32) * 0x4000
            + if engine_id == 0 {
                (((eng.dispcnt >> 24) & 7) as u32) * 0x10000
            } else {
                0
            };
        let screen_base = (((cnt >> 8) & 0x1F) as u32) * 0x800
            + if engine_id == 0 {
                (((eng.dispcnt >> 27) & 7) as u32) * 0x10000
            } else {
                0
            };
        let is_8bpp = (cnt & (1 << 7)) != 0;
        let ext_pal_en = (eng.dispcnt & (1 << 30)) != 0;
        let size = (cnt >> 14) & 3;
        let (width_mask, height_mask) = match size {
            0 => (255u32, 255u32),
            1 => (511, 255),
            2 => (255, 511),
            _ => (511, 511),
        };

        let sy = ((y as u32) + (eng.bgvofs[bg] as u32)) & height_mask;
        let tile_y = (sy >> 3) & 31;
        let fine_y = sy & 7;
        let screen_y_off = if sy >= 256 {
            if size == 3 {
                0x1000u32
            } else {
                0x800u32
            }
        } else {
            0
        };

        let ext_slot = if bg < 2 && (cnt & (1 << 13)) != 0 {
            bg + 2
        } else {
            bg
        };

        for x in 0..256usize {
            let sx = ((x as u32) + (eng.bghofs[bg] as u32)) & width_mask;
            let tile_x = (sx >> 3) & 31;
            let fine_x = sx & 7;
            let screen_x_off = if sx >= 256 { 0x800u32 } else { 0 };

            let map_addr = screen_base + screen_x_off + screen_y_off + (tile_y * 32 + tile_x) * 2;
            let entry = if engine_id == 0 {
                vram.read_bg_a_u16(map_addr)
            } else {
                vram.read_bg_b_u16(map_addr)
            };

            let tile_num = (entry & 0x3FF) as u32;
            let hflip = (entry & (1 << 10)) != 0;
            let vflip = (entry & (1 << 11)) != 0;
            let pal_num = ((entry >> 12) & 0xF) as u32;

            let tx = if hflip { 7 - fine_x } else { fine_x };
            let ty = if vflip { 7 - fine_y } else { fine_y };

            let color_raw = if is_8bpp {
                let addr = char_base + tile_num * 64 + ty * 8 + tx;
                let idx = if engine_id == 0 {
                    vram.read_bg_a_u8(addr)
                } else {
                    vram.read_bg_b_u8(addr)
                };
                if idx == 0 {
                    continue;
                }
                if ext_pal_en {
                    let off = (pal_num * 256 + idx as u32) * 2;
                    if engine_id == 0 {
                        vram.read_bg_ext_pal_a(ext_slot, off)
                    } else {
                        vram.read_bg_ext_pal_b(ext_slot, off)
                    }
                } else {
                    let po = (idx as usize) * 2;
                    u16::from_le_bytes([pal[po], pal[po + 1]])
                }
            } else {
                let addr = char_base + tile_num * 32 + ty * 4 + (tx >> 1);
                let b = if engine_id == 0 {
                    vram.read_bg_a_u8(addr)
                } else {
                    vram.read_bg_b_u8(addr)
                };
                let idx = if (tx & 1) == 0 { b & 0xF } else { b >> 4 };
                if idx == 0 {
                    continue;
                }
                let po = ((pal_num * 16 + idx as u32) as usize) * 2;
                u16::from_le_bytes([pal[po], pal[po + 1]])
            };

            push_pixel(x, rgb555_to_u32(color_raw), prio, bg as u8, false, 31, top, bot);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_affine_bg<F>(
        engine_id: usize,
        eng: &PpuEngine,
        bg: usize,
        vram: &VramBanks<'_>,
        pal: &[u8],
        prio: u8,
        top: &mut [PixelLayer; 256],
        bot: &mut [PixelLayer; 256],
        push_pixel: &F,
    ) where
        F: Fn(usize, u32, u8, u8, bool, u8, &mut [PixelLayer; 256], &mut [PixelLayer; 256]),
    {
        let aff = bg - 2;
        let cnt = eng.bgcnt[bg];
        let char_base = (((cnt >> 2) & 0xF) as u32) * 0x4000
            + if engine_id == 0 {
                (((eng.dispcnt >> 24) & 7) as u32) * 0x10000
            } else {
                0
            };
        let screen_base = (((cnt >> 8) & 0x1F) as u32) * 0x800
            + if engine_id == 0 {
                (((eng.dispcnt >> 27) & 7) as u32) * 0x10000
            } else {
                0
            };
        let wrap = (cnt & (1 << 13)) != 0;
        let dim = 128i32 << ((cnt >> 14) & 3);
        let tiles_per_row = (dim >> 3) as u32;

        let mut rx = eng.bgx_ref[aff];
        let mut ry = eng.bgy_ref[aff];
        let pa = eng.bgpa[aff] as i32;
        let pc = eng.bgpc[aff] as i32;

        for x in 0..256usize {
            let mut tx = rx >> 8;
            let mut ty = ry >> 8;
            rx = rx.wrapping_add(pa);
            ry = ry.wrapping_add(pc);

            if wrap {
                tx &= dim - 1;
                ty &= dim - 1;
            } else if tx < 0 || ty < 0 || tx >= dim || ty >= dim {
                continue;
            }

            let map_addr = screen_base + ((ty as u32 >> 3) * tiles_per_row + (tx as u32 >> 3));
            let tile_num = if engine_id == 0 {
                vram.read_bg_a_u8(map_addr)
            } else {
                vram.read_bg_b_u8(map_addr)
            } as u32;

            let pix_addr = char_base + tile_num * 64 + ((ty as u32 & 7) * 8) + (tx as u32 & 7);
            let idx = if engine_id == 0 {
                vram.read_bg_a_u8(pix_addr)
            } else {
                vram.read_bg_b_u8(pix_addr)
            };
            if idx == 0 {
                continue;
            }
            let po = (idx as usize) * 2;
            let raw = u16::from_le_bytes([pal[po], pal[po + 1]]);
            push_pixel(x, rgb555_to_u32(raw), prio, bg as u8, false, 31, top, bot);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_extended_bg<F>(
        engine_id: usize,
        eng: &PpuEngine,
        bg: usize,
        vram: &VramBanks<'_>,
        pal: &[u8],
        prio: u8,
        top: &mut [PixelLayer; 256],
        bot: &mut [PixelLayer; 256],
        push_pixel: &F,
    ) where
        F: Fn(usize, u32, u8, u8, bool, u8, &mut [PixelLayer; 256], &mut [PixelLayer; 256]),
    {
        let aff = bg - 2;
        let cnt = eng.bgcnt[bg];
        let is_bitmap = (cnt & (1 << 7)) != 0;
        let is_direct = (cnt & (1 << 2)) != 0;
        let wrap = (cnt & (1 << 13)) != 0;
        let size = (cnt >> 14) & 3;

        let mut rx = eng.bgx_ref[aff];
        let mut ry = eng.bgy_ref[aff];
        let pa = eng.bgpa[aff] as i32;
        let pc = eng.bgpc[aff] as i32;

        if is_bitmap {
            let (w, h) = match size {
                0 => (128i32, 128i32),
                1 => (256, 256),
                2 => (512, 256),
                _ => (512, 512),
            };
            let base = (((cnt >> 8) & 0x1F) as u32) * 0x4000;
            for x in 0..256usize {
                let mut tx = rx >> 8;
                let mut ty = ry >> 8;
                rx = rx.wrapping_add(pa);
                ry = ry.wrapping_add(pc);

                if wrap {
                    tx &= w - 1;
                    ty &= h - 1;
                } else if tx < 0 || ty < 0 || tx >= w || ty >= h {
                    continue;
                }

                if is_direct {
                    // 16-bit direct color bitmap
                    let addr = base + ((ty as u32) * (w as u32) + (tx as u32)) * 2;
                    let raw = if engine_id == 0 {
                        vram.read_bg_a_u16(addr)
                    } else {
                        vram.read_bg_b_u16(addr)
                    };
                    if (raw & 0x8000) == 0 {
                        continue;
                    }
                    push_pixel(x, rgb555_to_u32(raw), prio, bg as u8, false, 31, top, bot);
                } else {
                    // 256-color bitmap
                    let addr = base + (ty as u32) * (w as u32) + (tx as u32);
                    let idx = if engine_id == 0 {
                        vram.read_bg_a_u8(addr)
                    } else {
                        vram.read_bg_b_u8(addr)
                    };
                    if idx == 0 {
                        continue;
                    }
                    let po = (idx as usize) * 2;
                    let raw = u16::from_le_bytes([pal[po], pal[po + 1]]);
                    push_pixel(x, rgb555_to_u32(raw), prio, bg as u8, false, 31, top, bot);
                }
            }
        } else {
            // Extended 16-bit affine tilemap
            let dim = 128i32 << size;
            let tiles_per_row = (dim >> 3) as u32;
            let char_base = (((cnt >> 2) & 0xF) as u32) * 0x4000
                + if engine_id == 0 {
                    (((eng.dispcnt >> 24) & 7) as u32) * 0x10000
                } else {
                    0
                };
            let screen_base = (((cnt >> 8) & 0x1F) as u32) * 0x800
                + if engine_id == 0 {
                    (((eng.dispcnt >> 27) & 7) as u32) * 0x10000
                } else {
                    0
                };
            let ext_pal_en = (eng.dispcnt & (1 << 30)) != 0;

            for x in 0..256usize {
                let mut tx = rx >> 8;
                let mut ty = ry >> 8;
                rx = rx.wrapping_add(pa);
                ry = ry.wrapping_add(pc);

                if wrap {
                    tx &= dim - 1;
                    ty &= dim - 1;
                } else if tx < 0 || ty < 0 || tx >= dim || ty >= dim {
                    continue;
                }

                let map_addr = screen_base + ((ty as u32 >> 3) * tiles_per_row + (tx as u32 >> 3)) * 2;
                let entry = if engine_id == 0 {
                    vram.read_bg_a_u16(map_addr)
                } else {
                    vram.read_bg_b_u16(map_addr)
                };
                let tile_num = (entry & 0x3FF) as u32;
                let hflip = (entry & (1 << 10)) != 0;
                let vflip = (entry & (1 << 11)) != 0;
                let pal_num = ((entry >> 12) & 0xF) as u32;
                let fx = if hflip { 7 - (tx as u32 & 7) } else { tx as u32 & 7 };
                let fy = if vflip { 7 - (ty as u32 & 7) } else { ty as u32 & 7 };

                let pix_addr = char_base + tile_num * 64 + fy * 8 + fx;
                let idx = if engine_id == 0 {
                    vram.read_bg_a_u8(pix_addr)
                } else {
                    vram.read_bg_b_u8(pix_addr)
                };
                if idx == 0 {
                    continue;
                }
                let raw = if ext_pal_en {
                    let off = (pal_num * 256 + idx as u32) * 2;
                    if engine_id == 0 {
                        vram.read_bg_ext_pal_a(bg, off)
                    } else {
                        vram.read_bg_ext_pal_b(bg, off)
                    }
                } else {
                    let po = (idx as usize) * 2;
                    u16::from_le_bytes([pal[po], pal[po + 1]])
                };
                push_pixel(x, rgb555_to_u32(raw), prio, bg as u8, false, 31, top, bot);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_objs<F>(
        engine_id: usize,
        eng: &PpuEngine,
        y: u16,
        vram: &VramBanks<'_>,
        pal: &[u8],
        oam: &[u8],
        top: &mut [PixelLayer; 256],
        bot: &mut [PixelLayer; 256],
        push_pixel: &F,
    ) where
        F: Fn(usize, u32, u8, u8, bool, u8, &mut [PixelLayer; 256], &mut [PixelLayer; 256]),
    {
        const OBJ_SIZES: [[(i32, i32); 4]; 3] = [
            [(8, 8), (16, 16), (32, 32), (64, 64)],
            [(16, 8), (32, 8), (32, 16), (64, 32)],
            [(8, 16), (8, 32), (16, 32), (32, 64)],
        ];

        let obj_1d_tile = (eng.dispcnt & (1 << 4)) != 0;
        let tile_boundary = 32u32 << ((eng.dispcnt >> 20) & 3);
        let ext_pal_en = (eng.dispcnt & (1 << 31)) != 0;

        #[derive(Clone, Copy)]
        struct ObjPixel {
            color: u32,
            prio: u8,
            semi: bool,
            bitmap_alpha: u8,
        }

        let mut obj_line: [Option<ObjPixel>; 256] = [None; 256];

        for i in 0..128usize {
            let off = i * 8;
            let attr0 = u16::from_le_bytes([oam[off], oam[off + 1]]);
            let attr1 = u16::from_le_bytes([oam[off + 2], oam[off + 3]]);
            let attr2 = u16::from_le_bytes([oam[off + 4], oam[off + 5]]);

            let rot_scale = (attr0 & (1 << 8)) != 0;
            let double_size_or_disable = (attr0 & (1 << 9)) != 0;
            if !rot_scale && double_size_or_disable {
                continue; // Disabled
            }

            let obj_mode = (attr0 >> 10) & 3;
            if obj_mode == 2 {
                continue; // OBJ window (not rendered as visible pixel)
            }
            let semi_transparent = obj_mode == 1;
            let is_bitmap = obj_mode == 3;
            let is_8bpp = (attr0 & (1 << 13)) != 0;
            let shape = ((attr0 >> 14) & 3) as usize;
            let size = ((attr1 >> 14) & 3) as usize;
            if shape >= 3 {
                continue;
            }
            let (w, h) = OBJ_SIZES[shape][size];
            let (bound_w, bound_h) = if rot_scale && double_size_or_disable {
                (w * 2, h * 2)
            } else {
                (w, h)
            };

            let sy_raw = (attr0 & 0xFF) as i32;
            let local_y = (y as i32 - sy_raw) & 0xFF;
            if local_y >= bound_h {
                continue;
            }

            let mut sx = (attr1 & 0x1FF) as i32;
            if sx >= 256 {
                sx -= 512;
            }

            let tile_base_num = (attr2 & 0x3FF) as u32;
            let prio = ((attr2 >> 10) & 3) as u8;
            let pal_num = ((attr2 >> 12) & 0xF) as u32;
            if is_bitmap && pal_num == 0 {
                continue; // 16-bit bitmap OBJ with alpha 0 is completely transparent
            }
            let bitmap_alpha = if is_bitmap { (pal_num + 1) as u8 } else { 0 };

            // Affine parameters if rot_scale
            let (pa, pb, pc, pd) = if rot_scale {
                let p_idx = ((attr1 >> 9) & 0x1F) as usize;
                let base = p_idx * 32;
                let pa = i16::from_le_bytes([oam[base + 6], oam[base + 7]]) as i32;
                let pb = i16::from_le_bytes([oam[base + 14], oam[base + 15]]) as i32;
                let pc = i16::from_le_bytes([oam[base + 22], oam[base + 23]]) as i32;
                let pd = i16::from_le_bytes([oam[base + 30], oam[base + 31]]) as i32;
                (pa, pb, pc, pd)
            } else {
                (0x100, 0, 0, 0x100)
            };

            let hflip = !rot_scale && (attr1 & (1 << 12)) != 0;
            let vflip = !rot_scale && (attr1 & (1 << 13)) != 0;

            for local_x in 0..bound_w {
                let screen_x = sx + local_x;
                if !(0..256).contains(&screen_x) {
                    continue;
                }
                let ux = screen_x as usize;
                if let Some(prev) = obj_line[ux] {
                    if prio >= prev.prio {
                        continue;
                    }
                }

                let (tx, ty) = if rot_scale {
                    let dx = local_x - (bound_w / 2);
                    let dy = local_y - (bound_h / 2);
                    let rx = ((pa * dx + pb * dy) >> 8) + (w / 2);
                    let ry = ((pc * dx + pd * dy) >> 8) + (h / 2);
                    if rx < 0 || ry < 0 || rx >= w || ry >= h {
                        continue;
                    }
                    (rx as u32, ry as u32)
                } else {
                    let rx = if hflip { w - 1 - local_x } else { local_x };
                    let ry = if vflip { h - 1 - local_y } else { local_y };
                    (rx as u32, ry as u32)
                };

                let color_raw = if is_bitmap {
                    let obj_1d_bmp = (eng.dispcnt & (1 << 6)) != 0;
                    let addr = if obj_1d_bmp {
                        let bmp_boundary = if (eng.dispcnt & (1 << 22)) != 0 { 256u32 } else { 128u32 };
                        tile_base_num * bmp_boundary + (ty * (w as u32) + tx) * 2
                    } else {
                        let stride_shift = if (eng.dispcnt & (1 << 5)) != 0 { 5u32 } else { 4u32 };
                        let stride = 8u32 << stride_shift; // 256 or 128
                        let bx = (tile_base_num & ((1 << stride_shift) - 1)) * 8;
                        let by = (tile_base_num >> stride_shift) * 8;
                        ((by + ty) * stride + bx + tx) * 2
                    };
                    let raw = if engine_id == 0 {
                        vram.read_obj_a_u16(addr)
                    } else {
                        vram.read_obj_b_u16(addr)
                    };
                    if (raw & 0x8000) == 0 {
                        continue;
                    }
                    raw
                } else if is_8bpp {
                    let tile_x = tx >> 3;
                    let tile_y = ty >> 3;
                    let addr = if obj_1d_tile {
                        tile_base_num * tile_boundary + (tile_y * ((w as u32) >> 3) + tile_x) * 64 + (ty & 7) * 8 + (tx & 7)
                    } else {
                        let row_tile = (tile_base_num & !1) * 32 + tile_y * 1024 + tile_x * 64;
                        row_tile + (ty & 7) * 8 + (tx & 7)
                    };
                    let idx = if engine_id == 0 {
                        vram.read_obj_a_u8(addr)
                    } else {
                        vram.read_obj_b_u8(addr)
                    };
                    if idx == 0 {
                        continue;
                    }
                    if ext_pal_en {
                        let po = (pal_num * 256 + idx as u32) * 2;
                        if engine_id == 0 {
                            vram.read_obj_ext_pal_a(po)
                        } else {
                            vram.read_obj_ext_pal_b(po)
                        }
                    } else {
                        let po = 0x200 + (idx as usize) * 2;
                        u16::from_le_bytes([pal[po], pal[po + 1]])
                    }
                } else {
                    let tile_x = tx >> 3;
                    let tile_y = ty >> 3;
                    let addr = if obj_1d_tile {
                        tile_base_num * tile_boundary + (tile_y * ((w as u32) >> 3) + tile_x) * 32 + (ty & 7) * 4 + ((tx & 7) >> 1)
                    } else {
                        tile_base_num * 32 + tile_y * 1024 + tile_x * 32 + (ty & 7) * 4 + ((tx & 7) >> 1)
                    };
                    let b = if engine_id == 0 {
                        vram.read_obj_a_u8(addr)
                    } else {
                        vram.read_obj_b_u8(addr)
                    };
                    let idx = if (tx & 1) == 0 { b & 0xF } else { b >> 4 };
                    if idx == 0 {
                        continue;
                    }
                    let po = 0x200 + ((pal_num * 16 + idx as u32) as usize) * 2;
                    u16::from_le_bytes([pal[po], pal[po + 1]])
                };

                obj_line[ux] = Some(ObjPixel {
                    color: rgb555_to_u32(color_raw),
                    prio,
                    semi: semi_transparent,
                    bitmap_alpha,
                });
            }
        }

        for (x, entry) in obj_line.into_iter().enumerate() {
            if let Some(op) = entry {
                push_pixel(x, op.color, op.prio, 4, op.semi, 31, top, bot);
                if op.bitmap_alpha > 0 && top[x].layer == 4 {
                    top[x].bitmap_alpha = op.bitmap_alpha;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_obj_beats_bg_at_equal_priority() {
        let mut ppu = Ppu::new();
        // Enable BG0 (bit 8) and OBJ (bit 12), mode 1 (bit 16)
        ppu.write_io(0, 0x00, (1 << 16) | (1 << 8) | (1 << 12), 0xFFFF_FFFF);
        // BG0 prio 1, 4bpp
        ppu.write_io(0, 0x08, 1, 0xFFFF);

        let mut vram_a = vec![0u8; 128 * 1024];
        let mut vram_b = vec![0u8; 128 * 1024];
        // VRAM A -> BG A (MST=1, en=0x80), VRAM B -> OBJ A (MST=2, en=0x80)
        let mut cnt = [0u8; 9];
        cnt[0] = 0x81;
        cnt[1] = 0x82;

        // BG0 tile 1 at (0,0) = color index 1 (green)
        vram_a[0] = 1;
        vram_a[32] = 0x11;
        // OBJ tile 0 pixel (0,0) = color index 1 (red)
        vram_b[0] = 0x11;

        let mut pal = [0u8; 0x800];
        // BG pal[1] = green (0x03E0)
        pal[2..4].copy_from_slice(&0x03E0u16.to_le_bytes());
        // OBJ pal[1] = red (0x001F)
        pal[0x202..0x204].copy_from_slice(&0x001Fu16.to_le_bytes());

        let mut oam = [0u8; 0x800];
        // OAM[0]: y=0, x=0, 8x8, tile=0, prio=1 (same as BG0)
        oam[0..2].copy_from_slice(&0x0000u16.to_le_bytes());
        oam[2..4].copy_from_slice(&0x0000u16.to_le_bytes());
        oam[4..6].copy_from_slice(&(1u16 << 10).to_le_bytes());

        let empty = [0u8; 4];
        let vb = VramBanks {
            a: &vram_a, b: &vram_b, c: &empty, d: &empty, e: &empty, f: &empty, g: &empty, h: &empty, i: &empty, cnt,
        };
        let gx_line = [0u32; 256];
        ppu.render_scanline(0, &vb, &pal, &oam, &gx_line);
        assert_eq!(ppu.fb_a[0], rgb555_to_u32(0x001F), "OBJ must draw in front of BG at equal priority");
    }

    #[test]
    fn test_inter_obj_priority_wins_over_oam_order() {
        let mut ppu = Ppu::new();
        ppu.write_io(0, 0x00, (1 << 16) | (1 << 12), 0xFFFF_FFFF);

        let mut vram_b = vec![0u8; 128 * 1024];
        vram_b[0] = 0x11; // tile 0 -> color 1
        vram_b[32] = 0x22; // tile 1 -> color 2
        let mut cnt = [0u8; 9];
        cnt[1] = 0x82;

        let mut pal = [0u8; 0x800];
        pal[0x202..0x204].copy_from_slice(&0x001Fu16.to_le_bytes()); // red
        pal[0x204..0x206].copy_from_slice(&0x7C00u16.to_le_bytes()); // blue

        let mut oam = [0u8; 0x800];
        // OAM[0]: lower priority (prio=2), red
        oam[4..6].copy_from_slice(&(2u16 << 10).to_le_bytes());
        // OAM[1]: higher priority (prio=0), blue (tile 1)
        oam[12..14].copy_from_slice(&(1u16).to_le_bytes());

        let empty = [0u8; 4];
        let vb = VramBanks {
            a: &empty, b: &vram_b, c: &empty, d: &empty, e: &empty, f: &empty, g: &empty, h: &empty, i: &empty, cnt,
        };
        let gx_line = [0u32; 256];
        ppu.render_scanline(0, &vb, &pal, &oam, &gx_line);
        assert_eq!(ppu.fb_a[0], rgb555_to_u32(0x7C00), "Higher priority OAM[1] must beat OAM[0]");
    }
}
