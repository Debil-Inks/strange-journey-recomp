use crate::bios;
use crate::bus::Bus;

pub const MODE_USR: u32 = 0x10;
pub const MODE_FIQ: u32 = 0x11;
pub const MODE_IRQ: u32 = 0x12;
pub const MODE_SVC: u32 = 0x13;
pub const MODE_ABT: u32 = 0x17;
pub const MODE_UND: u32 = 0x1B;
pub const MODE_SYS: u32 = 0x1F;

pub const FLAG_N: u32 = 1 << 31;
pub const FLAG_Z: u32 = 1 << 30;
pub const FLAG_C: u32 = 1 << 29;
pub const FLAG_V: u32 = 1 << 28;
pub const FLAG_Q: u32 = 1 << 27;
pub const FLAG_I: u32 = 1 << 7;
pub const FLAG_F: u32 = 1 << 6;
pub const FLAG_T: u32 = 1 << 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchAction {
    Jump(u32),
    Yield(u32),
    Uncompiled(u32),
}

pub type RecompFn = fn(&mut Cpu, &mut Bus, u32) -> DispatchAction;

#[derive(Debug, Clone)]
pub struct Cpu {
    pub r: [u32; 16],
    pub cpsr: u32,
    pub cycles: i32,
    pub halted: bool,
    pub intr_wait_mask: Option<u32>,
    pub is_arm9: bool,

    // Banked registers
    pub r_usr: [u32; 7], // r8..r14
    pub r_fiq: [u32; 7], // r8..r14
    pub r_irq: [u32; 2], // r13, r14
    pub r_svc: [u32; 2], // r13, r14
    pub r_abt: [u32; 2], // r13, r14
    pub r_und: [u32; 2], // r13, r14

    pub spsr_fiq: u32,
    pub spsr_irq: u32,
    pub spsr_svc: u32,
    pub spsr_abt: u32,
    pub spsr_und: u32,

    // CP15 state (ARM9)
    pub cp15_control: u32,
    pub dtcm_base: u32,
    pub dtcm_size: u32,
    pub itcm_size: u32,
    pub dtcm_enabled: bool,
    pub itcm_enabled: bool,
    pub high_vectors: bool,

    // Recent PC trace ring buffer
    pub trace: [u32; 32],
    pub trace_idx: usize,
}

impl Cpu {
    pub fn new(is_arm9: bool) -> Self {
        let mut cpu = Self {
            r: [0; 16],
            cpsr: MODE_SYS | FLAG_I | FLAG_F,
            cycles: 0,
            halted: false,
            intr_wait_mask: None,
            is_arm9,
            r_usr: [0; 7],
            r_fiq: [0; 7],
            r_irq: [0; 2],
            r_svc: [0; 2],
            r_abt: [0; 2],
            r_und: [0; 2],
            spsr_fiq: 0,
            spsr_irq: 0,
            spsr_svc: 0,
            spsr_abt: 0,
            spsr_und: 0,
            cp15_control: if is_arm9 { 0x0005_2078 } else { 0 },
            dtcm_base: 0x027E_0000,
            dtcm_size: 0x4000,
            itcm_size: 0x8000,
            dtcm_enabled: is_arm9,
            itcm_enabled: is_arm9,
            high_vectors: is_arm9,
            trace: [0; 32],
            trace_idx: 0,
        };
        if is_arm9 {
            cpu.r[13] = 0x0300_2F7C;
            cpu.r_irq[0] = 0x0300_3F80;
            cpu.r_svc[0] = 0x0300_3FC0;
        } else {
            cpu.r[13] = 0x0380_FD80;
            cpu.r_irq[0] = 0x0380_FF80;
            cpu.r_svc[0] = 0x0380_FFC0;
        }
        cpu
    }

    #[inline]
    pub fn record_pc(&mut self, pc: u32) {
        self.trace[self.trace_idx] = pc;
        self.trace_idx = (self.trace_idx + 1) & 31;
    }

