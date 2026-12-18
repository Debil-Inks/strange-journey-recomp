#[derive(Debug, Clone, Default)]
pub struct MathUnit {
    pub divcnt: u16,
    pub div_numer: u64,
    pub div_denom: u64,
    pub div_result: u64,
    pub div_rem: u64,

    pub sqrtcnt: u16,
    pub sqrt_param: u64,
    pub sqrt_result: u32,
}

impl MathUnit {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn recompute_div(&mut self) {
        let mode = self.divcnt & 3;
        self.divcnt &= !(1 << 14); // clear div-by-zero flag
        match mode {
            0 => {
                // 32 / 32
                let n = (self.div_numer as u32) as i32;
                let d = (self.div_denom as u32) as i32;
                if d == 0 {
                    self.divcnt |= 1 << 14;
                    self.div_result = if n < 0 { 1 } else { u64::MAX };
                    self.div_rem = n as i64 as u64;
                } else if n == i32::MIN && d == -1 {
                    self.div_result = (i32::MIN as i64) as u64;
                    self.div_rem = 0;
                } else {
                    self.div_result = ((n / d) as i64) as u64;
                    self.div_rem = ((n % d) as i64) as u64;
                }
            }
            1 => {
                // 64 / 32
                let n = self.div_numer as i64;
                let d = (self.div_denom as u32) as i32 as i64;
                if d == 0 {
                    self.divcnt |= 1 << 14;
                    self.div_result = if n < 0 { 1 } else { u64::MAX };
                    self.div_rem = n as u64;
                } else if n == i64::MIN && d == -1 {
                    self.div_result = i64::MIN as u64;
                    self.div_rem = 0;
                } else {
                    self.div_result = (n / d) as u64;
                    self.div_rem = (n % d) as u64;
                }
            }
            2 | 3 => {
                // 64 / 64
                let n = self.div_numer as i64;
                let d = self.div_denom as i64;
                if d == 0 {
                    self.divcnt |= 1 << 14;
                    self.div_result = if n < 0 { 1 } else { u64::MAX };
                    self.div_rem = n as u64;
                } else if n == i64::MIN && d == -1 {
                    self.div_result = i64::MIN as u64;
                    self.div_rem = 0;
                } else {
                    self.div_result = (n / d) as u64;
                    self.div_rem = (n % d) as u64;
                }
            }
            _ => unreachable!(),
        }
    }

    pub fn recompute_sqrt(&mut self) {
        let mode64 = (self.sqrtcnt & 1) != 0;
        let val: u64 = if mode64 {
            self.sqrt_param
        } else {
            self.sqrt_param as u32 as u64
        };
        // Integer square root
        let mut res = 0u64;
        let mut bit = 1u64 << 62;
        let mut rem = val;
        while bit > rem {
            bit >>= 2;
        }
        while bit != 0 {
            if rem >= res + bit {
                rem -= res + bit;
                res = (res >> 1) + bit;
            } else {
                res >>= 1;
            }
            bit >>= 2;
        }
        self.sqrt_result = res as u32;
    }

    pub fn read32(&self, addr: u32) -> u32 {
        match addr {
            0x0400_0280 => self.divcnt as u32,
            0x0400_0290 => self.div_numer as u32,
            0x0400_0294 => (self.div_numer >> 32) as u32,
            0x0400_0298 => self.div_denom as u32,
            0x0400_029C => (self.div_denom >> 32) as u32,
            0x0400_02A0 => self.div_result as u32,
            0x0400_02A4 => (self.div_result >> 32) as u32,
            0x0400_02A8 => self.div_rem as u32,
            0x0400_02AC => (self.div_rem >> 32) as u32,
            0x0400_02B0 => self.sqrtcnt as u32,
            0x0400_02B4 => self.sqrt_result,
            0x0400_02B8 => self.sqrt_param as u32,
            0x0400_02BC => (self.sqrt_param >> 32) as u32,
            _ => 0,
        }
    }

    pub fn write32(&mut self, addr: u32, val: u32) {
        match addr {
            0x0400_0280 => {
                self.divcnt = (self.divcnt & !3) | (val as u16 & 3);
                self.recompute_div();
            }
            0x0400_0290 => {
                self.div_numer = (self.div_numer & 0xFFFF_FFFF_0000_0000) | (val as u64);
                self.recompute_div();
            }
            0x0400_0294 => {
                self.div_numer = (self.div_numer & 0x0000_0000_FFFF_FFFF) | ((val as u64) << 32);
                self.recompute_div();
            }
            0x0400_0298 => {
                self.div_denom = (self.div_denom & 0xFFFF_FFFF_0000_0000) | (val as u64);
                self.recompute_div();
            }
            0x0400_029C => {
                self.div_denom = (self.div_denom & 0x0000_0000_FFFF_FFFF) | ((val as u64) << 32);
                self.recompute_div();
            }
            0x0400_02B0 => {
                self.sqrtcnt = val as u16 & 1;
                self.recompute_sqrt();
            }
            0x0400_02B8 => {
                self.sqrt_param = (self.sqrt_param & 0xFFFF_FFFF_0000_0000) | (val as u64);
                self.recompute_sqrt();
            }
            0x0400_02BC => {
                self.sqrt_param = (self.sqrt_param & 0x0000_0000_FFFF_FFFF) | ((val as u64) << 32);
                self.recompute_sqrt();
            }
            _ => {}
        }
    }
}
