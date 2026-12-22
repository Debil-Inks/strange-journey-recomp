//! Nintendo DS 16-channel Sound Processing Unit (SPU)
//!
//! Supports PCM8, PCM16, IMA-ADPCM, PSG square wave (ch 8..13), and LFSR Noise (ch 14..15),
//! with volume, shift, panning, one-shot/loop repeat modes, SOUNDCNT, and SOUNDBIAS.

const IMA_INDEX_TABLE: [i32; 8] = [-1, -1, -1, -1, 2, 4, 6, 8];

const IMA_STEP_TABLE: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];

const PSG_DUTY: [[i16; 8]; 8] = [
    [-32767, -32767, -32767, -32767, -32767, -32767, -32767, 32767],
    [-32767, -32767, -32767, -32767, -32767, -32767, 32767, 32767],
    [-32767, -32767, -32767, -32767, -32767, 32767, 32767, 32767],
    [-32767, -32767, -32767, -32767, 32767, 32767, 32767, 32767],
    [-32767, -32767, -32767, 32767, 32767, 32767, 32767, 32767],
    [-32767, -32767, 32767, 32767, 32767, 32767, 32767, 32767],
    [-32767, 32767, 32767, 32767, 32767, 32767, 32767, 32767],
    [-32767, -32767, -32767, -32767, -32767, -32767, -32767, -32767],
];

/// NDS SPU sample rate is 32768 Hz (ARM7 clock 33.513982 MHz / 1024).
/// Timer ticks at 16.756991 MHz (half ARM7 clock), so 512 timer ticks per 32768 Hz output sample.
const TIMER_TICKS_PER_SAMPLE: u32 = 512;

#[derive(Clone, Debug, Default)]
pub(crate) struct Channel {
    pub(crate) cnt: u32,
    pub(crate) sad: u32,
    pub(crate) tmr: u16,
    pub(crate) pnt: u16,
    pub(crate) len: u32,

    // Runtime state
    pub(crate) active: bool,
    pub(crate) timer_acc: u32,
    pub(crate) pos_bytes: u32,
    pub(crate) adpcm_nibble: u8,
    pub(crate) adpcm_val: i32,
    pub(crate) adpcm_idx: i32,
    pub(crate) adpcm_loop_val: i32,
    pub(crate) adpcm_loop_idx: i32,
    pub(crate) adpcm_header_read: bool,
    pub(crate) psg_phase: u8,
    pub(crate) lfsr: u16,
    pub(crate) prev_sample: i16,
    pub(crate) current_sample: i16,
}

impl Channel {
    fn new() -> Self {
        Self {
            lfsr: 0x7FFF,
            ..Self::default()
        }
    }

    #[inline]
    fn volume(&self) -> i32 {
        let v = (self.cnt & 0x7F) as i32;
        if v == 127 {
            128
        } else {
            v
        }
    }

    #[inline]
    fn vol_shift(&self) -> u32 {
        match (self.cnt >> 8) & 3 {
            0 => 0,
            1 => 1,
            2 => 2,
            _ => 4,
        }
    }

    #[inline]
    fn pan(&self) -> i32 {
        let p = ((self.cnt >> 16) & 0x7F) as i32;
        if p == 127 {
            128
        } else {
            p
        }
    }

    #[inline]
    fn wave_duty(&self) -> usize {
        ((self.cnt >> 24) & 7) as usize
    }

    #[inline]
    fn repeat_mode(&self) -> u32 {
        (self.cnt >> 27) & 3
    }

    #[inline]
    fn format(&self) -> u32 {
        (self.cnt >> 29) & 3
    }

    #[inline]
    fn enabled(&self) -> bool {
        (self.cnt & (1 << 31)) != 0
    }

    fn start(&mut self) {
        self.active = true;
        self.timer_acc = 0;
        self.pos_bytes = 0;
        self.adpcm_nibble = 0;
        self.adpcm_val = 0;
        self.adpcm_idx = 0;
        self.adpcm_loop_val = 0;
        self.adpcm_loop_idx = 0;
        self.adpcm_header_read = false;
        self.psg_phase = 0;
        self.lfsr = 0x7FFF;
        self.prev_sample = 0;
        self.current_sample = 0;
    }

