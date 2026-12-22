use std::path::PathBuf;

use sj_nds::NdsRom;

use crate::card::Gamecard;
use crate::dma::{DmaController, DmaTrigger};
use crate::gx::Gx;
use crate::ipc::Ipc;
use crate::math::MathUnit;
use crate::ppu::Ppu;
use crate::rtc::Rtc;
use crate::spi::SpiBus;
use crate::spu::Spu;
use crate::timer::Timers;

pub struct VramBanks<'a> {
    pub a: &'a [u8],
    pub b: &'a [u8],
    pub c: &'a [u8],
    pub d: &'a [u8],
    pub e: &'a [u8],
    pub f: &'a [u8],
    pub g: &'a [u8],
    pub h: &'a [u8],
    pub i: &'a [u8],
    pub cnt: [u8; 9],
}

impl<'a> VramBanks<'a> {
    #[inline]
    fn bank_enabled(&self, idx: usize) -> bool {
        (self.cnt[idx] & 0x80) != 0
    }

    #[inline]
    fn bank_mst(&self, idx: usize) -> u8 {
        self.cnt[idx] & 7
    }

    #[inline]
    fn bank_ofs(&self, idx: usize) -> u8 {
        (self.cnt[idx] >> 3) & 3
    }

    pub fn read_bg_a(&self, off: u32) -> u8 {
        let mut val = 0u8;
        let off = off & 0x7_FFFF;
        // A..D (128KB each, MST=1, OFS=0..3 -> 0x00000, 0x20000, 0x40000, 0x60000)
        for (idx, bank) in [(0, self.a), (1, self.b), (2, self.c), (3, self.d)] {
            if self.bank_enabled(idx) && self.bank_mst(idx) == 1 {
                let base = (self.bank_ofs(idx) as u32) * 0x20000;
                if off >= base && off < base + 0x20000 {
                    val |= bank[(off - base) as usize];
                }
            }
        }
        // E (64KB, MST=1 -> 0x00000..0x10000)
        if self.bank_enabled(4) && self.bank_mst(4) == 1 && off < 0x10000 {
            val |= self.e[off as usize];
        }
        // F, G (16KB each, MST=1 -> base = (ofs&1)*0x4000 + ((ofs>>1)&1)*0x10000)
        for (idx, bank) in [(5, self.f), (6, self.g)] {
            if self.bank_enabled(idx) && self.bank_mst(idx) == 1 {
                let ofs = self.bank_ofs(idx) as u32;
                let base = (ofs & 1) * 0x4000 + ((ofs >> 1) & 1) * 0x10000;
                if off >= base && off < base + 0x4000 {
                    val |= bank[(off - base) as usize];
                }
            }
        }
        val
    }

    pub fn read_obj_a(&self, off: u32) -> u8 {
        let mut val = 0u8;
        let off = off & 0x3_FFFF;
        for (idx, bank) in [(0, self.a), (1, self.b)] {
            if self.bank_enabled(idx) && self.bank_mst(idx) == 2 {
                let base = ((self.bank_ofs(idx) & 1) as u32) * 0x20000;
                if off >= base && off < base + 0x20000 {
                    val |= bank[(off - base) as usize];
                }
            }
        }
        if self.bank_enabled(4) && self.bank_mst(4) == 2 && off < 0x10000 {
            val |= self.e[off as usize];
        }
        for (idx, bank) in [(5, self.f), (6, self.g)] {
            if self.bank_enabled(idx) && self.bank_mst(idx) == 2 {
                let ofs = self.bank_ofs(idx) as u32;
                let base = (ofs & 1) * 0x4000 + ((ofs >> 1) & 1) * 0x10000;
                if off >= base && off < base + 0x4000 {
                    val |= bank[(off - base) as usize];
                }
            }
        }
        val
    }

    pub fn read_bg_b(&self, off: u32) -> u8 {
        let mut val = 0u8;
        let off = off & 0x1_FFFF;
        if self.bank_enabled(2) && self.bank_mst(2) == 4 {
            val |= self.c[off as usize];
        }
        if self.bank_enabled(7) && self.bank_mst(7) == 1 && off < 0x8000 {
            val |= self.h[off as usize];
        }
        if self.bank_enabled(8) && self.bank_mst(8) == 1 && off >= 0x8000 && off < 0xC000 {
            val |= self.i[(off - 0x8000) as usize];
        }
        val
    }

    pub fn read_obj_b(&self, off: u32) -> u8 {
        let mut val = 0u8;
        let off = off & 0x1_FFFF;
        if self.bank_enabled(3) && self.bank_mst(3) == 4 {
            val |= self.d[off as usize];
        }
        if self.bank_enabled(8) && self.bank_mst(8) == 2 && off < 0x4000 {
            val |= self.i[off as usize];
        }
        val
    }

    pub fn read_tex(&self, off: u32) -> u8 {
        let mut val = 0u8;
        let off = off & 0x7_FFFF;
        for (idx, bank) in [(0, self.a), (1, self.b), (2, self.c), (3, self.d)] {
            if self.bank_enabled(idx) && self.bank_mst(idx) == 3 {
                let base = (self.bank_ofs(idx) as u32) * 0x20000;
                if off >= base && off < base + 0x20000 {
                    val |= bank[(off - base) as usize];
                }
            }
        }
        val
    }

    pub fn read_tex_pal(&self, off: u32) -> u8 {
        let mut val = 0u8;
        let off = off & 0x1_FFFF;
        if self.bank_enabled(4) && self.bank_mst(4) == 3 && off < 0x10000 {
            val |= self.e[off as usize];
        }
        for (idx, bank) in [(5, self.f), (6, self.g)] {
            if self.bank_enabled(idx) && self.bank_mst(idx) == 3 {
                let ofs = self.bank_ofs(idx) as u32;
                let base = (ofs & 1) * 0x4000 + ((ofs >> 1) & 1) * 0x10000;
                if off >= base && off < base + 0x4000 {
                    val |= bank[(off - base) as usize];
                }
            }
        }
        val
    }

    #[inline]
    pub fn read_bg_a_u8(&self, off: u32) -> u8 {
        self.read_bg_a(off)
    }

    #[inline]
    pub fn read_bg_a_u16(&self, off: u32) -> u16 {
        let lo = self.read_bg_a(off) as u16;
        let hi = self.read_bg_a(off.wrapping_add(1)) as u16;
        lo | (hi << 8)
    }

    #[inline]
    pub fn read_bg_b_u8(&self, off: u32) -> u8 {
        self.read_bg_b(off)
    }

    #[inline]
    pub fn read_bg_b_u16(&self, off: u32) -> u16 {
        let lo = self.read_bg_b(off) as u16;
        let hi = self.read_bg_b(off.wrapping_add(1)) as u16;
        lo | (hi << 8)
    }

    #[inline]
    pub fn read_obj_a_u8(&self, off: u32) -> u8 {
        self.read_obj_a(off)
    }

    #[inline]
    pub fn read_obj_a_u16(&self, off: u32) -> u16 {
        let lo = self.read_obj_a(off) as u16;
        let hi = self.read_obj_a(off.wrapping_add(1)) as u16;
        lo | (hi << 8)
    }

    #[inline]
    pub fn read_obj_b_u8(&self, off: u32) -> u8 {
        self.read_obj_b(off)
    }

    #[inline]
    pub fn read_obj_b_u16(&self, off: u32) -> u16 {
        let lo = self.read_obj_b(off) as u16;
        let hi = self.read_obj_b(off.wrapping_add(1)) as u16;
        lo | (hi << 8)
    }

    #[inline]
    pub fn read_tex_u8(&self, off: u32) -> u8 {
        self.read_tex(off)
    }

    #[inline]
    pub fn read_tex_u16(&self, off: u32) -> u16 {
        let lo = self.read_tex(off) as u16;
        let hi = self.read_tex(off.wrapping_add(1)) as u16;
        lo | (hi << 8)
    }

    #[inline]
    pub fn read_tex_u32(&self, off: u32) -> u32 {
        let b0 = self.read_tex(off) as u32;
        let b1 = self.read_tex(off.wrapping_add(1)) as u32;
        let b2 = self.read_tex(off.wrapping_add(2)) as u32;
        let b3 = self.read_tex(off.wrapping_add(3)) as u32;
        b0 | (b1 << 8) | (b2 << 16) | (b3 << 24)
    }

    #[inline]
    pub fn read_tex_pal_u16(&self, off: u32) -> u16 {
        let lo = self.read_tex_pal(off) as u16;
        let hi = self.read_tex_pal(off.wrapping_add(1)) as u16;
        lo | (hi << 8)
    }