    #[inline]
    pub fn mode(&self) -> u32 {
        self.cpsr & 0x1F
    }

    #[inline]
    pub fn is_thumb(&self) -> bool {
        (self.cpsr & FLAG_T) != 0
    }

    #[inline]
    pub fn set_thumb(&mut self, t: bool) {
        if t {
            self.cpsr |= FLAG_T;
        } else {
            self.cpsr &= !FLAG_T;
        }
    }

    #[inline]
    pub fn irq_disabled(&self) -> bool {
        (self.cpsr & FLAG_I) != 0
    }

    #[inline]
    pub fn c_flag(&self) -> bool {
        (self.cpsr & FLAG_C) != 0
    }

    #[inline]
    pub fn should_yield(&self, bus: &Bus) -> bool {
        self.cycles <= 0 || self.halted || (!self.irq_disabled() && bus.irq_pending(self.is_arm9))
    }

    #[inline]
    pub fn cond(&self, cc: u8) -> bool {
        let n = (self.cpsr & FLAG_N) != 0;
        let z = (self.cpsr & FLAG_Z) != 0;
        let c = (self.cpsr & FLAG_C) != 0;
        let v = (self.cpsr & FLAG_V) != 0;
        match cc & 0xF {
            0x0 => z,
            0x1 => !z,
            0x2 => c,
            0x3 => !c,
            0x4 => n,
            0x5 => !n,
            0x6 => v,
            0x7 => !v,
            0x8 => c && !z,
            0x9 => !c || z,
            0xA => n == v,
            0xB => n != v,
            0xC => !z && (n == v),
            0xD => z || (n != v),
            0xE => true,
            0xF => true,
            _ => unreachable!(),
        }
    }

    pub fn spsr(&self) -> u32 {
        match self.mode() {
            MODE_FIQ => self.spsr_fiq,
            MODE_IRQ => self.spsr_irq,
            MODE_SVC => self.spsr_svc,
            MODE_ABT => self.spsr_abt,
            MODE_UND => self.spsr_und,
            _ => self.cpsr,
        }
    }

    pub fn set_spsr(&mut self, val: u32) {
        match self.mode() {
            MODE_FIQ => self.spsr_fiq = val,
            MODE_IRQ => self.spsr_irq = val,
            MODE_SVC => self.spsr_svc = val,
            MODE_ABT => self.spsr_abt = val,
            MODE_UND => self.spsr_und = val,
            _ => {}
        }
    }

    pub fn switch_mode(&mut self, new_mode: u32) {
        let old_mode = self.mode();
        if old_mode == new_mode {
            return;
        }
        // Save current banked regs
        match old_mode {
            MODE_FIQ => {
                self.r_fiq.copy_from_slice(&self.r[8..15]);
            }
            MODE_IRQ => {
                self.r_usr[0..5].copy_from_slice(&self.r[8..13]);
                self.r_irq[0] = self.r[13];
                self.r_irq[1] = self.r[14];
            }
            MODE_SVC => {
                self.r_usr[0..5].copy_from_slice(&self.r[8..13]);
                self.r_svc[0] = self.r[13];
                self.r_svc[1] = self.r[14];
            }
            MODE_ABT => {
                self.r_usr[0..5].copy_from_slice(&self.r[8..13]);
                self.r_abt[0] = self.r[13];
                self.r_abt[1] = self.r[14];
            }
            MODE_UND => {
                self.r_usr[0..5].copy_from_slice(&self.r[8..13]);
                self.r_und[0] = self.r[13];
                self.r_und[1] = self.r[14];
            }
            _ => {
                self.r_usr.copy_from_slice(&self.r[8..15]);
            }
        }
        // Restore new mode banked regs
        match new_mode {
            MODE_FIQ => {
                self.r[8..15].copy_from_slice(&self.r_fiq);
            }
            MODE_IRQ => {
                self.r[8..13].copy_from_slice(&self.r_usr[0..5]);
                self.r[13] = self.r_irq[0];
                self.r[14] = self.r_irq[1];
            }
            MODE_SVC => {
                self.r[8..13].copy_from_slice(&self.r_usr[0..5]);
                self.r[13] = self.r_svc[0];
                self.r[14] = self.r_svc[1];
            }
            MODE_ABT => {
                self.r[8..13].copy_from_slice(&self.r_usr[0..5]);
                self.r[13] = self.r_abt[0];
                self.r[14] = self.r_abt[1];
            }
            MODE_UND => {
                self.r[8..13].copy_from_slice(&self.r_usr[0..5]);
                self.r[13] = self.r_und[0];
                self.r[14] = self.r_und[1];
            }
            _ => {
                self.r[8..15].copy_from_slice(&self.r_usr);
            }
        }
        self.cpsr = (self.cpsr & !0x1F) | (new_mode & 0x1F);
    }