    fn step_sample<F: Fn(u32) -> u8>(&mut self, ch_idx: usize, read_mem: &F) {
        self.prev_sample = self.current_sample;
        let fmt = self.format();
        let loop_start = (self.pnt as u32) * 4;
        let total_bytes = loop_start.saturating_add((self.len & 0x3FFFFF) * 4);

        match fmt {
            0 => {
                // PCM8
                if total_bytes == 0 {
                    self.active = false;
                    self.cnt &= !(1 << 31);
                    return;
                }
                let addr = (self.sad & 0x07FF_FFFC).wrapping_add(self.pos_bytes);
                let b = read_mem(addr) as i8;
                self.current_sample = (b as i16) << 8;
                self.pos_bytes += 1;
                if self.pos_bytes >= total_bytes {
                    self.handle_end(loop_start);
                }
            }
            1 => {
                // PCM16
                if total_bytes < 2 {
                    self.active = false;
                    self.cnt &= !(1 << 31);
                    return;
                }
                let addr = (self.sad & 0x07FF_FFFC).wrapping_add(self.pos_bytes);
                let lo = read_mem(addr) as u16;
                let hi = read_mem(addr.wrapping_add(1)) as u16;
                self.current_sample = (lo | (hi << 8)) as i16;
                self.pos_bytes += 2;
                if self.pos_bytes >= total_bytes {
                    self.handle_end(loop_start);
                }
            }
            2 => {
                // IMA-ADPCM
                if total_bytes < 4 {
                    self.active = false;
                    self.cnt &= !(1 << 31);
                    return;
                }
                let base = self.sad & 0x07FF_FFFC;
                if !self.adpcm_header_read {
                    let b0 = read_mem(base) as u16;
                    let b1 = read_mem(base + 1) as u16;
                    let b2 = read_mem(base + 2) as u8;
                    self.adpcm_val = (b0 | (b1 << 8)) as i16 as i32;
                    self.adpcm_idx = (b2 as i32 & 0x7F).clamp(0, 88);
                    self.adpcm_loop_val = self.adpcm_val;
                    self.adpcm_loop_idx = self.adpcm_idx;
                    self.pos_bytes = 4;
                    self.adpcm_nibble = 0;
                    self.adpcm_header_read = true;
                }
                if self.pos_bytes == loop_start && self.adpcm_nibble == 0 {
                    self.adpcm_loop_val = self.adpcm_val;
                    self.adpcm_loop_idx = self.adpcm_idx;
                }
                let byte = read_mem(base.wrapping_add(self.pos_bytes));
                let nibble = if self.adpcm_nibble == 0 {
                    byte & 0x0F
                } else {
                    (byte >> 4) & 0x0F
                };
                let step = IMA_STEP_TABLE[self.adpcm_idx as usize];
                let mut diff = step >> 3;
                if (nibble & 1) != 0 {
                    diff += step >> 2;
                }
                if (nibble & 2) != 0 {
                    diff += step >> 1;
                }
                if (nibble & 4) != 0 {
                    diff += step;
                }
                if (nibble & 8) != 0 {
                    self.adpcm_val = (self.adpcm_val - diff).max(-32767);
                } else {
                    self.adpcm_val = (self.adpcm_val + diff).min(32767);
                }
                self.adpcm_idx = (self.adpcm_idx + IMA_INDEX_TABLE[(nibble & 7) as usize]).clamp(0, 88);
                self.current_sample = self.adpcm_val as i16;

                if self.adpcm_nibble == 0 {
                    self.adpcm_nibble = 1;
                } else {
                    self.adpcm_nibble = 0;
                    self.pos_bytes += 1;
                    if self.pos_bytes >= total_bytes {
                        match self.repeat_mode() {
                            1 => {
                                self.pos_bytes = loop_start.max(4);
                                self.adpcm_val = self.adpcm_loop_val;
                                self.adpcm_idx = self.adpcm_loop_idx;
                            }
                            2 => {
                                self.active = false;
                                self.cnt &= !(1 << 31);
                                if (self.cnt & (1 << 15)) == 0 {
                                    self.current_sample = 0;
                                }
                            }
                            _ => {
                                self.pos_bytes = loop_start.max(4);
                                self.adpcm_val = self.adpcm_loop_val;
                                self.adpcm_idx = self.adpcm_loop_idx;
                            }
                        }
                    }
                }
            }
            _ => {
                // PSG / Noise
                if (8..=13).contains(&ch_idx) {
                    self.current_sample = PSG_DUTY[self.wave_duty()][self.psg_phase as usize];
                    self.psg_phase = (self.psg_phase + 1) & 7;
                } else if ch_idx == 14 || ch_idx == 15 {
                    let carry = (self.lfsr & 1) != 0;
                    self.lfsr >>= 1;
                    if carry {
                        self.lfsr ^= 0x6000;
                        self.current_sample = -32767;
                    } else {
                        self.current_sample = 32767;
                    }
                } else {
                    self.current_sample = 0;
                }
            }
        }
    }

