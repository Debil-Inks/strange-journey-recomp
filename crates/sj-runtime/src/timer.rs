#[derive(Debug, Clone, Copy, Default)]
pub struct TimerChannel {
    pub reload: u16,
    pub counter: u16,
    pub cnt: u16,
    pub prescaler_acc: u32,
}

impl TimerChannel {
    #[inline]
    pub fn enabled(&self) -> bool {
        (self.cnt & (1 << 7)) != 0
    }

    #[inline]
    pub fn irq_enabled(&self) -> bool {
        (self.cnt & (1 << 6)) != 0
    }

    #[inline]
    pub fn cascade(&self) -> bool {
        (self.cnt & (1 << 2)) != 0
    }

    #[inline]
    pub fn prescaler(&self) -> u32 {
        match self.cnt & 3 {
            0 => 1,
            1 => 64,
            2 => 256,
            3 => 1024,
            _ => unreachable!(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Timers {
    pub ch: [TimerChannel; 4],
}

impl Timers {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn read_counter(&self, idx: usize) -> u16 {
        self.ch[idx].counter
    }

    pub fn read_cnt(&self, idx: usize) -> u16 {
        self.ch[idx].cnt
    }

    pub fn write_reload(&mut self, idx: usize, val: u16) {
        self.ch[idx].reload = val;
    }

    pub fn write_cnt(&mut self, idx: usize, val: u16) {
        let was_enabled = self.ch[idx].enabled();
        self.ch[idx].cnt = val;
        if !was_enabled && self.ch[idx].enabled() {
            self.ch[idx].counter = self.ch[idx].reload;
            self.ch[idx].prescaler_acc = 0;
        }
    }

    /// Advance timers by `cycles` (33.513982 MHz bus cycles).
    /// Returns a bitmask of IRQ bits (bits 3..6 for Timer 0..3) that fired.
    pub fn step(&mut self, cycles: u32) -> u32 {
        let mut irqs = 0u32;
        let mut prev_overflows = 0u32;

        for i in 0..4 {
            let ch = &mut self.ch[i];
            if !ch.enabled() {
                prev_overflows = 0;
                continue;
            }

            let ticks = if i > 0 && ch.cascade() {
                prev_overflows
            } else {
                let p = ch.prescaler();
                let total = ch.prescaler_acc + cycles;
                ch.prescaler_acc = total % p;
                total / p
            };

            if ticks == 0 {
                prev_overflows = 0;
                continue;
            }

            let mut overflows = 0u32;
            let mut rem = ticks;
            while rem > 0 {
                let to_overflow = (0x10000u32) - (ch.counter as u32);
                if rem >= to_overflow {
                    rem -= to_overflow;
                    ch.counter = ch.reload;
                    overflows += 1;
                } else {
                    ch.counter = ch.counter.wrapping_add(rem as u16);
                    rem = 0;
                }
            }

            if overflows > 0 && ch.irq_enabled() {
                irqs |= 1 << (3 + i);
            }
            prev_overflows = overflows;
        }

        irqs
    }
}