    pub fn set_cpsr_masked(&mut self, val: u32, mask: u8) {
        let mut bitmask = 0u32;
        if (mask & 1) != 0 && self.mode() != MODE_USR {
            bitmask |= 0x0000_00FF;
        }
        if (mask & 2) != 0 && self.mode() != MODE_USR {
            bitmask |= 0x0000_FF00;
        }
        if (mask & 4) != 0 && self.mode() != MODE_USR {
            bitmask |= 0x00FF_0000;
        }
        if (mask & 8) != 0 {
            bitmask |= 0xFF00_0000;
        }
        let new_cpsr = (self.cpsr & !bitmask) | (val & bitmask);
        let new_mode = new_cpsr & 0x1F;
        self.switch_mode(new_mode);
        self.cpsr = new_cpsr;
    }

    pub fn set_spsr_masked(&mut self, val: u32, mask: u8) {
        let mut bitmask = 0u32;
        if (mask & 1) != 0 {
            bitmask |= 0x0000_00FF;
        }
        if (mask & 2) != 0 {
            bitmask |= 0x0000_FF00;
        }
        if (mask & 4) != 0 {
            bitmask |= 0x00FF_0000;
        }
        if (mask & 8) != 0 {
            bitmask |= 0xFF00_0000;
        }
        let cur = self.spsr();
        self.set_spsr((cur & !bitmask) | (val & bitmask));
    }

    pub fn restore_cpsr_from_spsr(&mut self) {
        let s = self.spsr();
        let new_mode = s & 0x1F;
        self.switch_mode(new_mode);
        self.cpsr = s;
    }

    #[inline]
    pub fn set_nz(&mut self, val: u32) {
        self.cpsr &= !(FLAG_N | FLAG_Z);
        if (val & 0x8000_0000) != 0 {
            self.cpsr |= FLAG_N;
        }
        if val == 0 {
            self.cpsr |= FLAG_Z;
        }
    }

    #[inline]
    pub fn set_nzc(&mut self, val: u32, carry: bool) {
        self.set_nz(val);
        if carry {
            self.cpsr |= FLAG_C;
        } else {
            self.cpsr &= !FLAG_C;
        }
    }

    #[inline]
    pub fn add(&mut self, a: u32, b: u32, set_flags: bool) -> u32 {
        let res = a.wrapping_add(b);
        if set_flags {
            let carry = (a as u64 + b as u64) > 0xFFFF_FFFF;
            let overflow = ((!(a ^ b)) & (a ^ res) & 0x8000_0000) != 0;
            self.set_nzc(res, carry);
            if overflow {
                self.cpsr |= FLAG_V;
            } else {
                self.cpsr &= !FLAG_V;
            }
        }
        res
    }