    fn handle_end(&mut self, loop_start: u32) {
        match self.repeat_mode() {
            1 => {
                // Loop indefinitely
                self.pos_bytes = loop_start;
            }
            2 => {
                // One-shot
                self.active = false;
                self.cnt &= !(1 << 31);
                if (self.cnt & (1 << 15)) == 0 {
                    self.current_sample = 0;
                }
            }
            _ => {
                self.pos_bytes = loop_start;
            }
        }
    }
}

pub struct Spu {
    pub(crate) channels: [Channel; 16],
    pub(crate) soundcnt: u16,
    pub(crate) soundbias: u16,
    pub(crate) sndcap0cnt: u8,
    pub(crate) sndcap1cnt: u8,
    pub(crate) sndcap0dad: u32,
    pub(crate) sndcap0len: u16,
    pub(crate) sndcap1dad: u32,
    pub(crate) sndcap1len: u16,
    sample_buf: Vec<i16>,
    pub linear_interp: bool,
    pub total_samples_generated: u64,
    pub non_zero_samples: u64,
    pub peak_sample: i16,
}

impl Default for Spu {
    fn default() -> Self {
        Self::new()
    }
}

impl Spu {
    pub fn new() -> Self {
        Self {
            channels: std::array::from_fn(|_| Channel::new()),
            soundcnt: 0,
            soundbias: 0x200,
            sndcap0cnt: 0,
            sndcap1cnt: 0,
            sndcap0dad: 0,
            sndcap0len: 0,
            sndcap1dad: 0,
            sndcap1len: 0,
            sample_buf: Vec::with_capacity(4096),
            linear_interp: true,
            total_samples_generated: 0,
            non_zero_samples: 0,
            peak_sample: 0,
        }
    }

    pub fn read_io(&self, off: u32) -> u32 {
        match off {
            0x400..=0x4FF => {
                let ch = ((off - 0x400) >> 4) as usize;
                let reg = off & 0xF;
                match reg {
                    0x0 => self.channels[ch].cnt,
                    0x4 => self.channels[ch].sad,
                    0x8 => (self.channels[ch].tmr as u32) | ((self.channels[ch].pnt as u32) << 16),
                    0xC => self.channels[ch].len,
                    _ => 0,
                }
            }
            0x500 => self.soundcnt as u32,
            0x504 => self.soundbias as u32,
            0x508 => (self.sndcap0cnt as u32) | ((self.sndcap1cnt as u32) << 8),
            0x510 => self.sndcap0dad,
            0x514 => self.sndcap0len as u32,
            0x518 => self.sndcap1dad,
            0x51C => self.sndcap1len as u32,
            _ => 0,
        }
    }

    pub fn write_io(&mut self, off: u32, val: u32, mask: u32) {
        match off {
            0x400..=0x4FF => {
                let ch = ((off - 0x400) >> 4) as usize;
                let reg = off & 0xF;
                match reg {
                    0x0 => {
                        let was_enabled = self.channels[ch].enabled();
                        let next = (self.channels[ch].cnt & !mask) | (val & mask);
                        self.channels[ch].cnt = next;
                        let now_enabled = self.channels[ch].enabled();
                        if !was_enabled && now_enabled {
                            self.channels[ch].start();
                        } else if !now_enabled {
                            self.channels[ch].active = false;
                            if (self.channels[ch].cnt & (1 << 15)) == 0 {
                                self.channels[ch].current_sample = 0;
                            }
                        }
                    }
                    0x4 => {
                        self.channels[ch].sad = ((self.channels[ch].sad & !mask) | (val & mask)) & 0x07FF_FFFC;
                    }
                    0x8 => {
                        let cur = (self.channels[ch].tmr as u32) | ((self.channels[ch].pnt as u32) << 16);
                        let next = (cur & !mask) | (val & mask);
                        self.channels[ch].tmr = next as u16;
                        self.channels[ch].pnt = (next >> 16) as u16;
                    }
                    0xC => {
                        self.channels[ch].len = ((self.channels[ch].len & !mask) | (val & mask)) & 0x003F_FFFF;
                    }
                    _ => {}
                }
            }
            0x500 => {
                let next = ((self.soundcnt as u32) & !mask) | (val & mask);
                self.soundcnt = (next as u16) & 0xBF7F;
            }
            0x504 => {
                let next = ((self.soundbias as u32) & !mask) | (val & mask);
                self.soundbias = (next as u16) & 0x03FF;
            }
            0x508 => {
                let cur = (self.sndcap0cnt as u32) | ((self.sndcap1cnt as u32) << 8);
                let next = (cur & !mask) | (val & mask);
                self.sndcap0cnt = next as u8;
                self.sndcap1cnt = (next >> 8) as u8;
            }
            0x510 => {
                self.sndcap0dad = (self.sndcap0dad & !mask) | (val & mask);
            }
            0x514 => {
                let next = ((self.sndcap0len as u32) & !mask) | (val & mask);
                self.sndcap0len = next as u16;
            }
            0x518 => {
                self.sndcap1dad = (self.sndcap1dad & !mask) | (val & mask);
            }
            0x51C => {
                let next = ((self.sndcap1len as u32) & !mask) | (val & mask);
                self.sndcap1len = next as u16;
            }
            _ => {}
        }
    }

