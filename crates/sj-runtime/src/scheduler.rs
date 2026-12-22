use std::path::PathBuf;

use sj_nds::NdsRom;

use crate::bus::Bus;
use crate::cpu::{Cpu, DispatchAction, RecompFn};
use crate::dma::DmaTrigger;

pub const SCANLINES_PER_FRAME: u16 = 263;
pub const VISIBLE_SCANLINES: u16 = 192;
pub const CYCLES_PER_SCANLINE_ARM9: i32 = 4260;
pub const CYCLES_PER_SCANLINE_ARM7: i32 = 2130;

pub type NativeSystem = Emulator;

pub struct Emulator {
    pub arm9: Cpu,
    pub arm7: Cpu,
    pub bus: Bus,
    pub dispatch_arm9: fn(u32, Option<u32>) -> Option<RecompFn>,
    pub dispatch_arm7: fn(u32) -> Option<RecompFn>,
    pub frame_count: u64,
    pub arm9_irqs: u64,
    pub arm7_irqs: u64,
}

impl Emulator {
    pub fn new(
        rom_bytes: &[u8],
        dispatch_arm9: fn(u32, Option<u32>) -> Option<RecompFn>,
        dispatch_arm7: fn(u32) -> Option<RecompFn>,
    ) -> Result<Self, String> {
        let rom = NdsRom::from_bytes(rom_bytes.to_vec())?;
        Ok(Self::from_rom(&rom, None, dispatch_arm9, dispatch_arm7))
    }

    pub fn from_rom(
        rom: &NdsRom,
        save_path: Option<PathBuf>,
        dispatch_arm9: fn(u32, Option<u32>) -> Option<RecompFn>,
        dispatch_arm7: fn(u32) -> Option<RecompFn>,
    ) -> Self {
        let mut arm9 = Cpu::new(true);
        let mut arm7 = Cpu::new(false);
        arm9.r[15] = rom.header.arm9_entry;
        arm7.r[15] = rom.header.arm7_entry;
        let bus = Bus::new(rom, save_path);
        Self {
            arm9,
            arm7,
            bus,
            dispatch_arm9,
            dispatch_arm7,
            frame_count: 0,
            arm9_irqs: 0,
            arm7_irqs: 0,
        }
    }

    pub fn set_keys(&mut self, key_pressed: u16, ext_pressed: u16) {
        self.bus.keyinput = (!key_pressed) & 0x03FF;
        self.bus.extkeyin = (self.bus.extkeyin & !0x0003) | ((!ext_pressed) & 0x0003);
        self.bus.check_key_irq();
    }

    pub fn set_touch(&mut self, pos: Option<(u8, u8)>) {
        if let Some((x, y)) = pos {
            self.bus.spi.touch_down = true;
            self.bus.spi.touch_x = x as u16;
            self.bus.spi.touch_y = y as u16;
            self.bus.extkeyin &= !(1 << 6); // pen down (active low)
        } else {
            self.bus.spi.touch_down = false;
            self.bus.extkeyin |= 1 << 6;
        }
    }

    pub fn run_frame(&mut self) -> Result<(), String> {
        self.step_frame()
    }

    pub fn framebuffer_top(&self) -> &[u32; 256 * 192] {
        self.bus.ppu.framebuffer_top()
    }

    pub fn framebuffer_bottom(&self) -> &[u32; 256 * 192] {
        self.bus.ppu.framebuffer_bottom()
    }

    pub fn drain_audio_samples(&mut self, dst: &mut Vec<i16>) {
        self.bus.spu.drain_samples(dst);
    }

    pub fn arm9_irq_count(&self) -> u64 {
        self.arm9_irqs
    }

    pub fn arm7_irq_count(&self) -> u64 {
        self.arm7_irqs
    }

    pub fn audio_samples_generated(&self) -> u64 {
        self.bus.spu.total_samples_generated
    }

    pub fn audio_non_zero_samples(&self) -> u64 {
        self.bus.spu.non_zero_samples
    }

    pub fn audio_peak_sample(&self) -> i16 {
        self.bus.spu.peak_sample
    }