    #[inline]
    pub fn adc(&mut self, a: u32, b: u32, set_flags: bool) -> u32 {
        let c = if self.c_flag() { 1u64 } else { 0u64 };
        let sum = a as u64 + b as u64 + c;
        let res = sum as u32;
        if set_flags {
            let carry = sum > 0xFFFF_FFFF;
            let overflow = ((!(a ^ b)) & (a ^ res) & 0x8000_0000) != 0;
            self.set_nzc(res, carry);
            if overflow {
                self.cpsr |= FLAG_V;
            } else {
                self.cpsr &= !FLAG_V;
            }
        }
        res
    }

    #[inline]
    pub fn sub(&mut self, a: u32, b: u32, set_flags: bool) -> u32 {
        let res = a.wrapping_sub(b);
        if set_flags {
            let carry = a >= b;
            let overflow = ((a ^ b) & (a ^ res) & 0x8000_0000) != 0;
            self.set_nzc(res, carry);
            if overflow {
                self.cpsr |= FLAG_V;
            } else {
                self.cpsr &= !FLAG_V;
            }
        }
        res
    }

    #[inline]
    pub fn sbc(&mut self, a: u32, b: u32, set_flags: bool) -> u32 {
        let borrow = if self.c_flag() { 0u64 } else { 1u64 };
        let diff = (a as u64).wrapping_sub(b as u64).wrapping_sub(borrow);
        let res = diff as u32;
        if set_flags {
            let carry = (a as u64) >= (b as u64 + borrow);
            let overflow = ((a ^ b) & (a ^ res) & 0x8000_0000) != 0;
            self.set_nzc(res, carry);
            if overflow {
                self.cpsr |= FLAG_V;
            } else {
                self.cpsr &= !FLAG_V;
            }
        }
        res
    }

    #[inline]
    pub fn shift_imm(&self, val: u32, shift_type: u8, amount: u8) -> (u32, bool) {
        let c_in = self.c_flag();
        match shift_type & 3 {
            0 => {
                // LSL
                if amount == 0 {
                    (val, c_in)
                } else {
                    let c = ((val >> (32 - amount)) & 1) != 0;
                    (val.wrapping_shl(amount as u32), c)
                }
            }
            1 => {
                // LSR
                if amount == 0 {
                    (0, (val & 0x8000_0000) != 0)
                } else {
                    let c = ((val >> (amount - 1)) & 1) != 0;
                    (val >> amount, c)
                }
            }
            2 => {
                // ASR
                if amount == 0 {
                    let neg = (val & 0x8000_0000) != 0;
                    (if neg { 0xFFFF_FFFF } else { 0 }, neg)
                } else {
                    let c = ((val >> (amount - 1)) & 1) != 0;
                    (((val as i32) >> amount) as u32, c)
                }
            }
            3 => {
                // ROR / RRX
                if amount == 0 {
                    let c = (val & 1) != 0;
                    let res = (val >> 1) | (if c_in { 0x8000_0000 } else { 0 });
                    (res, c)
                } else {
                    let res = val.rotate_right(amount as u32);
                    let c = (res & 0x8000_0000) != 0;
                    (res, c)
                }
            }
            _ => unreachable!(),
        }
    }

    #[inline]
    pub fn shift_reg(&self, val: u32, shift_type: u8, amount: u32) -> (u32, bool) {
        let amount = (amount & 0xFF) as u8;
        let c_in = self.c_flag();
        if amount == 0 {
            return (val, c_in);
        }
        match shift_type & 3 {
            0 => {
                // LSL
                if amount < 32 {
                    let c = ((val >> (32 - amount)) & 1) != 0;
                    (val << amount, c)
                } else if amount == 32 {
                    (0, (val & 1) != 0)
                } else {
                    (0, false)
                }
            }
            1 => {
                // LSR
                if amount < 32 {
                    let c = ((val >> (amount - 1)) & 1) != 0;
                    (val >> amount, c)
                } else if amount == 32 {
                    (0, (val & 0x8000_0000) != 0)
                } else {
                    (0, false)
                }
            }
            2 => {
                // ASR
                if amount < 32 {
                    let c = ((val >> (amount - 1)) & 1) != 0;
                    (((val as i32) >> amount) as u32, c)
                } else {
                    let neg = (val & 0x8000_0000) != 0;
                    (if neg { 0xFFFF_FFFF } else { 0 }, neg)
                }
            }
            3 => {
                // ROR
                let amt = (amount & 31) as u32;
                if amt == 0 {
                    (val, (val & 0x8000_0000) != 0)
                } else {
                    let res = val.rotate_right(amt);
                    (res, (res & 0x8000_0000) != 0)
                }
            }
            _ => unreachable!(),
        }
    }