    pub fn tick_samples<F: Fn(u32) -> u8>(&mut self, count: usize, read_mem: F) {
        let master_enable = (self.soundcnt & (1 << 15)) != 0;
        let master_vol = {
            let v = (self.soundcnt & 0x7F) as i32;
            if v == 127 {
                128
            } else {
                v
            }
        };

        for _ in 0..count {
            let mut left_acc: i64 = 0;
            let mut right_acc: i64 = 0;

            if master_enable {
                let mute_ch1 = (self.soundcnt & (1 << 12)) != 0;
                let mute_ch3 = (self.soundcnt & (1 << 13)) != 0;
                for ch_idx in 0..16 {
                    let ch = &mut self.channels[ch_idx];
                    let s = if ch.active && ch.enabled() {
                        let period = (0x10000u32).saturating_sub(ch.tmr as u32).max(1);
                        ch.timer_acc += TIMER_TICKS_PER_SAMPLE;
                        let mut step_sum: i64 = 0;
                        let mut step_cnt: i64 = 0;
                        while ch.timer_acc >= period {
                            ch.timer_acc -= period;
                            ch.step_sample(ch_idx, &read_mem);
                            step_sum += ch.current_sample as i64;
                            step_cnt += 1;
                            if !ch.active {
                                break;
                            }
                        }
                        if step_cnt > 0 {
                            step_sum / step_cnt
                        } else if self.linear_interp && ch.format() < 3 {
                            let prev = ch.prev_sample as i64;
                            let cur = ch.current_sample as i64;
                            prev + ((cur - prev) * (ch.timer_acc as i64)) / (period as i64)
                        } else {
                            ch.current_sample as i64
                        }
                    } else if (ch.cnt & (1 << 15)) != 0 && ch.current_sample != 0 {
                        // Hold mode: continue outputting the last sample after one-shot completion
                        ch.current_sample as i64
                    } else {
                        continue;
                    };

                    if (ch_idx == 1 && mute_ch1) || (ch_idx == 3 && mute_ch3) {
                        continue;
                    }
                    let vol = ch.volume() as i64;
                    let shift = ch.vol_shift();
                    let scaled = (s * vol) >> (7 + shift);
                    let pan = ch.pan() as i64;
                    left_acc += (scaled * (128 - pan)) >> 7;
                    right_acc += (scaled * pan) >> 7;
                }

                left_acc = (left_acc * master_vol as i64) >> 7;
                right_acc = (right_acc * master_vol as i64) >> 7;
            }

            let l = left_acc.clamp(-32768, 32767) as i16;
            let r = right_acc.clamp(-32768, 32767) as i16;
            if l != 0 || r != 0 {
                self.non_zero_samples += 1;
                let pk = l.saturating_abs().max(r.saturating_abs());
                if pk > self.peak_sample {
                    self.peak_sample = pk;
                }
            }
            self.sample_buf.push(l);
            self.sample_buf.push(r);
            self.total_samples_generated += 1;
        }

        // Prevent unbounded growth if no audio consumer is draining
        if self.sample_buf.len() > 65536 {
            let drain_n = self.sample_buf.len() - 32768;
            self.sample_buf.drain(0..drain_n);
        }
    }

    pub fn drain_samples(&mut self, dst: &mut Vec<i16>) {
        dst.append(&mut self.sample_buf);
    }
}