    pub fn flush_save(&mut self) {
        self.bus.card.flush_save();
    }

    pub fn set_3d_scale(&mut self, scale: usize) {
        self.bus.gx.set_res_scale(scale);
    }

    pub fn set_spu_linear_interp(&mut self, enabled: bool) {
        self.bus.spu.linear_interp = enabled;
    }

    pub fn save_state(&self) -> Vec<u8> {
        crate::savestate::serialize(self)
    }

    pub fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        crate::savestate::deserialize(self, data)
    }

    pub fn save_state_to_file(&self, path: &std::path::Path) -> Result<(), String> {
        let data = self.save_state();
        let mut tmp_os = path.as_os_str().to_os_string();
        tmp_os.push(".tmp");
        let tmp_path = PathBuf::from(tmp_os);
        std::fs::write(&tmp_path, &data)
            .map_err(|e| format!("Failed to write temp state: {e}"))?;
        if let Err(e) = std::fs::rename(&tmp_path, path) {
            std::fs::write(path, &data)
                .map_err(|e2| format!("Failed to save state (rename: {e}, write: {e2})"))?;
            let _ = std::fs::remove_file(&tmp_path);
        }
        Ok(())
    }

    pub fn load_state_from_file(&mut self, path: &std::path::Path) -> Result<(), String> {
        let data = std::fs::read(path)
            .map_err(|e| format!("Failed to read save state '{}': {e}", path.display()))?;
        self.load_state(&data)
    }

    /// Soft-resets both CPUs and hardware bus from the loaded ROM image while preserving SRAM/EEPROM save data.
    pub fn soft_reset(&mut self) -> Result<(), String> {
        self.bus.card.flush_save();
        let rom = NdsRom::from_bytes(self.bus.card.rom.clone())?;
        let save_path = self.bus.card.save_path.clone();
        let saved_data = self.bus.card.save_data.clone();
        let res_scale = self.bus.gx.res_scale;
        let linear_interp = self.bus.spu.linear_interp;

        self.arm9 = Cpu::new(true);
        self.arm7 = Cpu::new(false);
        self.arm9.r[15] = rom.header.arm9_entry;
        self.arm7.r[15] = rom.header.arm7_entry;
        self.bus = Bus::new(&rom, save_path);
        self.bus.card.save_data = saved_data;
        self.bus.gx.set_res_scale(res_scale);
        self.bus.spu.linear_interp = linear_interp;
        self.frame_count = 0;
        self.arm9_irqs = 0;
        self.arm7_irqs = 0;
        Ok(())
    }

    pub fn step_frame(&mut self) -> Result<(), String> {
        let mut spu_acc: u32 = 0;
        for y in 0..SCANLINES_PER_FRAME {
            self.bus.vcount = y;

            // Update VCount match flag & IRQ
            self.check_vcount_match(y);

            // Start of VBlank (y == 192)
            if y == VISIBLE_SCANLINES {
                // Latch completed framebuffers BEFORE VBlank handler modifies POWCNT1/DISPCNT
                self.bus.ppu.latch_frame();
                self.bus.gx.latch_frame();

                self.bus.dispstat9 |= 1 << 0; // VBlank flag
                self.bus.dispstat7 |= 1 << 0;
                if (self.bus.dispstat9 & (1 << 3)) != 0 {
                    self.bus.request_irq(true, 0);
                }
                if (self.bus.dispstat7 & (1 << 3)) != 0 {
                    self.bus.request_irq(false, 0);
                }
                self.bus.trigger_dma(true, DmaTrigger::VBlank);
                self.bus.trigger_dma(false, DmaTrigger::VBlank);

                // Perform Display Capture (DISPCAPCNT) and clear enable bit 31 on VBlank
                self.run_display_capture();

                // Swap 3D buffers on VBlank
                self.swap_gx_buffers();
            } else if y == 0 {
                self.bus.dispstat9 &= !(1 << 0);
                self.bus.dispstat7 &= !(1 << 0);
            }

            // Clear HBlank flag during active scanline
            self.bus.dispstat9 &= !(1 << 1);
            self.bus.dispstat7 &= !(1 << 1);

            if y < VISIBLE_SCANLINES {
                self.bus.trigger_dma(true, DmaTrigger::StartOfDisplay);
                if self.bus.ppu.engine_a_disp_mode() == 3 {
                    self.bus.ppu.clear_mmem_fifo();
                    self.bus.trigger_dma(true, DmaTrigger::MainMemDisplay);
                }
            }

            // Run active portion of scanline (interleaved in fine slices for tight ARM9/ARM7 IPC sync)
            for _ in 0..24 {
                self.run_slice(true, 133)?;
                self.run_slice(false, 66)?;
            }

            // Render visible scanline
            if y < VISIBLE_SCANLINES {
                self.render_scanline(y);
            }

            // Enter HBlank
            self.bus.dispstat9 |= 1 << 1;
            self.bus.dispstat7 |= 1 << 1;
            if (self.bus.dispstat9 & (1 << 4)) != 0 {
                self.bus.request_irq(true, 1);
            }
            if (self.bus.dispstat7 & (1 << 4)) != 0 {
                self.bus.request_irq(false, 1);
            }
            if y < VISIBLE_SCANLINES {
                self.bus.trigger_dma(true, DmaTrigger::HBlank);
            }

            // Run HBlank portion of scanline
            self.run_slice(true, CYCLES_PER_SCANLINE_ARM9 / 4)?;
            self.run_slice(false, CYCLES_PER_SCANLINE_ARM7 / 4)?;

            // Step Timers (33.513982 MHz bus clock = ~2130 cycles/scanline)
            let t9_irqs = self.bus.timer9.step(CYCLES_PER_SCANLINE_ARM7 as u32);
            if t9_irqs != 0 {
                self.bus.if9 |= t9_irqs;
            }
            let t7_irqs = self.bus.timer7.step(CYCLES_PER_SCANLINE_ARM7 as u32);
            if t7_irqs != 0 {
                self.bus.if7 |= t7_irqs;
            }

            // Step SPU at exact 32728.5 Hz across 263 scanlines (547 samples/frame = 263 * 2.0798)
            spu_acc += 547;
            let n_samples = (spu_acc / SCANLINES_PER_FRAME as u32) as usize;
            spu_acc %= SCANLINES_PER_FRAME as u32;
            let main_ram = &self.bus.main_ram;
            let arm7_wram = &self.bus.arm7_wram;
            let shared_wram = &self.bus.shared_wram;
            let vram_c = &self.bus.vram_c;
            let vram_d = &self.bus.vram_d;
            let vramcnt_c = self.bus.vramcnt[2];
            let vramcnt_d = self.bus.vramcnt[3];
            let wramcnt = self.bus.wramcnt;
            self.bus.spu.tick_samples(n_samples, |addr| match addr >> 24 {
                0x02 => main_ram[(addr & 0x003F_FFFF) as usize],
                0x03 => {
                    if addr >= 0x0380_0000 {
                        arm7_wram[(addr & 0xFFFF) as usize]
                    } else {
                        match wramcnt & 3 {
                            0 => arm7_wram[(addr & 0xFFFF) as usize],
                            1 => shared_wram[(addr & 0x3FFF) as usize],
                            2 => shared_wram[(0x4000 + (addr & 0x3FFF)) as usize],
                            _ => shared_wram[(addr & 0x7FFF) as usize],
                        }
                    }
                }
                0x06 => {
                    let off = addr & 0x3_FFFF;
                    let mut val = 0u8;
                    if (vramcnt_c & 0x87) == 0x82 {
                        let base = (((vramcnt_c >> 3) & 1) as u32) * 0x20000;
                        if off >= base && off < base + 0x20000 {
                            val |= vram_c[(off - base) as usize];
                        }
                    }
                    if (vramcnt_d & 0x87) == 0x82 {
                        let base = (((vramcnt_d >> 3) & 1) as u32) * 0x20000;
                        if off >= base && off < base + 0x20000 {
                            val |= vram_d[(off - base) as usize];
                        }
                    }
                    val
                }
                _ => 0,
            });
        }

        self.frame_count += 1;
        if self.frame_count % 60 == 0 {
            self.bus.card.flush_save();
        }
        Ok(())
    }

    fn run_display_capture(&mut self) {
        let cap = self.bus.ppu.dispcapcnt;
        if (cap & 0x8000_0000) == 0 {
            return;
        }
        let bank_idx = ((cap >> 16) & 3) as usize;
        let write_ofs = (((cap >> 18) & 3) as usize) * 0x8000;
        let (w, h) = match (cap >> 20) & 3 {
            0 => (128usize, 128usize),
            1 => (256, 64),
            2 => (256, 128),
            _ => (256, 192),
        };
        let src_a_is_3d = ((cap >> 24) & 1) != 0;
        let read_ofs = (((cap >> 26) & 3) as usize) * 0x8000;
        let cap_src = (cap >> 29) & 3;
        let eva = (cap & 0x1F).min(16) as u32;
        let evb = ((cap >> 8) & 0x1F).min(16) as u32;
        let src_b_copy = if cap_src != 0 {
            let dispcnt_a = self.bus.ppu.read_io(0, 0);
            let src_b_bank_idx = ((dispcnt_a >> 18) & 3) as usize;
            Some(
                match src_b_bank_idx {
                    0 => &self.bus.vram_a,
                    1 => &self.bus.vram_b,
                    2 => &self.bus.vram_c,
                    _ => &self.bus.vram_d,
                }
                .clone(),
            )
        } else {
            None
        };
        let src_fb: &[u32; 256 * 192] = if src_a_is_3d {
            &self.bus.gx.fb
        } else {
            &self.bus.ppu.fb_a_capture
        };
        let dst_bank = match bank_idx {
            0 => &mut self.bus.vram_a,
            1 => &mut self.bus.vram_b,
            2 => &mut self.bus.vram_c,
            _ => &mut self.bus.vram_d,
        };
        for y in 0..h {
            for x in 0..w {
                let c15 = match cap_src {
                    0 => {
                        let p = src_fb[y * 256 + x];
                        let r = ((p >> 19) & 0x1F) as u16;
                        let g = ((p >> 11) & 0x1F) as u16;
                        let b = ((p >> 3) & 0x1F) as u16;
                        0x8000 | r | (g << 5) | (b << 10)
                    }
                    1 => {
                        let src_b = src_b_copy.as_deref().unwrap();
                        let roff = (read_ofs + (y * w + x) * 2) & 0x1_FFFE;
                        u16::from_le_bytes([src_b[roff], src_b[roff + 1]]) | 0x8000
                    }
                    _ => {
                        let src_b = src_b_copy.as_deref().unwrap();
                        let p = src_fb[y * 256 + x];
                        let ar = (p >> 19) & 0x1F;
                        let ag = (p >> 11) & 0x1F;
                        let ab = (p >> 3) & 0x1F;
                        let roff = (read_ofs + (y * w + x) * 2) & 0x1_FFFE;
                        let b15 = u16::from_le_bytes([src_b[roff], src_b[roff + 1]]);
                        let br = (b15 & 0x1F) as u32;
                        let bg = ((b15 >> 5) & 0x1F) as u32;
                        let bb = ((b15 >> 10) & 0x1F) as u32;
                        let r = ((ar * eva + br * evb) / 16).min(31) as u16;
                        let g = ((ag * eva + bg * evb) / 16).min(31) as u16;
                        let b = ((ab * eva + bb * evb) / 16).min(31) as u16;
                        0x8000 | r | (g << 5) | (b << 10)
                    }
                };
                let off = (write_ofs + (y * w + x) * 2) & 0x1_FFFE;
                dst_bank[off] = c15 as u8;
                dst_bank[off + 1] = (c15 >> 8) as u8;
            }
        }
        self.bus.ppu.dispcapcnt &= !0x8000_0000;
    }

    fn swap_gx_buffers(&mut self) {
        let vb = crate::bus::VramBanks {
            a: &self.bus.vram_a,
            b: &self.bus.vram_b,
            c: &self.bus.vram_c,
            d: &self.bus.vram_d,
            e: &self.bus.vram_e,
            f: &self.bus.vram_f,
            g: &self.bus.vram_g,
            h: &self.bus.vram_h,
            i: &self.bus.vram_i,
            cnt: self.bus.vramcnt,
        };
        self.bus.gx.swap_buffers_on_vblank(&vb);
    }

    fn render_scanline(&mut self, y: u16) {
        let vb = crate::bus::VramBanks {
            a: &self.bus.vram_a,
            b: &self.bus.vram_b,
            c: &self.bus.vram_c,
            d: &self.bus.vram_d,
            e: &self.bus.vram_e,
            f: &self.bus.vram_f,
            g: &self.bus.vram_g,
            h: &self.bus.vram_h,
            i: &self.bus.vram_i,
            cnt: self.bus.vramcnt,
        };
        let gx_line = self.bus.gx.scanline(y);
        self.bus
            .ppu
            .render_scanline(y, &vb, &self.bus.palette, &self.bus.oam, gx_line);
    }

    fn check_vcount_match(&mut self, y: u16) {
        let lyc9 = ((self.bus.dispstat9 >> 8) & 0xFF) | (((self.bus.dispstat9 >> 7) & 1) << 8);
        if y == lyc9 {
            self.bus.dispstat9 |= 1 << 2;
            if (self.bus.dispstat9 & (1 << 5)) != 0 {
                self.bus.request_irq(true, 2);
            }
        } else {
            self.bus.dispstat9 &= !(1 << 2);
        }

        let lyc7 = ((self.bus.dispstat7 >> 8) & 0xFF) | (((self.bus.dispstat7 >> 7) & 1) << 8);
        if y == lyc7 {
            self.bus.dispstat7 |= 1 << 2;
            if (self.bus.dispstat7 & (1 << 5)) != 0 {
                self.bus.request_irq(false, 2);
            }
        } else {
            self.bus.dispstat7 &= !(1 << 2);
        }
    }

    fn format_uncompiled_diag(&mut self, is_arm9: bool, pc: u32) -> String {
        let region = if is_arm9 && self.bus.itcm_enabled && pc < self.bus.itcm_size {
            "ITCM"
        } else if (pc >> 24) == 0x02 {
            if self.bus.active_ov9.is_some() && pc >= 0x0217_6EA0 {
                "MainRAM/OV9"
            } else {
                "MainRAM"
            }
        } else if (pc >> 24) == 0x03 {
            if pc >= 0x0380_0000 { "ARM7_WRAM" } else { "SharedWRAM" }
        } else {
            "Other"
        };
        let mut words = [0u32; 8];
        let base_dump = pc.wrapping_sub(8) & !3;
        for (i, w) in words.iter_mut().enumerate() {
            *w = self.bus.read32(is_arm9, base_dump.wrapping_add((i * 4) as u32));
        }
        let cpu = if is_arm9 { &self.arm9 } else { &self.arm7 };
        let (ime, ie, if_) = if is_arm9 {
            (self.bus.ime9, self.bus.ie9, self.bus.if9)
        } else {
            (self.bus.ime7, self.bus.ie7, self.bus.if7)
        };
        format!(
            "Uncompiled {} {} PC 0x{:08X} [{}] (frame={}, vcount={}, ov9={:?}, cpsr=0x{:08X}, lr=0x{:08X}, sp=0x{:08X}, ime={}, ie=0x{:X}, if=0x{:X}, r0..r3={:08X?}, mem@0x{:08X}={:08X?}, recent={:08X?})",
            if is_arm9 { "ARM9" } else { "ARM7" },
            if cpu.is_thumb() { "Thumb" } else { "ARM" },
            pc,
            region,
            self.frame_count,
            self.bus.vcount,
            self.bus.active_ov9,
            cpu.cpsr,
            cpu.r[14],
            cpu.r[13],
            ime,
            ie,
            if_,
            &cpu.r[..4],
            base_dump,
            words,
            cpu.recent_trace()
        )
    }

    fn run_slice(&mut self, is_arm9: bool, cycles: i32) -> Result<(), String> {
        let cpu = if is_arm9 { &mut self.arm9 } else { &mut self.arm7 };
        cpu.cycles = cycles;

        while cpu.cycles > 0 {
            // Check pending IRQs
            if is_arm9 && self.bus.gx.fifo_irq_requested() && (self.bus.ie9 & (1 << 21)) != 0 {
                self.bus.if9 |= 1 << 21;
            }
            if self.bus.irq_pending(is_arm9) {
                cpu.halted = false;
                if !cpu.irq_disabled() {
                    if is_arm9 {
                        self.arm9_irqs += 1;
                    } else {
                        self.arm7_irqs += 1;
                    }
                    cpu.enter_irq(&mut self.bus);
                }
            }

            if cpu.halted {
                cpu.cycles = 0;
                break;
            }

            let pc = cpu.r[15];
            // Check BIOS IRQ trampoline return sentinel
            if cpu.mode() == crate::cpu::MODE_IRQ
                && ((is_arm9 && pc == 0xFFFF_FFF0) || (!is_arm9 && pc == 0xFFFF_FFF4))
            {
                cpu.exit_irq_trampoline(&mut self.bus);
                continue;
            }

            // Re-check IntrWait / VBlankIntrWait condition when returning from an IRQ
            if cpu.mode() != crate::cpu::MODE_IRQ {
                if let Some(wait_mask) = cpu.intr_wait_mask {
                    let flags_addr = if is_arm9 {
                        cpu.dtcm_base.wrapping_add(0x3FF8)
                    } else {
                        0x0380_FFF8
                    };
                    let cur = self.bus.read32(is_arm9, flags_addr);
                    if (cur & wait_mask) != 0 {
                        self.bus.write32(is_arm9, flags_addr, cur & !wait_mask);
                        cpu.intr_wait_mask = None;
                    } else {
                        cpu.halted = true;
                        cpu.cycles = 0;
                        break;
                    }
                }
            }

            cpu.record_pc(pc);
            let func_opt = if is_arm9 {
                (self.dispatch_arm9)(pc, self.bus.active_ov9)
            } else {
                (self.dispatch_arm7)(pc)
            };

            let Some(func) = func_opt else {
                let diag = self.format_uncompiled_diag(is_arm9, pc);
                if crate::trace_enabled() {
                    eprintln!("[UNCOMPILED] {}", diag);
                }
                if let Some(log_path) = std::env::var_os("SJ_UNCOMPILED_LOG") {
                    use std::io::Write;
                    if let Ok(mut f) = std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&log_path)
                    {
                        let _ = writeln!(f, "{}", diag);
                    }
                }
                return Err(diag);
            };

            let prev_cycles = cpu.cycles;
            let action = func(cpu, &mut self.bus, pc);
            match action {
                DispatchAction::Jump(next_pc) => {
                    if next_pc == pc && cpu.cycles == prev_cycles {
                        return Err(format!(
                            "Stuck/uncompiled mid-function {} PC 0x{:08X} (frame={}, vcount={}, ov9={:?}, lr=0x{:08X}, recent={:08X?})",
                            if is_arm9 { "ARM9" } else { "ARM7" },
                            pc,
                            self.frame_count,
                            self.bus.vcount,
                            self.bus.active_ov9,
                            cpu.r[14],
                            cpu.recent_trace()
                        ));
                    }
                    cpu.r[15] = next_pc;
                }
                DispatchAction::Yield(next_pc) => {
                    cpu.r[15] = next_pc;
                    if cpu.cycles <= 0 || (cpu.halted && !self.bus.irq_pending(is_arm9)) {
                        break;
                    }
                }
                DispatchAction::Uncompiled(bad_pc) => {
                    return Err(format!(
                        "Uncompiled {} target 0x{:08X} from 0x{:08X} (frame={}, ov9={:?}, lr=0x{:08X}, recent={:08X?})",
                        if is_arm9 { "ARM9" } else { "ARM7" },
                        bad_pc,
                        pc,
                        self.frame_count,
                        self.bus.active_ov9,
                        cpu.r[14],
                        cpu.recent_trace()
                    ));
                }
            }
        }
        Ok(())
    }
}