    #[inline]
    fn sat_i32(&mut self, val: i64) -> u32 {
        if val > i32::MAX as i64 {
            self.cpsr |= FLAG_Q;
            i32::MAX as u32
        } else if val < i32::MIN as i64 {
            self.cpsr |= FLAG_Q;
            i32::MIN as u32
        } else {
            val as i32 as u32
        }
    }

    #[inline]
    pub fn qadd(&mut self, a: u32, b: u32) -> u32 {
        self.sat_i32(a as i32 as i64 + b as i32 as i64)
    }

    #[inline]
    pub fn qsub(&mut self, a: u32, b: u32) -> u32 {
        self.sat_i32(a as i32 as i64 - b as i32 as i64)
    }

    #[inline]
    pub fn qdadd(&mut self, a: u32, b: u32) -> u32 {
        let doubled = self.sat_i32((b as i32 as i64) * 2) as i32 as i64;
        self.sat_i32(a as i32 as i64 + doubled)
    }

    #[inline]
    pub fn qdsub(&mut self, a: u32, b: u32) -> u32 {
        let doubled = self.sat_i32((b as i32 as i64) * 2) as i32 as i64;
        self.sat_i32(a as i32 as i64 - doubled)
    }

    #[inline]
    pub fn smul_xy(&self, a: u32, b: u32, x: bool, y: bool) -> u32 {
        let ha = if x { (a >> 16) as i16 } else { a as i16 } as i32;
        let hb = if y { (b >> 16) as i16 } else { b as i16 } as i32;
        ha.wrapping_mul(hb) as u32
    }

    #[inline]
    pub fn smla_xy(&mut self, a: u32, b: u32, acc: u32, x: bool, y: bool) -> u32 {
        let prod = self.smul_xy(a, b, x, y) as i32 as i64;
        let sum = prod + (acc as i32 as i64);
        if sum > i32::MAX as i64 || sum < i32::MIN as i64 {
            self.cpsr |= FLAG_Q;
        }
        sum as i32 as u32
    }

    #[inline]
    pub fn smulw_y(&self, a: u32, b: u32, y: bool) -> u32 {
        let hb = if y { (b >> 16) as i16 } else { b as i16 } as i64;
        let prod = ((a as i32 as i64) * hb) >> 16;
        prod as i32 as u32
    }

    #[inline]
    pub fn smlaw_y(&mut self, a: u32, b: u32, acc: u32, y: bool) -> u32 {
        let prod = self.smulw_y(a, b, y) as i32 as i64;
        let sum = prod + (acc as i32 as i64);
        if sum > i32::MAX as i64 || sum < i32::MIN as i64 {
            self.cpsr |= FLAG_Q;
        }
        sum as i32 as u32
    }

    #[inline]
    pub fn smlal_xy(&self, lo: u32, hi: u32, a: u32, b: u32, x: bool, y: bool) -> (u32, u32) {
        let prod = self.smul_xy(a, b, x, y) as i32 as i64;
        let acc = ((hi as u64) << 32) | (lo as u64);
        let res = (acc as i64).wrapping_add(prod) as u64;
        (res as u32, (res >> 32) as u32)
    }