    #[inline]
    pub fn read_lcdc_u16(&self, bank: usize, off: u32) -> u16 {
        let base = (bank as u32) * 0x20000 + off;
        let lo = self.read_lcdc(base) as u16;
        let hi = self.read_lcdc(base.wrapping_add(1)) as u16;
        lo | (hi << 8)
    }

    pub fn read_bg_ext_pal_a(&self, slot: usize, off: u32) -> u16 {
        let off = (off & 0x1FFE) as usize;
        let mut val = 0u16;
        if self.bank_enabled(4) && self.bank_mst(4) == 4 && slot < 4 {
            let idx = slot * 0x2000 + off;
            val |= u16::from_le_bytes([self.e[idx], self.e[idx + 1]]);
        }
        for (b_idx, bank) in [(5, self.f), (6, self.g)] {
            if self.bank_enabled(b_idx) && self.bank_mst(b_idx) == 4 {
                let base_slot = if (self.bank_ofs(b_idx) & 1) == 0 { 0 } else { 2 };
                if slot >= base_slot && slot < base_slot + 2 {
                    let idx = (slot - base_slot) * 0x2000 + off;
                    val |= u16::from_le_bytes([bank[idx], bank[idx + 1]]);
                }
            }
        }
        val
    }

    pub fn read_bg_ext_pal_b(&self, slot: usize, off: u32) -> u16 {
        let off = (off & 0x1FFE) as usize;
        if self.bank_enabled(7) && self.bank_mst(7) == 2 && slot < 4 {
            let idx = slot * 0x2000 + off;
            u16::from_le_bytes([self.h[idx], self.h[idx + 1]])
        } else {
            0
        }
    }

    pub fn read_obj_ext_pal_a(&self, off: u32) -> u16 {
        let off = (off & 0x1FFE) as usize;
        let mut val = 0u16;
        for (b_idx, bank) in [(5, self.f), (6, self.g)] {
            if self.bank_enabled(b_idx) && self.bank_mst(b_idx) == 5 {
                val |= u16::from_le_bytes([bank[off], bank[off + 1]]);
            }
        }
        val
    }

    pub fn read_obj_ext_pal_b(&self, off: u32) -> u16 {
        let off = (off & 0x1FFE) as usize;
        if self.bank_enabled(8) && self.bank_mst(8) == 3 {
            u16::from_le_bytes([self.i[off], self.i[off + 1]])
        } else {
            0
        }
    }

