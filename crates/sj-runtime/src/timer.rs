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

            let to_first = 0x10000u64 - (ch.counter as u64);
            let ticks64 = ticks as u64;
            let overflows = if ticks64 < to_first {
                ch.counter = ch.counter.wrapping_add(ticks as u16);
                0u32
            } else {
                let after_first = ticks64 - to_first;
                let period = (0x10000u64 - (ch.reload as u64)).max(1);
                let extra = after_first / period;
                let rem = after_first % period;
                ch.counter = ch.reload.wrapping_add(rem as u16);
                (1 + extra) as u32
            };

            if overflows > 0 && ch.irq_enabled() {
                irqs |= 1 << (3 + i);
            }
            prev_overflows = overflows;
        }

        irqs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_timer_o1_step_and_cascade() {
        let mut timers = Timers::new();
        // Timer 0: reload=0xFFFE (period 2), prescaler=1, IRQ enabled, enabled
        timers.write_reload(0, 0xFFFE);
        timers.write_cnt(0, (1 << 7) | (1 << 6));
        // Timer 1: reload=0xFFFD (period 3), cascade, IRQ enabled, enabled
        timers.write_reload(1, 0xFFFD);
        timers.write_cnt(1, (1 << 7) | (1 << 6) | (1 << 2));

        // 7 cycles -> Timer 0 overflows 3 times (at 2, 4, 6), counter = 0xFFFF
        // Timer 1 receives 3 ticks -> overflows 1 time (at 3), counter = 0xFFFD
        let irqs = timers.step(7);
        assert_eq!(irqs, (1 << 3) | (1 << 4));
        assert_eq!(timers.read_counter(0), 0xFFFF);
        assert_eq!(timers.read_counter(1), 0xFFFD);
    }
}