    pub fn ldm(
        &mut self,
        bus: &mut Bus,
        base: u32,
        reg_list: u16,
        p: bool,
        u: bool,
        s: bool,
        w: bool,
        rn: usize,
    ) -> Option<u32> {
        let count = reg_list.count_ones();
        if count == 0 {
            let final_base = if u {
                base.wrapping_add(0x40)
            } else {
                base.wrapping_sub(0x40)
            };
            if w {
                self.r[rn] = final_base;
            }
            if !self.is_arm9 {
                // ARMv4T (ARM7): empty LDM loads PC from base
                let addr = match (u, p) {
                    (true, false) => base,
                    (true, true) => base.wrapping_add(4),
                    (false, false) => base.wrapping_sub(0x3C),
                    (false, true) => base.wrapping_sub(0x40),
                };
                let val = bus.read32(false, addr & !3);
                if s {
                    self.restore_cpsr_from_spsr();
                }
                let target = if self.is_thumb() { val & !1 } else { val & !3 };
                self.r[15] = target;
                return Some(target);
            }
            return None;
        }
        let mut addr = match (u, p) {
            (true, false) => base,                        // IA
            (true, true) => base.wrapping_add(4),         // IB
            (false, false) => base.wrapping_sub(count * 4 - 4), // DA
            (false, true) => base.wrapping_sub(count * 4),      // DB
        };
        let final_base = if u {
            base.wrapping_add(count * 4)
        } else {
            base.wrapping_sub(count * 4)
        };

        let load_pc = (reg_list & (1 << 15)) != 0;
        let user_bank = s && !load_pc;
        let saved_mode = self.mode();
        if user_bank {
            self.switch_mode(MODE_USR);
        }

        let mut pc_loaded = None;
        for i in 0..16 {
            if (reg_list & (1 << i)) != 0 {
                let val = bus.read32(self.is_arm9, addr & !3);
                if i == 15 {
                    pc_loaded = Some(val);
                } else {
                    self.r[i] = val;
                }
                addr = addr.wrapping_add(4);
            }
        }

        if user_bank {
            self.switch_mode(saved_mode);
        }

        // Apply base writeback in the current (exception) mode BEFORE restoring CPSR from SPSR.
        if w {
            let rn_in_list = (reg_list & (1 << rn)) != 0;
            if !rn_in_list || (self.is_arm9 && count == 1) {
                self.r[rn] = final_base;
            }
        }

        let mut new_pc = None;
        if let Some(val) = pc_loaded {
            if s {
                self.restore_cpsr_from_spsr();
            } else if self.is_arm9 {
                self.set_thumb((val & 1) != 0);
            }
            let target = if self.is_thumb() { val & !1 } else { val & !3 };
            self.r[15] = target;
            new_pc = Some(target);
        }
        new_pc
    }

    pub fn stm(
        &mut self,
        bus: &mut Bus,
        base: u32,
        reg_list: u16,
        p: bool,
        u: bool,
        s: bool,
        w: bool,
        rn: usize,
        pc_val: u32,
    ) {
        let count = reg_list.count_ones();
        if count == 0 {
            if !self.is_arm9 {
                // ARMv4T (ARM7): empty STM stores PC at the effective address
                let addr = match (u, p) {
                    (true, false) => base,
                    (true, true) => base.wrapping_add(4),
                    (false, false) => base.wrapping_sub(0x3C),
                    (false, true) => base.wrapping_sub(0x40),
                };
                bus.write32(false, addr & !3, pc_val);
            }
            if w {
                self.r[rn] = if u {
                    base.wrapping_add(0x40)
                } else {
                    base.wrapping_sub(0x40)
                };
            }
            return;
        }
        let mut addr = match (u, p) {
            (true, false) => base,
            (true, true) => base.wrapping_add(4),
            (false, false) => base.wrapping_sub(count * 4 - 4),
            (false, true) => base.wrapping_sub(count * 4),
        };
        let final_base = if u {
            base.wrapping_add(count * 4)
        } else {
            base.wrapping_sub(count * 4)
        };

        let saved_mode = self.mode();
        if s {
            self.switch_mode(MODE_USR);
        }

        for i in 0..16 {
            if (reg_list & (1 << i)) != 0 {
                let val = if i == 15 { pc_val } else { self.r[i] };
                bus.write32(self.is_arm9, addr & !3, val);
                addr = addr.wrapping_add(4);
            }
        }

        if s {
            self.switch_mode(saved_mode);
        }

        if w {
            self.r[rn] = final_base;
        }
    }