    pub fn read_lcdc(&self, off: u32) -> u8 {
        match off {
            0x00000..=0x1FFFF if self.bank_enabled(0) && self.bank_mst(0) == 0 => self.a[off as usize],
            0x20000..=0x3FFFF if self.bank_enabled(1) && self.bank_mst(1) == 0 => self.b[(off - 0x20000) as usize],
            0x40000..=0x5FFFF if self.bank_enabled(2) && self.bank_mst(2) == 0 => self.c[(off - 0x40000) as usize],
            0x60000..=0x7FFFF if self.bank_enabled(3) && self.bank_mst(3) == 0 => self.d[(off - 0x60000) as usize],
            0x80000..=0x8FFFF if self.bank_enabled(4) && self.bank_mst(4) == 0 => self.e[(off - 0x80000) as usize],
            0x90000..=0x93FFF if self.bank_enabled(5) && self.bank_mst(5) == 0 => self.f[(off - 0x90000) as usize],
            0x94000..=0x97FFF if self.bank_enabled(6) && self.bank_mst(6) == 0 => self.g[(off - 0x94000) as usize],
            0x98000..=0x9FFFF if self.bank_enabled(7) && self.bank_mst(7) == 0 => self.h[(off - 0x98000) as usize],
            0xA0000..=0xA3FFF if self.bank_enabled(8) && self.bank_mst(8) == 0 => self.i[(off - 0xA0000) as usize],
            _ => 0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct OverlayMeta {
    pub id: u32,
    pub sig_ram_off: usize,
    pub sig: [u8; 8],
    pub sig_len: usize,
}

pub struct Bus {
    // RAM
    pub main_ram: Vec<u8>,   // 4MB
    pub itcm: Vec<u8>,       // 32KB
    pub dtcm: Vec<u8>,       // 16KB
    pub shared_wram: Vec<u8>, // 32KB
    pub arm7_wram: Vec<u8>,  // 64KB
    pub palette: Box<[u8; 0x800]>,
    pub oam: Box<[u8; 0x800]>,

    // VRAM A..I (656KB total)
    pub vram_a: Vec<u8>, // 128KB
    pub vram_b: Vec<u8>, // 128KB
    pub vram_c: Vec<u8>, // 128KB
    pub vram_d: Vec<u8>, // 128KB
    pub vram_e: Vec<u8>, // 64KB
    pub vram_f: Vec<u8>, // 16KB
    pub vram_g: Vec<u8>, // 16KB
    pub vram_h: Vec<u8>, // 32KB
    pub vram_i: Vec<u8>, // 16KB
    pub vramcnt: [u8; 9],
    pub wramcnt: u8,

    // TCM config mirrored from ARM9 CP15
    pub dtcm_enabled: bool,
    pub itcm_enabled: bool,
    pub dtcm_base: u32,
    pub dtcm_size: u32,
    pub itcm_size: u32,

    // Interrupts
    pub ime9: u32,
    pub ie9: u32,
    pub if9: u32,
    pub ime7: u32,
    pub ie7: u32,
    pub if7: u32,

    // Display timing & input
    pub dispstat9: u16,
    pub dispstat7: u16,
    pub vcount: u16,
    pub keyinput: u16,  // active low (0x03FF = all released)
    pub keycnt: u16,    // 0x04000132 keypad IRQ control
    pub extkeyin: u16,  // active low (0x007F = all released)
    pub powcnt1: u16,
    pub powcnt2: u16,
    pub exmemcnt: u16,
    pub postflg9: u8,
    pub postflg7: u8,

    // Active ARM9 overlay tracking
    pub active_ov9: Option<u32>,
    pub ov9_meta: Vec<OverlayMeta>,
    pub ov9_watch_start: usize,
    pub ov9_watch_end: usize,

    // Peripherals
    pub ipc: Ipc,
    pub dma9: DmaController,
    pub dma7: DmaController,
    pub timer9: Timers,
    pub timer7: Timers,
    pub math: MathUnit,
    pub card: Gamecard,
    pub spi: SpiBus,
    pub rtc: Rtc,

    // Media engines
    pub ppu: Ppu,
    pub gx: Gx,
    pub spu: Spu,
}

impl Bus {
    fn compute_ov9_metadata(overlays: &[sj_nds::OverlayImage]) -> (Vec<OverlayMeta>, usize, usize) {
        if overlays.is_empty() {
            return (Vec::new(), usize::MAX, 0);
        }
        let min_ov_len = overlays.iter().map(|ov| ov.data.len()).min().unwrap_or(0);
        let default_off = if min_ov_len >= 0x38 {
            (min_ov_len - 0x34) & !3
        } else {
            0
        };

        // Pick a signature offset near the tail (unaffected by in-place DS-Protect header decryption)
        // that produces distinct non-zero 8-byte signatures across all overlays.
        let mut rel_sig_off = default_off;
        if overlays.len() > 1 && min_ov_len >= 8 {
            let mut candidate = default_off.min((min_ov_len - 8) & !3);
            loop {
                let mut unique = true;
                for i in 0..overlays.len() {
                    let si = &overlays[i].data[candidate..candidate + 8];
                    if si.iter().all(|&b| b == 0) {
                        unique = false;
                        break;
                    }
                    for j in (i + 1)..overlays.len() {
                        if si == &overlays[j].data[candidate..candidate + 8] {
                            unique = false;
                            break;
                        }
                    }
                    if !unique {
                        break;
                    }
                }
                if unique {
                    rel_sig_off = candidate;
                    break;
                }
                if candidate < 4 {
                    break;
                }
                candidate -= 4;
            }
        }

        let mut meta = Vec::with_capacity(overlays.len());
        let mut watch_start = usize::MAX;
        let mut watch_end = 0usize;
        for ov in overlays {
            let mut sig = [0u8; 8];
            let sig_len = ov.data.len().saturating_sub(rel_sig_off).min(8);
            if sig_len > 0 {
                sig[..sig_len].copy_from_slice(&ov.data[rel_sig_off..rel_sig_off + sig_len]);
            }
            let sig_ram_off = ((ov.ram_addr & 0x003F_FFFF) as usize).saturating_add(rel_sig_off);
            watch_start = watch_start.min(sig_ram_off);
            watch_end = watch_end.max(sig_ram_off.saturating_add(sig_len));
            meta.push(OverlayMeta {
                id: ov.id,
                sig_ram_off,
                sig,
                sig_len,
            });
        }
        (meta, watch_start, watch_end)
    }

    pub fn new(rom: &NdsRom, save_path: Option<PathBuf>) -> Self {
        let (ov9_meta, ov9_watch_start, ov9_watch_end) = Self::compute_ov9_metadata(&rom.arm9_overlays);
        let mut bus = Self {
            main_ram: vec![0u8; 4 * 1024 * 1024],
            itcm: vec![0u8; 32 * 1024],
            dtcm: vec![0u8; 16 * 1024],
            shared_wram: vec![0u8; 32 * 1024],
            arm7_wram: vec![0u8; 64 * 1024],
            palette: Box::new([0u8; 0x800]),
            oam: Box::new([0u8; 0x800]),
            vram_a: vec![0u8; 128 * 1024],
            vram_b: vec![0u8; 128 * 1024],
            vram_c: vec![0u8; 128 * 1024],
            vram_d: vec![0u8; 128 * 1024],
            vram_e: vec![0u8; 64 * 1024],
            vram_f: vec![0u8; 16 * 1024],
            vram_g: vec![0u8; 16 * 1024],
            vram_h: vec![0u8; 32 * 1024],
            vram_i: vec![0u8; 16 * 1024],
            vramcnt: [0; 9],
            wramcnt: 3, // ARM7 owns shared WRAM by default at boot
            dtcm_enabled: true,
            itcm_enabled: true,
            dtcm_base: 0x027E_0000,
            dtcm_size: 0x4000,
            itcm_size: 0x8000,
            ime9: 0,
            ie9: 0,
            if9: 0,
            ime7: 0,
            ie7: 0,
            if7: 0,
            dispstat9: 0,
            dispstat7: 0,
            vcount: 0,
            keyinput: 0x03FF,
            keycnt: 0,
            extkeyin: 0x007F,
            powcnt1: 0x820F,
            powcnt2: 0x0001,
            exmemcnt: 0,
            postflg9: 1,
            postflg7: 1,
            active_ov9: None,
            ov9_meta,
            ov9_watch_start,
            ov9_watch_end,
            ipc: Ipc::new(),
            dma9: DmaController::new(),
            dma7: DmaController::new(),
            timer9: Timers::new(),
            timer7: Timers::new(),
            math: MathUnit::new(),
            card: Gamecard::new(rom.raw.clone(), save_path),
            spi: SpiBus::new(),
            rtc: Rtc::new(),
            ppu: Ppu::new(),
            gx: Gx::new(),
            spu: Spu::new(),
        };
        bus.init_boot_state(rom);
        bus
    }

    fn init_boot_state(&mut self, rom: &NdsRom) {
        // Load ARM9 binary into Main RAM
        let a9_start = rom.header.arm9_rom_offset as usize;
        let a9_end = a9_start + rom.header.arm9_size as usize;
        let a9_dst = (rom.header.arm9_ram_addr & 0x003F_FFFF) as usize;
        if a9_end <= rom.raw.len() && a9_dst + rom.header.arm9_size as usize <= self.main_ram.len() {
            self.main_ram[a9_dst..a9_dst + rom.header.arm9_size as usize]
                .copy_from_slice(&rom.raw[a9_start..a9_end]);
        }

        // Load ARM7 binary into ARM7 WRAM or Main RAM
        let a7_start = rom.header.arm7_rom_offset as usize;
        let a7_end = a7_start + rom.header.arm7_size as usize;
        if a7_end <= rom.raw.len() {
            let a7_addr = rom.header.arm7_ram_addr;
            for (i, &b) in rom.raw[a7_start..a7_end].iter().enumerate() {
                self.write8(false, a7_addr.wrapping_add(i as u32), b);
            }
        }

        // NDS Boot Info at 0x027FF000..0x027FFFFF
        // Chip ID at 0x027FF800 & 0x027FF804 & 0x027FFC00 & 0x027FFC04
        let chip_id: u32 = 0x0000_7FC2;
        for addr in [0x027F_F800, 0x027F_F804, 0x027F_FC00, 0x027F_FC04] {
            self.write32(true, addr, chip_id);
        }
        // Header CRC16 at 0x027FF808, 0x027FFC08
        let hdr_crc = u16::from_le_bytes([rom.header.raw_header[0x15E], rom.header.raw_header[0x15F]]);
        self.write16(true, 0x027F_F808, hdr_crc);
        self.write16(true, 0x027F_FC08, hdr_crc);
        // Boot indicator
        self.write16(true, 0x027F_FC40, 0x0001);
        // Firmware user settings copy at 0x027FFC80 (0x70 bytes)
        for i in 0..0x70 {
            self.write8(true, 0x027F_FC80 + i as u32, self.spi.firmware[0x3FE00 + i]);
        }
        // Copy ROM header (0x170 bytes) to 0x027FFE00
        for i in 0..0x170 {
            self.write8(true, 0x027F_FE00 + i as u32, rom.header.raw_header[i]);
        }
    }

    pub fn vram_banks(&self) -> VramBanks<'_> {
        VramBanks {
            a: &self.vram_a,
            b: &self.vram_b,
            c: &self.vram_c,
            d: &self.vram_d,
            e: &self.vram_e,
            f: &self.vram_f,
            g: &self.vram_g,
            h: &self.vram_h,
            i: &self.vram_i,
            cnt: self.vramcnt,
        }
    }

    #[inline]
    pub fn request_irq(&mut self, is_arm9: bool, bit: u32) {
        if is_arm9 {
            self.if9 |= 1 << bit;
        } else {
            self.if7 |= 1 << bit;
        }
    }

    #[inline]
    pub fn sync_tcm(
        &mut self,
        dtcm_base: u32,
        dtcm_size: u32,
        itcm_size: u32,
        dtcm_enabled: bool,
        itcm_enabled: bool,
    ) {
        self.dtcm_base = dtcm_base;
        self.dtcm_size = dtcm_size;
        self.itcm_size = itcm_size;
        self.dtcm_enabled = dtcm_enabled;
        self.itcm_enabled = itcm_enabled;
    }

    #[inline]
    fn update_active_ov9(&mut self) {
        self.active_ov9 = self.ov9_meta.iter().find_map(|m| {
            if m.sig_len > 0
                && m.sig_ram_off + m.sig_len <= self.main_ram.len()
                && self.main_ram[m.sig_ram_off..m.sig_ram_off + m.sig_len] == m.sig[..m.sig_len]
            {
                Some(m.id)
            } else {
                None
            }
        });
    }

    #[inline]
    fn check_ov9_write(&mut self, main_ram_off: usize, len: usize) {
        if main_ram_off < self.ov9_watch_end && main_ram_off.saturating_add(len) > self.ov9_watch_start {
            self.update_active_ov9();
        }
    }

    pub fn irq_pending(&self, is_arm9: bool) -> bool {
        if is_arm9 {
            self.ime9 != 0 && (self.ie9 & self.if9) != 0
        } else {
            self.ime7 != 0 && (self.ie7 & self.if7) != 0
        }
    }

    pub fn check_key_irq(&mut self) {
        if (self.keycnt & (1 << 14)) == 0 {
            return;
        }
        let mask = self.keycnt & 0x03FF;
        if mask == 0 {
            return;
        }
        let pressed = (!self.keyinput) & 0x03FF;
        let and_mode = (self.keycnt & (1 << 15)) != 0;
        let hit = if and_mode {
            (pressed & mask) == mask
        } else {
            (pressed & mask) != 0
        };
        if hit {
            self.request_irq(true, 12);
            self.request_irq(false, 12);
        }
    }

    pub fn set_touch(&mut self, x: u16, y: u16, down: bool) {
        self.spi.touch_x = x;
        self.spi.touch_y = y;
        self.spi.touch_down = down;
        if down {
            self.extkeyin &= !(1 << 6); // pen down (active low)
        } else {
            self.extkeyin |= 1 << 6;
        }
    }

    // ---- Memory Reads ----

    pub fn read8(&mut self, is_arm9: bool, addr: u32) -> u8 {
        if is_arm9 {
            if self.itcm_enabled && addr < self.itcm_size {
                return self.itcm[(addr & 0x7FFF) as usize];
            }
            if self.dtcm_enabled && addr >= self.dtcm_base && addr < self.dtcm_base.wrapping_add(self.dtcm_size) {
                return self.dtcm[((addr - self.dtcm_base) & 0x3FFF) as usize];
            }
        }
        match addr >> 24 {
            0x02 => self.main_ram[(addr & 0x003F_FFFF) as usize],
            0x03 => self.read_wram8(is_arm9, addr),
            0x04 => self.read_io8(is_arm9, addr),
            0x05 => self.palette[(addr & 0x7FF) as usize],
            0x06 => self.read_vram8(is_arm9, addr),
            0x07 => self.oam[(addr & 0x7FF) as usize],
            _ => 0,
        }
    }

    #[inline]
    fn read_le16(slice: &[u8], off: usize) -> u16 {
        u16::from_le_bytes([slice[off], slice[off + 1]])
    }

    #[inline]
    fn read_le32(slice: &[u8], off: usize) -> u32 {
        u32::from_le_bytes([slice[off], slice[off + 1], slice[off + 2], slice[off + 3]])
    }

    #[inline]
    fn write_le16(slice: &mut [u8], off: usize, val: u16) {
        let b = val.to_le_bytes();
        slice[off] = b[0];
        slice[off + 1] = b[1];
    }

    #[inline]
    fn write_le32(slice: &mut [u8], off: usize, val: u32) {
        slice[off..off + 4].copy_from_slice(&val.to_le_bytes());
    }

    pub fn read16(&mut self, is_arm9: bool, addr: u32) -> u16 {
        let addr = addr & !1;
        if is_arm9 {
            if self.itcm_enabled && addr < self.itcm_size {
                return Self::read_le16(&self.itcm, (addr & 0x7FFE) as usize);
            }
            if self.dtcm_enabled && addr >= self.dtcm_base && addr < self.dtcm_base.wrapping_add(self.dtcm_size) {
                return Self::read_le16(&self.dtcm, ((addr - self.dtcm_base) & 0x3FFE) as usize);
            }
        }
        match addr >> 24 {
            0x02 => Self::read_le16(&self.main_ram, (addr & 0x003F_FFFE) as usize),
            0x03 => self.read_wram16(is_arm9, addr),
            0x04 => self.read_io16(is_arm9, addr),
            0x05 => Self::read_le16(&self.palette[..], (addr & 0x7FE) as usize),
            0x06 => {
                let lo = self.read_vram8(is_arm9, addr) as u16;
                let hi = self.read_vram8(is_arm9, addr.wrapping_add(1)) as u16;
                lo | (hi << 8)
            }
            0x07 => Self::read_le16(&self.oam[..], (addr & 0x7FE) as usize),
            _ => 0,
        }
    }

    /// ARMv4T (ARM7) LDRH: unaligned halfword reads rotate right by 8 bits.
    pub fn read16_arm7_rot(&mut self, addr: u32) -> u32 {
        let val = self.read16(false, addr & !1) as u32;
        if (addr & 1) != 0 {
            val.rotate_right(8)
        } else {
            val
        }
    }

    /// ARMv4T (ARM7) LDRSH: unaligned signed halfword reads sign-extend the addressed byte.
    pub fn read16_arm7_signed(&mut self, addr: u32) -> u32 {
        if (addr & 1) != 0 {
            self.read8(false, addr) as i8 as i32 as u32
        } else {
            self.read16(false, addr) as i16 as i32 as u32
        }
    }

    pub fn read32_rot(&mut self, is_arm9: bool, addr: u32) -> u32 {
        let val = self.read32(is_arm9, addr & !3);
        val.rotate_right((addr & 3) * 8)
    }

    pub fn read32(&mut self, is_arm9: bool, addr: u32) -> u32 {
        let addr = addr & !3;
        if is_arm9 {
            if self.itcm_enabled && addr < self.itcm_size {
                return Self::read_le32(&self.itcm, (addr & 0x7FFC) as usize);
            }
            if self.dtcm_enabled && addr >= self.dtcm_base && addr < self.dtcm_base.wrapping_add(self.dtcm_size) {
                return Self::read_le32(&self.dtcm, ((addr - self.dtcm_base) & 0x3FFC) as usize);
            }
        }
        match addr >> 24 {
            0x02 => Self::read_le32(&self.main_ram, (addr & 0x003F_FFFC) as usize),
            0x03 => self.read_wram32(is_arm9, addr),
            0x04 => self.read_io32(is_arm9, addr),
            0x05 => Self::read_le32(&self.palette[..], (addr & 0x7FC) as usize),
            0x06 => {
                let b0 = self.read_vram8(is_arm9, addr) as u32;
                let b1 = self.read_vram8(is_arm9, addr.wrapping_add(1)) as u32;
                let b2 = self.read_vram8(is_arm9, addr.wrapping_add(2)) as u32;
                let b3 = self.read_vram8(is_arm9, addr.wrapping_add(3)) as u32;
                b0 | (b1 << 8) | (b2 << 16) | (b3 << 24)
            }
            0x07 => Self::read_le32(&self.oam[..], (addr & 0x7FC) as usize),
            _ => 0,
        }
    }

    // ---- Memory Writes ----

    pub fn write8(&mut self, is_arm9: bool, addr: u32, val: u8) {
        if is_arm9 {
            if self.itcm_enabled && addr < self.itcm_size {
                self.itcm[(addr & 0x7FFF) as usize] = val;
                return;
            }
            if self.dtcm_enabled && addr >= self.dtcm_base && addr < self.dtcm_base.wrapping_add(self.dtcm_size) {
                self.dtcm[((addr - self.dtcm_base) & 0x3FFF) as usize] = val;
                return;
            }
        }
        match addr >> 24 {
            0x02 => {
                let off = (addr & 0x003F_FFFF) as usize;
                self.main_ram[off] = val;
                self.check_ov9_write(off, 1);
            }
            0x03 => self.write_wram8(is_arm9, addr, val),
            0x04 => self.write_io8(is_arm9, addr, val),
            0x05 | 0x07 => {
                // NDS hardware ignores 8-bit CPU writes to Palette RAM and OAM
            }
            0x06 => {
                // NDS hardware ignores 8-bit ARM9 writes to VRAM; ARM7 VRAM C/D supports 8-bit writes
                if !is_arm9 {
                    self.write_vram8(false, addr, val);
                }
            }
            _ => {}
        }
    }

    pub fn write16(&mut self, is_arm9: bool, addr: u32, val: u16) {
        let addr = addr & !1;
        if is_arm9 {
            if self.itcm_enabled && addr < self.itcm_size {
                Self::write_le16(&mut self.itcm, (addr & 0x7FFE) as usize, val);
                return;
            }
            if self.dtcm_enabled && addr >= self.dtcm_base && addr < self.dtcm_base.wrapping_add(self.dtcm_size) {
                Self::write_le16(&mut self.dtcm, ((addr - self.dtcm_base) & 0x3FFE) as usize, val);
                return;
            }
        }
        match addr >> 24 {
            0x02 => {
                let off = (addr & 0x003F_FFFE) as usize;
                Self::write_le16(&mut self.main_ram, off, val);
                self.check_ov9_write(off, 2);
            }
            0x03 => self.write_wram16(is_arm9, addr, val),
            0x04 => self.write_io16(is_arm9, addr, val),
            0x05 => Self::write_le16(&mut self.palette[..], (addr & 0x7FE) as usize, val),
            0x06 => {
                self.write_vram8(is_arm9, addr, val as u8);
                self.write_vram8(is_arm9, addr.wrapping_add(1), (val >> 8) as u8);
            }
            0x07 => Self::write_le16(&mut self.oam[..], (addr & 0x7FE) as usize, val),
            _ => {}
        }
    }

    pub fn write32(&mut self, is_arm9: bool, addr: u32, val: u32) {
        let addr = addr & !3;
        if is_arm9 {
            if self.itcm_enabled && addr < self.itcm_size {
                Self::write_le32(&mut self.itcm, (addr & 0x7FFC) as usize, val);
                return;
            }
            if self.dtcm_enabled && addr >= self.dtcm_base && addr < self.dtcm_base.wrapping_add(self.dtcm_size) {
                Self::write_le32(&mut self.dtcm, ((addr - self.dtcm_base) & 0x3FFC) as usize, val);
                return;
            }
        }
        match addr >> 24 {
            0x02 => {
                let off = (addr & 0x003F_FFFC) as usize;
                Self::write_le32(&mut self.main_ram, off, val);
                self.check_ov9_write(off, 4);
            }
            0x03 => self.write_wram32(is_arm9, addr, val),
            0x04 => self.write_io32(is_arm9, addr, val),
            0x05 => Self::write_le32(&mut self.palette[..], (addr & 0x7FC) as usize, val),
            0x06 => {
                let bytes = val.to_le_bytes();
                for (i, &b) in bytes.iter().enumerate() {
                    self.write_vram8(is_arm9, addr.wrapping_add(i as u32), b);
                }
            }
            0x07 => Self::write_le32(&mut self.oam[..], (addr & 0x7FC) as usize, val),
            _ => {}
        }
    }

    // ---- WRAM ----

    fn read_wram8(&self, is_arm9: bool, addr: u32) -> u8 {
        if is_arm9 {
            match self.wramcnt & 3 {
                0 => self.shared_wram[(addr & 0x7FFF) as usize],
                1 => self.shared_wram[(0x4000 + (addr & 0x3FFF)) as usize],
                2 => self.shared_wram[(addr & 0x3FFF) as usize],
                _ => 0,
            }
        } else if addr >= 0x0380_0000 {
            self.arm7_wram[(addr & 0xFFFF) as usize]
        } else {
            match self.wramcnt & 3 {
                0 => self.arm7_wram[(addr & 0xFFFF) as usize],
                1 => self.shared_wram[(addr & 0x3FFF) as usize],
                2 => self.shared_wram[(0x4000 + (addr & 0x3FFF)) as usize],
                3 => self.shared_wram[(addr & 0x7FFF) as usize],
                _ => 0,
            }
        }
    }

    fn write_wram8(&mut self, is_arm9: bool, addr: u32, val: u8) {
        if is_arm9 {
            match self.wramcnt & 3 {
                0 => self.shared_wram[(addr & 0x7FFF) as usize] = val,
                1 => self.shared_wram[(0x4000 + (addr & 0x3FFF)) as usize] = val,
                2 => self.shared_wram[(addr & 0x3FFF) as usize] = val,
                _ => {}
            }
        } else if addr >= 0x0380_0000 {
            self.arm7_wram[(addr & 0xFFFF) as usize] = val;
        } else {
            match self.wramcnt & 3 {
                0 => self.arm7_wram[(addr & 0xFFFF) as usize] = val,
                1 => self.shared_wram[(addr & 0x3FFF) as usize] = val,
                2 => self.shared_wram[(0x4000 + (addr & 0x3FFF)) as usize] = val,
                3 => self.shared_wram[(addr & 0x7FFF) as usize] = val,
                _ => {}
            }
        }
    }

    fn read_wram16(&self, is_arm9: bool, addr: u32) -> u16 {
        if is_arm9 {
            match self.wramcnt & 3 {
                0 => Self::read_le16(&self.shared_wram, (addr & 0x7FFE) as usize),
                1 => Self::read_le16(&self.shared_wram, (0x4000 + (addr & 0x3FFE)) as usize),
                2 => Self::read_le16(&self.shared_wram, (addr & 0x3FFE) as usize),
                _ => 0,
            }
        } else if addr >= 0x0380_0000 {
            Self::read_le16(&self.arm7_wram, (addr & 0xFFFE) as usize)
        } else {
            match self.wramcnt & 3 {
                0 => Self::read_le16(&self.arm7_wram, (addr & 0xFFFE) as usize),
                1 => Self::read_le16(&self.shared_wram, (addr & 0x3FFE) as usize),
                2 => Self::read_le16(&self.shared_wram, (0x4000 + (addr & 0x3FFE)) as usize),
                3 => Self::read_le16(&self.shared_wram, (addr & 0x7FFE) as usize),
                _ => 0,
            }
        }
    }

    fn read_wram32(&self, is_arm9: bool, addr: u32) -> u32 {
        if is_arm9 {
            match self.wramcnt & 3 {
                0 => Self::read_le32(&self.shared_wram, (addr & 0x7FFC) as usize),
                1 => Self::read_le32(&self.shared_wram, (0x4000 + (addr & 0x3FFC)) as usize),
                2 => Self::read_le32(&self.shared_wram, (addr & 0x3FFC) as usize),
                _ => 0,
            }
        } else if addr >= 0x0380_0000 {
            Self::read_le32(&self.arm7_wram, (addr & 0xFFFC) as usize)
        } else {
            match self.wramcnt & 3 {
                0 => Self::read_le32(&self.arm7_wram, (addr & 0xFFFC) as usize),
                1 => Self::read_le32(&self.shared_wram, (addr & 0x3FFC) as usize),
                2 => Self::read_le32(&self.shared_wram, (0x4000 + (addr & 0x3FFC)) as usize),
                3 => Self::read_le32(&self.shared_wram, (addr & 0x7FFC) as usize),
                _ => 0,
            }
        }
    }

    fn write_wram16(&mut self, is_arm9: bool, addr: u32, val: u16) {
        if is_arm9 {
            match self.wramcnt & 3 {
                0 => Self::write_le16(&mut self.shared_wram, (addr & 0x7FFE) as usize, val),
                1 => Self::write_le16(&mut self.shared_wram, (0x4000 + (addr & 0x3FFE)) as usize, val),
                2 => Self::write_le16(&mut self.shared_wram, (addr & 0x3FFE) as usize, val),
                _ => {}
            }
        } else if addr >= 0x0380_0000 {
            Self::write_le16(&mut self.arm7_wram, (addr & 0xFFFE) as usize, val);
        } else {
            match self.wramcnt & 3 {
                0 => Self::write_le16(&mut self.arm7_wram, (addr & 0xFFFE) as usize, val),
                1 => Self::write_le16(&mut self.shared_wram, (addr & 0x3FFE) as usize, val),
                2 => Self::write_le16(&mut self.shared_wram, (0x4000 + (addr & 0x3FFE)) as usize, val),
                3 => Self::write_le16(&mut self.shared_wram, (addr & 0x7FFE) as usize, val),
                _ => {}
            }
        }
    }

    fn write_wram32(&mut self, is_arm9: bool, addr: u32, val: u32) {
        if is_arm9 {
            match self.wramcnt & 3 {
                0 => Self::write_le32(&mut self.shared_wram, (addr & 0x7FFC) as usize, val),
                1 => Self::write_le32(&mut self.shared_wram, (0x4000 + (addr & 0x3FFC)) as usize, val),
                2 => Self::write_le32(&mut self.shared_wram, (addr & 0x3FFC) as usize, val),
                _ => {}
            }
        } else if addr >= 0x0380_0000 {
            Self::write_le32(&mut self.arm7_wram, (addr & 0xFFFC) as usize, val);
        } else {
            match self.wramcnt & 3 {
                0 => Self::write_le32(&mut self.arm7_wram, (addr & 0xFFFC) as usize, val),
                1 => Self::write_le32(&mut self.shared_wram, (addr & 0x3FFC) as usize, val),
                2 => Self::write_le32(&mut self.shared_wram, (0x4000 + (addr & 0x3FFC)) as usize, val),
                3 => Self::write_le32(&mut self.shared_wram, (addr & 0x7FFC) as usize, val),
                _ => {}
            }
        }
    }

    // ---- VRAM ----

    fn read_vram8(&self, is_arm9: bool, addr: u32) -> u8 {
        if !is_arm9 {
            // ARM7 VRAM (banks C & D when MST=2)
            let off = addr & 0x3_FFFF;
            let mut val = 0u8;
            if (self.vramcnt[2] & 0x87) == 0x82 {
                let base = (((self.vramcnt[2] >> 3) & 1) as u32) * 0x20000;
                if off >= base && off < base + 0x20000 {
                    val |= self.vram_c[(off - base) as usize];
                }
            }
            if (self.vramcnt[3] & 0x87) == 0x82 {
                let base = (((self.vramcnt[3] >> 3) & 1) as u32) * 0x20000;
                if off >= base && off < base + 0x20000 {
                    val |= self.vram_d[(off - base) as usize];
                }
            }
            return val;
        }
        let vb = self.vram_banks();
        match (addr >> 20) & 0xF {
            0x0 | 0x1 => vb.read_bg_a(addr & 0x7_FFFF),
            0x2 | 0x3 => vb.read_bg_b(addr & 0x1_FFFF),
            0x4 | 0x5 => vb.read_obj_a(addr & 0x3_FFFF),
            0x6 | 0x7 => vb.read_obj_b(addr & 0x1_FFFF),
            _ => vb.read_lcdc(addr & 0xF_FFFF),
        }
    }

    fn write_vram8(&mut self, is_arm9: bool, addr: u32, val: u8) {
        if !is_arm9 {
            let off = addr & 0x3_FFFF;
            if (self.vramcnt[2] & 0x87) == 0x82 {
                let base = (((self.vramcnt[2] >> 3) & 1) as u32) * 0x20000;
                if off >= base && off < base + 0x20000 {
                    self.vram_c[(off - base) as usize] = val;
                }
            }
            if (self.vramcnt[3] & 0x87) == 0x82 {
                let base = (((self.vramcnt[3] >> 3) & 1) as u32) * 0x20000;
                if off >= base && off < base + 0x20000 {
                    self.vram_d[(off - base) as usize] = val;
                }
            }
            return;
        }
        let region = (addr >> 20) & 0xF;
        match region {
            0x0 | 0x1 => {
                let off = addr & 0x7_FFFF;
                for idx in 0..4 {
                    if (self.vramcnt[idx] & 0x87) == 0x81 {
                        let base = (((self.vramcnt[idx] >> 3) & 3) as u32) * 0x20000;
                        if off >= base && off < base + 0x20000 {
                            let bank = match idx {
                                0 => &mut self.vram_a,
                                1 => &mut self.vram_b,
                                2 => &mut self.vram_c,
                                _ => &mut self.vram_d,
                            };
                            bank[(off - base) as usize] = val;
                        }
                    }
                }
                if (self.vramcnt[4] & 0x87) == 0x81 && off < 0x10000 {
                    self.vram_e[off as usize] = val;
                }
                for idx in 5..7 {
                    if (self.vramcnt[idx] & 0x87) == 0x81 {
                        let ofs = ((self.vramcnt[idx] >> 3) & 3) as u32;
                        let base = (ofs & 1) * 0x4000 + ((ofs >> 1) & 1) * 0x10000;
                        if off >= base && off < base + 0x4000 {
                            let bank = if idx == 5 { &mut self.vram_f } else { &mut self.vram_g };
                            bank[(off - base) as usize] = val;
                        }
                    }
                }
            }
            0x2 | 0x3 => {
                let off = addr & 0x1_FFFF;
                if (self.vramcnt[2] & 0x87) == 0x84 {
                    self.vram_c[off as usize] = val;
                }
                if (self.vramcnt[7] & 0x87) == 0x81 && off < 0x8000 {
                    self.vram_h[off as usize] = val;
                }
                if (self.vramcnt[8] & 0x87) == 0x81 && off >= 0x8000 && off < 0xC000 {
                    self.vram_i[(off - 0x8000) as usize] = val;
                }
            }
            0x4 | 0x5 => {
                let off = addr & 0x3_FFFF;
                for idx in 0..2 {
                    if (self.vramcnt[idx] & 0x87) == 0x82 {
                        let base = (((self.vramcnt[idx] >> 3) & 1) as u32) * 0x20000;
                        if off >= base && off < base + 0x20000 {
                            let bank = if idx == 0 { &mut self.vram_a } else { &mut self.vram_b };
                            bank[(off - base) as usize] = val;
                        }
                    }
                }
                if (self.vramcnt[4] & 0x87) == 0x82 && off < 0x10000 {
                    self.vram_e[off as usize] = val;
                }
                for idx in 5..7 {
                    if (self.vramcnt[idx] & 0x87) == 0x82 {
                        let ofs = ((self.vramcnt[idx] >> 3) & 3) as u32;
                        let base = (ofs & 1) * 0x4000 + ((ofs >> 1) & 1) * 0x10000;
                        if off >= base && off < base + 0x4000 {
                            let bank = if idx == 5 { &mut self.vram_f } else { &mut self.vram_g };
                            bank[(off - base) as usize] = val;
                        }
                    }
                }
            }
            0x6 | 0x7 => {
                let off = addr & 0x1_FFFF;
                if (self.vramcnt[3] & 0x87) == 0x84 {
                    self.vram_d[off as usize] = val;
                }
                if (self.vramcnt[8] & 0x87) == 0x82 && off < 0x4000 {
                    self.vram_i[off as usize] = val;
                }
            }
            _ => {
                let off = addr & 0xF_FFFF;
                match off {
                    0x00000..=0x1FFFF if (self.vramcnt[0] & 0x87) == 0x80 => self.vram_a[off as usize] = val,
                    0x20000..=0x3FFFF if (self.vramcnt[1] & 0x87) == 0x80 => self.vram_b[(off - 0x20000) as usize] = val,
                    0x40000..=0x5FFFF if (self.vramcnt[2] & 0x87) == 0x80 => self.vram_c[(off - 0x40000) as usize] = val,
                    0x60000..=0x7FFFF if (self.vramcnt[3] & 0x87) == 0x80 => self.vram_d[(off - 0x60000) as usize] = val,
                    0x80000..=0x8FFFF if (self.vramcnt[4] & 0x87) == 0x80 => self.vram_e[(off - 0x80000) as usize] = val,
                    0x90000..=0x93FFF if (self.vramcnt[5] & 0x87) == 0x80 => self.vram_f[(off - 0x90000) as usize] = val,
                    0x94000..=0x97FFF if (self.vramcnt[6] & 0x87) == 0x80 => self.vram_g[(off - 0x94000) as usize] = val,
                    0x98000..=0x9FFFF if (self.vramcnt[7] & 0x87) == 0x80 => self.vram_h[(off - 0x98000) as usize] = val,
                    0xA0000..=0xA3FFF if (self.vramcnt[8] & 0x87) == 0x80 => self.vram_i[(off - 0xA0000) as usize] = val,
                    _ => {}
                }
            }
        }
    }

    // ---- IO Dispatch ----

    fn read_io8(&mut self, is_arm9: bool, addr: u32) -> u8 {
        match addr {
            0x0400_0138 if !is_arm9 => self.rtc.read(),
            0x0400_01A2 => self.card.read_auxspidata(),
            0x0400_01A8..=0x0400_01AF => self.card.read_cmd_byte((addr - 0x0400_01A8) as usize),
            0x0400_01C2 if !is_arm9 => self.spi.read_data(),
            0x0400_0240..=0x0400_0246 if is_arm9 => self.vramcnt[(addr - 0x0400_0240) as usize],
            0x0400_0247 if is_arm9 => self.wramcnt,
            0x0400_0248 if is_arm9 => self.vramcnt[7],
            0x0400_0249 if is_arm9 => self.vramcnt[8],
            0x0400_0241 if !is_arm9 => self.wramcnt,
            0x0400_0300 => if is_arm9 { self.postflg9 } else { self.postflg7 },
            _ => {
                let w = self.read_io32(is_arm9, addr & !3);
                ((w >> ((addr & 3) * 8)) & 0xFF) as u8
            }
        }
    }

    fn read_io16(&mut self, is_arm9: bool, addr: u32) -> u16 {
        match addr {
            0x0400_0004 => if is_arm9 { self.dispstat9 } else { self.dispstat7 },
            0x0400_0006 => self.vcount,
            0x0400_0100 => self.timer_ref(is_arm9).read_counter(0),
            0x0400_0102 => self.timer_ref(is_arm9).read_cnt(0),
            0x0400_0104 => self.timer_ref(is_arm9).read_counter(1),
            0x0400_0106 => self.timer_ref(is_arm9).read_cnt(1),
            0x0400_0108 => self.timer_ref(is_arm9).read_counter(2),
            0x0400_010A => self.timer_ref(is_arm9).read_cnt(2),
            0x0400_010C => self.timer_ref(is_arm9).read_counter(3),
            0x0400_010E => self.timer_ref(is_arm9).read_cnt(3),
            0x0400_0130 => self.keyinput,
            0x0400_0132 => self.keycnt,
            0x0400_0136 if !is_arm9 => self.extkeyin,
            0x0400_0180 => self.ipc.read_sync(is_arm9),
            0x0400_0184 => self.ipc.read_fifocnt(is_arm9),
            0x0400_01A0 => self.card.read_auxspicnt(),
            0x0400_01A2 => self.card.read_auxspidata() as u16,
            0x0400_01C0 if !is_arm9 => self.spi.read_cnt(),
            0x0400_01C2 if !is_arm9 => self.spi.read_data() as u16,
            0x0400_0204 => self.exmemcnt,
            0x0400_0304 => if is_arm9 { self.powcnt1 } else { self.powcnt2 },
            _ => {
                let w = self.read_io32(is_arm9, addr & !3);
                ((w >> ((addr & 2) * 8)) & 0xFFFF) as u16
            }
        }
    }

    fn read_io32(&mut self, is_arm9: bool, addr: u32) -> u32 {
        if addr == 0x0410_0000 {
            let (val, fire_remote) = self.ipc.recv(is_arm9);
            if fire_remote {
                self.request_irq(!is_arm9, 17);
            }
            return val;
        }
        if addr == 0x0410_0010 {
            let (val, irq) = self.card.read_data();
            if irq {
                let card_arm7 = (self.exmemcnt & (1 << 11)) != 0;
                self.request_irq(!card_arm7, 19);
            }
            return val;
        }
        if is_arm9 {
            if addr >= 0x0400_0000 && addr < 0x0400_0070 {
                if addr == 0x0400_0004 {
                    return (self.dispstat9 as u32) | ((self.vcount as u32) << 16);
                }
                if addr == 0x0400_0060 {
                    return self.gx.read_io(0x060);
                }
                return self.ppu.read_io(0, addr - 0x0400_0000);
            }
            if addr >= 0x0400_1000 && addr < 0x0400_1070 {
                return self.ppu.read_io(1, addr - 0x0400_1000);
            }
            if addr >= 0x0400_0320 && addr < 0x0400_06C0 {
                return self.gx.read_io(addr - 0x0400_0000);
            }
            if addr >= 0x0400_0280 && addr < 0x0400_02C0 {
                return self.math.read32(addr);
            }
        } else if addr >= 0x0400_0400 && addr < 0x0400_0520 {
            return self.spu.read_io(addr - 0x0400_0000);
        }

        match addr {
            0x0400_0004 => (if is_arm9 { self.dispstat9 } else { self.dispstat7 } as u32) | ((self.vcount as u32) << 16),
            0x0400_00B0..=0x0400_00EC => {
                if is_arm9 {
                    self.dma9.read32(addr - 0x0400_0000)
                } else {
                    self.dma7.read32(addr - 0x0400_0000)
                }
            }
            0x0400_0100 | 0x0400_0104 | 0x0400_0108 | 0x0400_010C => {
                let idx = ((addr - 0x0400_0100) / 4) as usize;
                let t = self.timer_ref(is_arm9);
                (t.read_counter(idx) as u32) | ((t.read_cnt(idx) as u32) << 16)
            }
            0x0400_0130 => (self.keyinput as u32) | ((self.keycnt as u32) << 16),
            0x0400_0180 => self.ipc.read_sync(is_arm9) as u32,
            0x0400_0184 => self.ipc.read_fifocnt(is_arm9) as u32,
            0x0400_01A0 => (self.card.read_auxspicnt() as u32) | ((self.card.read_auxspidata() as u32) << 16),
            0x0400_01A4 => self.card.read_romctrl(),
            0x0400_01A8 => u32::from_le_bytes(self.card.cmd[0..4].try_into().unwrap()),
            0x0400_01AC => u32::from_le_bytes(self.card.cmd[4..8].try_into().unwrap()),
            0x0400_0208 => if is_arm9 { self.ime9 } else { self.ime7 },
            0x0400_0210 => if is_arm9 { self.ie9 } else { self.ie7 },
            0x0400_0214 => if is_arm9 { self.if9 } else { self.if7 },
            0x0400_0304 => if is_arm9 { self.powcnt1 as u32 } else { self.powcnt2 as u32 },
            _ => 0,
        }
    }

    fn write_io8(&mut self, is_arm9: bool, addr: u32, val: u8) {
        match addr {
            0x0400_0138 if !is_arm9 => self.rtc.write(val),
            0x0400_01A2 => self.card.write_auxspidata(val),
            0x0400_01A8..=0x0400_01AF => self.card.write_cmd_byte((addr - 0x0400_01A8) as usize, val),
            0x0400_01C2 if !is_arm9 => {
                if self.spi.write_data(val) {
                    self.request_irq(false, 23);
                }
            }
            0x0400_0240..=0x0400_0246 if is_arm9 => self.vramcnt[(addr - 0x0400_0240) as usize] = val,
            0x0400_0247 if is_arm9 => self.wramcnt = val & 3,
            0x0400_0248 if is_arm9 => self.vramcnt[7] = val,
            0x0400_0249 if is_arm9 => self.vramcnt[8] = val,
            0x0400_0300 => {
                if is_arm9 {
                    self.postflg9 = val;
                } else {
                    self.postflg7 = val;
                }
            }
            _ => {
                let shift = (addr & 3) * 8;
                let mask = 0xFFu32 << shift;
                self.write_io32_masked(is_arm9, addr & !3, (val as u32) << shift, mask);
            }
        }
    }

    fn write_io16(&mut self, is_arm9: bool, addr: u32, val: u16) {
        match addr {
            0x0400_0004 => {
                if is_arm9 {
                    self.dispstat9 = (self.dispstat9 & 0x0007) | (val & 0xFFB8);
                } else {
                    self.dispstat7 = (self.dispstat7 & 0x0007) | (val & 0xFFB8);
                }
            }
            0x0400_0100 => self.timer_mut(is_arm9).write_reload(0, val),
            0x0400_0102 => self.timer_mut(is_arm9).write_cnt(0, val),
            0x0400_0104 => self.timer_mut(is_arm9).write_reload(1, val),
            0x0400_0106 => self.timer_mut(is_arm9).write_cnt(1, val),
            0x0400_0108 => self.timer_mut(is_arm9).write_reload(2, val),
            0x0400_010A => self.timer_mut(is_arm9).write_cnt(2, val),
            0x0400_010C => self.timer_mut(is_arm9).write_reload(3, val),
            0x0400_010E => self.timer_mut(is_arm9).write_cnt(3, val),
            0x0400_0132 => {
                self.keycnt = val;
                self.check_key_irq();
            }
            0x0400_0180 => {
                if self.ipc.write_sync(is_arm9, val) {
                    self.request_irq(!is_arm9, 16);
                }
            }
            0x0400_0184 => {
                let (fire_send, fire_recv) = self.ipc.write_fifocnt(is_arm9, val);
                if fire_send {
                    self.request_irq(is_arm9, 17);
                }
                if fire_recv {
                    self.request_irq(is_arm9, 18);
                }
            }
            0x0400_01A0 => self.card.write_auxspicnt(val),
            0x0400_01A2 => self.card.write_auxspidata(val as u8),
            0x0400_01C0 if !is_arm9 => self.spi.write_cnt(val),
            0x0400_01C2 if !is_arm9 => {
                if self.spi.write_data(val as u8) {
                    self.request_irq(false, 23);
                }
            }
            0x0400_0204 if is_arm9 => self.exmemcnt = val,
            0x0400_0304 => {
                if is_arm9 {
                    self.powcnt1 = val;
                    self.ppu.powcnt1 = val;
                } else {
                    self.powcnt2 = val;
                }
            }
            _ => {
                let shift = (addr & 2) * 8;
                let mask = 0xFFFFu32 << shift;
                self.write_io32_masked(is_arm9, addr & !3, (val as u32) << shift, mask);
            }
        }
    }

    fn write_io32(&mut self, is_arm9: bool, addr: u32, val: u32) {
        self.write_io32_masked(is_arm9, addr, val, 0xFFFF_FFFF);
    }

    fn write_io32_masked(&mut self, is_arm9: bool, addr: u32, val: u32, mask: u32) {
        if addr == 0x0400_0188 {
            if crate::trace_enabled() {
                eprintln!("[PXI {}->{}] 0x{:08X}", if is_arm9 { "A9" } else { "A7" }, if is_arm9 { "A7" } else { "A9" }, val);
            }
            if self.ipc.send(is_arm9, val) {
                self.request_irq(!is_arm9, 18);
            }
            return;
        }
        if is_arm9 {
            if addr >= 0x0400_0000 && addr < 0x0400_0070 {
                if addr == 0x0400_0004 {
                    if (mask & 0xFFFF) != 0 {
                        self.dispstat9 = (self.dispstat9 & 0x0007) | ((val as u16) & 0xFFB8);
                    }
                    return;
                }
                if addr == 0x0400_0060 {
                    self.gx.write_io(0x060, val, mask);
                    return;
                }
                if addr == 0x0400_0068 {
                    self.ppu.push_mmem_fifo(val);
                    return;
                }
                self.ppu.write_io(0, addr - 0x0400_0000, val, mask);
                return;
            }
            if addr >= 0x0400_1000 && addr < 0x0400_1070 {
                self.ppu.write_io(1, addr - 0x0400_1000, val, mask);
                return;
            }
            if addr >= 0x0400_0320 && addr < 0x0400_06C0 {
                self.gx.write_io(addr - 0x0400_0000, val, mask);
                if self.gx.fifo_irq_requested() {
                    self.request_irq(true, 21);
                }
                return;
            }
            if addr >= 0x0400_0280 && addr < 0x0400_02C0 {
                self.math.write32(addr, val);
                return;
            }
        } else if addr >= 0x0400_0400 && addr < 0x0400_0520 {
            self.spu.write_io(addr - 0x0400_0000, val, mask);
            return;
        }

        match addr {
            0x0400_00B0..=0x0400_00EC => {
                let imm = if is_arm9 {
                    self.dma9.write32(true, addr - 0x0400_0000, val)
                } else {
                    self.dma7.write32(false, addr - 0x0400_0000, val)
                };
                if let Some(ch) = imm {
                    self.run_dma_channel(is_arm9, ch);
                } else {
                    if is_arm9 {
                        self.trigger_dma(true, DmaTrigger::GxFifo);
                    }
                    let card_arm7 = (self.exmemcnt & (1 << 11)) != 0;
                    if self.card.transfer_active && (is_arm9 == !card_arm7) {
                        while self.card.transfer_active {
                            let prev_pos = self.card.data_pos;
                            self.trigger_dma(is_arm9, DmaTrigger::Gamecard);
                            if self.card.data_pos == prev_pos {
                                break;
                            }
                        }
                    }
                }
            }
            0x0400_0100 | 0x0400_0104 | 0x0400_0108 | 0x0400_010C => {
                let idx = ((addr - 0x0400_0100) / 4) as usize;
                if (mask & 0xFFFF) != 0 {
                    self.timer_mut(is_arm9).write_reload(idx, val as u16);
                }
                if (mask & 0xFFFF_0000) != 0 {
                    self.timer_mut(is_arm9).write_cnt(idx, (val >> 16) as u16);
                }
            }
            0x0400_0130 => {
                if (mask & 0xFFFF_0000) != 0 {
                    let hi_mask = (mask >> 16) as u16;
                    self.keycnt = (self.keycnt & !hi_mask) | (((val >> 16) as u16) & hi_mask);
                    self.check_key_irq();
                }
            }
            0x0400_01A0 => {
                if (mask & 0xFFFF) != 0 {
                    self.card.write_auxspicnt(val as u16);
                }
                if (mask & 0x00FF_0000) != 0 {
                    self.card.write_auxspidata((val >> 16) as u8);
                }
            }
            0x0400_01A4 => {
                if crate::trace_enabled() && (val & 0x8000_0000) != 0 {
                    eprintln!("[CARD] romctrl=0x{:08X} cmd={:02X?}", val, self.card.cmd);
                }
                let (dma_ready, irq) = self.card.write_romctrl(val);
                if dma_ready {
                    let card_arm7 = (self.exmemcnt & (1 << 11)) != 0;
                    while self.card.transfer_active {
                        let prev_pos = self.card.data_pos;
                        self.trigger_dma(!card_arm7, DmaTrigger::Gamecard);
                        if self.card.data_pos == prev_pos {
                            break;
                        }
                    }
                }
                if irq {
                    let card_arm7 = (self.exmemcnt & (1 << 11)) != 0;
                    self.request_irq(!card_arm7, 19);
                }
            }
            0x0400_01A8 => {
                let b = val.to_le_bytes();
                for i in 0..4 {
                    self.card.write_cmd_byte(i, b[i]);
                }
            }
            0x0400_01AC => {
                let b = val.to_le_bytes();
                for i in 0..4 {
                    self.card.write_cmd_byte(4 + i, b[i]);
                }
            }
            0x0400_0208 => {
                if is_arm9 {
                    self.ime9 = val & 1;
                } else {
                    self.ime7 = val & 1;
                }
            }
            0x0400_0210 => {
                if is_arm9 {
                    self.ie9 = (self.ie9 & !mask) | (val & mask);
                } else {
                    self.ie7 = (self.ie7 & !mask) | (val & mask);
                }
            }
            0x0400_0214 => {
                // Write 1 to acknowledge (clear) IF bits
                if is_arm9 {
                    self.if9 &= !(val & mask);
                } else {
                    self.if7 &= !(val & mask);
                }
            }
            0x0400_0240 if is_arm9 => {
                for i in 0..4 {
                    if (mask & (0xFF << (i * 8))) != 0 {
                        self.vramcnt[i] = ((val >> (i * 8)) & 0xFF) as u8;
                    }
                }
            }
            0x0400_0244 if is_arm9 => {
                for i in 0..3 {
                    if (mask & (0xFF << (i * 8))) != 0 {
                        self.vramcnt[4 + i] = ((val >> (i * 8)) & 0xFF) as u8;
                    }
                }
                if (mask & 0xFF00_0000) != 0 {
                    self.wramcnt = ((val >> 24) & 3) as u8;
                }
            }
            0x0400_0248 if is_arm9 => {
                if (mask & 0xFF) != 0 {
                    self.vramcnt[7] = val as u8;
                }
                if (mask & 0xFF00) != 0 {
                    self.vramcnt[8] = (val >> 8) as u8;
                }
            }
            _ => {}
        }
    }

    fn timer_ref(&self, is_arm9: bool) -> &Timers {
        if is_arm9 { &self.timer9 } else { &self.timer7 }
    }

    fn timer_mut(&mut self, is_arm9: bool) -> &mut Timers {
        if is_arm9 { &mut self.timer9 } else { &mut self.timer7 }
    }

    // ---- DMA Execution ----

    pub fn trigger_dma(&mut self, is_arm9: bool, trigger: DmaTrigger) {
        for ch_idx in 0..4 {
            let ch = if is_arm9 {
                self.dma9.ch[ch_idx]
            } else {
                self.dma7.ch[ch_idx]
            };
            if ch.enabled() && ch.timing(is_arm9) == trigger {
                self.run_dma_channel(is_arm9, ch_idx);
            }
        }
    }

    pub fn run_dma_channel(&mut self, is_arm9: bool, ch_idx: usize) {
        let mut ch = if is_arm9 {
            self.dma9.ch[ch_idx]
        } else {
            self.dma7.ch[ch_idx]
        };
        let word32 = ch.word_32();
        let step = if word32 { 4u32 } else { 2u32 };
        let src_ctrl = ch.src_ctrl();
        let dst_ctrl = ch.dst_ctrl();
        let len = ch.internal_len;

        for _ in 0..len {
            if word32 {
                let v = self.read32(is_arm9, ch.internal_sad);
                self.write32(is_arm9, ch.internal_dad, v);
            } else {
                let v = self.read16(is_arm9, ch.internal_sad);
                self.write16(is_arm9, ch.internal_dad, v);
            }
            match src_ctrl {
                0 => ch.internal_sad = ch.internal_sad.wrapping_add(step),
                1 => ch.internal_sad = ch.internal_sad.wrapping_sub(step),
                _ => {}
            }
            match dst_ctrl {
                0 | 3 => ch.internal_dad = ch.internal_dad.wrapping_add(step),
                1 => ch.internal_dad = ch.internal_dad.wrapping_sub(step),
                _ => {}
            }
        }

        let irq = ch.irq_enabled();
        if ch.repeat() && ch.timing(is_arm9) != DmaTrigger::Immediate {
            ch.internal_len = ch.reload_len(is_arm9);
            if dst_ctrl == 3 {
                ch.internal_dad = ch.dad;
            }
        } else {
            ch.cnt &= !(1 << 31);
        }

        if is_arm9 {
            self.dma9.ch[ch_idx] = ch;
        } else {
            self.dma7.ch[ch_idx] = ch;
        }

        if irq {
            self.request_irq(is_arm9, 8 + ch_idx as u32);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn test_ov9_signature_survives_ov0_stage2_decryption() {
        let rom_path = Path::new("../../Shin Megami Tensei - Strange Journey (USA).nds");
        if !rom_path.exists() {
            return;
        }
        let rom = NdsRom::from_file(rom_path).expect("ROM should parse cleanly");
        let mut bus = Bus::new(&rom, None);
        let ov0 = &rom.arm9_overlays[0];
        let ov1 = &rom.arm9_overlays[1];

        // Load OV9[0] into Main RAM
        for (i, &b) in ov0.data.iter().enumerate() {
            bus.write8(true, ov0.ram_addr + i as u32, b);
        }
        assert_eq!(bus.active_ov9, Some(0));

        // Simulate Stage-2 decryption overwriting 0x02176EA0 with OV9[1]'s first 4 bytes (0xE92D4FF8)
        let first_ov1 = u32::from_le_bytes(ov1.data[0..4].try_into().unwrap());
        bus.write32(true, ov0.ram_addr, first_ov1);
        assert_eq!(
            bus.active_ov9,
            Some(0),
            "Decrypting OV9[0] header word must not falsely switch active_ov9 to OV9[1]"
        );

        // Loading full OV9[1] image must switch active_ov9 to Some(1)
        for (i, &b) in ov1.data.iter().enumerate() {
            bus.write8(true, ov1.ram_addr + i as u32, b);
        }
        assert_eq!(bus.active_ov9, Some(1));
    }
}
