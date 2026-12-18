#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DmaTrigger {
    Immediate,
    VBlank,
    HBlank,
    StartOfDisplay,
    MainMemDisplay,
    Gamecard,
    GxFifo,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct DmaChannel {
    pub sad: u32,
    pub dad: u32,
    pub cnt: u32,
    pub internal_sad: u32,
    pub internal_dad: u32,
    pub internal_len: u32,
}

impl DmaChannel {
    #[inline]
    pub fn enabled(&self) -> bool {
        (self.cnt & (1 << 31)) != 0
    }

    #[inline]
    pub fn irq_enabled(&self) -> bool {
        (self.cnt & (1 << 30)) != 0
    }

    #[inline]
    pub fn repeat(&self) -> bool {
        (self.cnt & (1 << 25)) != 0
    }

    #[inline]
    pub fn word_32(&self) -> bool {
        (self.cnt & (1 << 26)) != 0
    }

    #[inline]
    pub fn dst_ctrl(&self) -> u32 {
        (self.cnt >> 21) & 3
    }

    #[inline]
    pub fn src_ctrl(&self) -> u32 {
        (self.cnt >> 23) & 3
    }

    pub fn timing(&self, is_arm9: bool) -> DmaTrigger {
        if is_arm9 {
            match (self.cnt >> 27) & 7 {
                0 => DmaTrigger::Immediate,
                1 => DmaTrigger::VBlank,
                2 => DmaTrigger::HBlank,
                3 => DmaTrigger::StartOfDisplay,
                4 => DmaTrigger::MainMemDisplay,
                5 => DmaTrigger::Gamecard,
                7 => DmaTrigger::GxFifo,
                _ => DmaTrigger::Immediate,
            }
        } else {
            match (self.cnt >> 28) & 3 {
                0 => DmaTrigger::Immediate,
                1 => DmaTrigger::VBlank,
                2 => DmaTrigger::Gamecard,
                _ => DmaTrigger::Immediate,
            }
        }
    }

    pub fn reload_len(&self, is_arm9: bool) -> u32 {
        if is_arm9 {
            let v = self.cnt & 0x001F_FFFF;
            if v == 0 { 0x0020_0000 } else { v }
        } else {
            let v = self.cnt & 0xFFFF;
            if v == 0 { 0x10000 } else { v }
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct DmaController {
    pub ch: [DmaChannel; 4],
    pub fill: [u32; 4], // ARM9 only (0x040000E0..0x040000EF)
}

impl DmaController {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn read32(&self, offset: u32) -> u32 {
        if offset >= 0xE0 && offset < 0xF0 {
            let idx = ((offset - 0xE0) / 4) as usize;
            return self.fill[idx];
        }
        if offset >= 0xB0 && offset < 0xE0 {
            let ch_idx = ((offset - 0xB0) / 12) as usize;
            let reg = (offset - 0xB0) % 12;
            return match reg {
                0 => self.ch[ch_idx].sad,
                4 => self.ch[ch_idx].dad,
                8 => self.ch[ch_idx].cnt,
                _ => 0,
            };
        }
        0
    }

    /// Writes a 32-bit DMA register. Returns `Some(ch_idx)` if an Immediate DMA should run now.
    pub fn write32(&mut self, is_arm9: bool, offset: u32, val: u32) -> Option<usize> {
        if offset >= 0xE0 && offset < 0xF0 {
            let idx = ((offset - 0xE0) / 4) as usize;
            self.fill[idx] = val;
            return None;
        }
        if offset >= 0xB0 && offset < 0xE0 {
            let ch_idx = ((offset - 0xB0) / 12) as usize;
            let reg = (offset - 0xB0) % 12;
            match reg {
                0 => self.ch[ch_idx].sad = val,
                4 => self.ch[ch_idx].dad = val,
                8 => {
                    let was_en = self.ch[ch_idx].enabled();
                    self.ch[ch_idx].cnt = val;
                    let now_en = self.ch[ch_idx].enabled();
                    if !was_en && now_en {
                        self.ch[ch_idx].internal_sad = self.ch[ch_idx].sad;
                        self.ch[ch_idx].internal_dad = self.ch[ch_idx].dad;
                        self.ch[ch_idx].internal_len = self.ch[ch_idx].reload_len(is_arm9);
                        if self.ch[ch_idx].timing(is_arm9) == DmaTrigger::Immediate {
                            return Some(ch_idx);
                        }
                    }
                }
                _ => {}
            }
        }
        None
    }
}