    pub fn cp15_mrc(&self, crn: u8, crm: u8, _op1: u8, op2: u8) -> u32 {
        match (crn, crm, op2) {
            (0, 0, 0) => 0x4105_9461, // ARM946E-S ID
            (0, 0, 1) => 0x0F0D_2112, // Cache type
            (1, 0, 0) => self.cp15_control,
            (9, 1, 0) => (self.dtcm_base & 0xFFFF_F000) | (0x05 << 1),
            (9, 1, 1) => 0x06 << 1, // ITCM 32KB at 0x00000000
            _ => 0,
        }
    }

    pub fn cp15_mcr(&mut self, bus: &mut Bus, crn: u8, crm: u8, _op1: u8, op2: u8, val: u32) {
        match (crn, crm, op2) {
            (1, 0, 0) => {
                self.cp15_control = val;
                self.high_vectors = (val & (1 << 13)) != 0;
                self.dtcm_enabled = (val & (1 << 16)) != 0;
                self.itcm_enabled = (val & (1 << 18)) != 0;
                if self.is_arm9 {
                    bus.sync_tcm(
                        self.dtcm_base,
                        self.dtcm_size,
                        self.itcm_size,
                        self.dtcm_enabled,
                        self.itcm_enabled,
                    );
                }
            }
            (7, 0, 4) | (7, 8, 2) => {
                // Wait for interrupt
                self.halted = true;
            }
            (9, 1, 0) => {
                self.dtcm_base = val & 0xFFFF_F000;
                let vsize = (val >> 1) & 0x1F;
                self.dtcm_size = if vsize >= 3 { 512u32 << vsize } else { 0x4000 };
                if self.is_arm9 {
                    bus.sync_tcm(
                        self.dtcm_base,
                        self.dtcm_size,
                        self.itcm_size,
                        self.dtcm_enabled,
                        self.itcm_enabled,
                    );
                }
            }
            (9, 1, 1) => {
                let vsize = (val >> 1) & 0x1F;
                self.itcm_size = if vsize >= 3 { 512u32 << vsize } else { 0x8000 };
                if self.is_arm9 {
                    bus.sync_tcm(
                        self.dtcm_base,
                        self.dtcm_size,
                        self.itcm_size,
                        self.dtcm_enabled,
                        self.itcm_enabled,
                    );
                }
            }
            _ => {}
        }
    }

    pub fn swi(&mut self, bus: &mut Bus, comment: u32) -> Option<u32> {
        let num = if self.is_thumb() {
            (comment & 0xFF) as u8
        } else {
            ((comment >> 16) & 0xFF) as u8
        };
        bios::handle_swi(self, bus, num);
        None
    }

    pub fn recent_trace(&self) -> Vec<u32> {
        let len = self.trace.len();
        let mut out = Vec::with_capacity(16);
        for i in (len - 16)..len {
            out.push(self.trace[(self.trace_idx + i) % len]);
        }
        out
    }

    pub fn enter_irq(&mut self, bus: &mut Bus) {
        let (sentinel, handler_ptr_addr) = if self.is_arm9 {
            (0xFFFF_FFF0, self.dtcm_base.wrapping_add(0x3FFC))
        } else {
            (0xFFFF_FFF4, 0x0380_FFFC)
        };
        let handler = bus.read32(self.is_arm9, handler_ptr_addr);
        if handler == 0 {
            return;
        }
        let saved_cpsr = self.cpsr;
        let ret_pc = self.r[15].wrapping_add(4);
        self.switch_mode(MODE_IRQ);
        self.spsr_irq = saved_cpsr;
        self.cpsr = (self.cpsr & !FLAG_T) | FLAG_I;
        self.r[14] = ret_pc;
        self.halted = false;

        // Simulate the 6-instruction BIOS IRQ trampoline:
        //   stmdb sp!, {r0-r3, r12, lr}
        //   mov r0, #0x04000000
        //   adr lr, return_sentinel
        //   ldr pc, [r0, #-4]  (DTCM+0x3FFC for ARM9, 0x0380FFFC for ARM7)
        let regs = [self.r[0], self.r[1], self.r[2], self.r[3], self.r[12], self.r[14]];
        let mut sp = self.r[13].wrapping_sub(24);
        self.r[13] = sp;
        for &val in &regs {
            bus.write32(self.is_arm9, sp, val);
            sp = sp.wrapping_add(4);
        }
        self.r[0] = 0x0400_0000;
        self.r[14] = sentinel;
        self.set_thumb((handler & 1) != 0);
        self.r[15] = if self.is_thumb() { handler & !1 } else { handler & !3 };
    }

    pub fn exit_irq_trampoline(&mut self, bus: &mut Bus) {
        // Pop {r0-r3, r12, lr} and subs pc, lr, #4
        let mut sp = self.r[13];
        self.r[0] = bus.read32(self.is_arm9, sp);
        sp = sp.wrapping_add(4);
        self.r[1] = bus.read32(self.is_arm9, sp);
        sp = sp.wrapping_add(4);
        self.r[2] = bus.read32(self.is_arm9, sp);
        sp = sp.wrapping_add(4);
        self.r[3] = bus.read32(self.is_arm9, sp);
        sp = sp.wrapping_add(4);
        self.r[12] = bus.read32(self.is_arm9, sp);
        sp = sp.wrapping_add(4);
        let lr = bus.read32(self.is_arm9, sp);
        sp = sp.wrapping_add(4);
        self.r[13] = sp;
        self.r[14] = lr;

        self.restore_cpsr_from_spsr();
        let target = lr.wrapping_sub(4);
        self.r[15] = if self.is_thumb() { target & !1 } else { target & !3 };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sj_nds::NdsRom;

    fn dummy_bus() -> Bus {
        let mut raw = vec![0u8; 0x1000];
        raw[0x28..0x2C].copy_from_slice(&0x0200_0000u32.to_le_bytes());
        raw[0x38..0x3C].copy_from_slice(&0x0238_0000u32.to_le_bytes());
        let rom = NdsRom::from_bytes(raw).unwrap();
        Bus::new(&rom, None)
    }

    #[test]
    fn test_ldm_s_bit_writeback_updates_exception_sp() {
        let mut bus = dummy_bus();
        let mut cpu = Cpu::new(true);
        let usr_sp = 0x0200_3000;
        let irq_sp = 0x0200_4000;
        cpu.r[13] = usr_sp;
        cpu.cpsr = MODE_SYS;

        cpu.switch_mode(MODE_IRQ);
        cpu.spsr_irq = MODE_SYS;
        cpu.r[13] = irq_sp;

        // Stack frame: r0 = 0xCAFEBABE, pc = 0x0200_0804
        bus.write32(true, irq_sp, 0xCAFE_BABE);
        bus.write32(true, irq_sp + 4, 0x0200_0804);

        // LDMFD sp!, {r0, pc}^
        let next = cpu.ldm(&mut bus, irq_sp, (1 << 0) | (1 << 15), false, true, true, true, 13);
        assert_eq!(next, Some(0x0200_0804));
        assert_eq!(cpu.mode(), MODE_SYS);
        assert_eq!(cpu.r[0], 0xCAFE_BABE);
        assert_eq!(cpu.r[13], usr_sp, "SYS SP must not be overwritten by IRQ SP writeback");
        assert_eq!(cpu.r_irq[0], irq_sp + 8, "IRQ SP must receive writeback");
    }
}
