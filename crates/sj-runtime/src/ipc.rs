use std::collections::VecDeque;

#[derive(Debug, Clone)]
pub struct Ipc {
    // IPC_SYNC
    pub sync9_out: u8,
    pub sync7_out: u8,
    pub sync9_irq_en: bool,
    pub sync7_irq_en: bool,

    // IPC_FIFO: 9 -> 7 and 7 -> 9
    pub fifo_9to7: VecDeque<u32>,
    pub fifo_7to9: VecDeque<u32>,
    pub last_read_9: u32,
    pub last_read_7: u32,

    pub cnt9_send_irq_en: bool,
    pub cnt9_recv_irq_en: bool,
    pub cnt9_err: bool,
    pub cnt9_enable: bool,

    pub cnt7_send_irq_en: bool,
    pub cnt7_recv_irq_en: bool,
    pub cnt7_err: bool,
    pub cnt7_enable: bool,
}

impl Default for Ipc {
    fn default() -> Self {
        Self::new()
    }
}

impl Ipc {
    pub fn new() -> Self {
        Self {
            sync9_out: 0,
            sync7_out: 0,
            sync9_irq_en: false,
            sync7_irq_en: false,
            fifo_9to7: VecDeque::with_capacity(16),
            fifo_7to9: VecDeque::with_capacity(16),
            last_read_9: 0,
            last_read_7: 0,
            cnt9_send_irq_en: false,
            cnt9_recv_irq_en: false,
            cnt9_err: false,
            cnt9_enable: false,
            cnt7_send_irq_en: false,
            cnt7_recv_irq_en: false,
            cnt7_err: false,
            cnt7_enable: false,
        }
    }

    pub fn read_sync(&self, is_arm9: bool) -> u16 {
        if is_arm9 {
            (self.sync7_out as u16 & 0xF)
                | ((self.sync9_out as u16 & 0xF) << 8)
                | (if self.sync9_irq_en { 1 << 14 } else { 0 })
        } else {
            (self.sync9_out as u16 & 0xF)
                | ((self.sync7_out as u16 & 0xF) << 8)
                | (if self.sync7_irq_en { 1 << 14 } else { 0 })
        }
    }

    /// Returns true if the remote CPU should receive an IPC_SYNC IRQ (bit 16).
    pub fn write_sync(&mut self, is_arm9: bool, val: u16) -> bool {
        let out = ((val >> 8) & 0xF) as u8;
        let send_irq = (val & (1 << 13)) != 0;
        let irq_en = (val & (1 << 14)) != 0;
        if is_arm9 {
            self.sync9_out = out;
            self.sync9_irq_en = irq_en;
            send_irq && self.sync7_irq_en
        } else {
            self.sync7_out = out;
            self.sync7_irq_en = irq_en;
            send_irq && self.sync9_irq_en
        }
    }

    pub fn read_fifocnt(&self, is_arm9: bool) -> u16 {
        let (send_q, recv_q, send_en, recv_en, err, en) = if is_arm9 {
            (
                &self.fifo_9to7,
                &self.fifo_7to9,
                self.cnt9_send_irq_en,
                self.cnt9_recv_irq_en,
                self.cnt9_err,
                self.cnt9_enable,
            )
        } else {
            (
                &self.fifo_7to9,
                &self.fifo_9to7,
                self.cnt7_send_irq_en,
                self.cnt7_recv_irq_en,
                self.cnt7_err,
                self.cnt7_enable,
            )
        };
        let mut v = 0u16;
        if send_q.is_empty() {
            v |= 1 << 0;
        }
        if send_q.len() >= 16 {
            v |= 1 << 1;
        }
        if send_en {
            v |= 1 << 2;
        }
        if recv_q.is_empty() {
            v |= 1 << 8;
        }
        if recv_q.len() >= 16 {
            v |= 1 << 9;
        }
        if recv_en {
            v |= 1 << 10;
        }
        if err {
            v |= 1 << 14;
        }
        if en {
            v |= 1 << 15;
        }
        v
    }

    /// Returns `(irq_send_empty_self, irq_recv_not_empty_self)`.
    pub fn write_fifocnt(&mut self, is_arm9: bool, val: u16) -> (bool, bool) {
        let clear_send = (val & (1 << 3)) != 0;
        let clear_err = (val & (1 << 14)) != 0;
        let new_send_irq = (val & (1 << 2)) != 0;
        let new_recv_irq = (val & (1 << 10)) != 0;
        let new_en = (val & (1 << 15)) != 0;

        if is_arm9 {
            let old_send = self.cnt9_send_irq_en;
            let old_recv = self.cnt9_recv_irq_en;
            if clear_send {
                self.fifo_9to7.clear();
            }
            if clear_err {
                self.cnt9_err = false;
            }
            self.cnt9_send_irq_en = new_send_irq;
            self.cnt9_recv_irq_en = new_recv_irq;
            self.cnt9_enable = new_en;
            let fire_send = !old_send && new_send_irq && self.fifo_9to7.is_empty();
            let fire_recv = !old_recv && new_recv_irq && !self.fifo_7to9.is_empty();
            (fire_send, fire_recv)
        } else {
            let old_send = self.cnt7_send_irq_en;
            let old_recv = self.cnt7_recv_irq_en;
            if clear_send {
                self.fifo_7to9.clear();
            }
            if clear_err {
                self.cnt7_err = false;
            }
            self.cnt7_send_irq_en = new_send_irq;
            self.cnt7_recv_irq_en = new_recv_irq;
            self.cnt7_enable = new_en;
            let fire_send = !old_send && new_send_irq && self.fifo_7to9.is_empty();
            let fire_recv = !old_recv && new_recv_irq && !self.fifo_9to7.is_empty();
            (fire_send, fire_recv)
        }
    }

    /// Returns true if remote CPU should receive IPC_FIFO_RECV_NOT_EMPTY IRQ (bit 18).
    pub fn send(&mut self, is_arm9: bool, val: u32) -> bool {
        if is_arm9 {
            if !self.cnt9_enable {
                return false;
            }
            if self.fifo_9to7.len() >= 16 {
                self.cnt9_err = true;
                return false;
            }
            let was_empty = self.fifo_9to7.is_empty();
            self.fifo_9to7.push_back(val);
            was_empty && self.cnt7_recv_irq_en
        } else {
            if !self.cnt7_enable {
                return false;
            }
            if self.fifo_7to9.len() >= 16 {
                self.cnt7_err = true;
                return false;
            }
            let was_empty = self.fifo_7to9.is_empty();
            self.fifo_7to9.push_back(val);
            was_empty && self.cnt9_recv_irq_en
        }
    }

    /// Returns `(value, fire_remote_send_empty_irq)`.
    pub fn recv(&mut self, is_arm9: bool) -> (u32, bool) {
        if is_arm9 {
            if !self.cnt9_enable {
                return (self.fifo_7to9.front().copied().unwrap_or(self.last_read_9), false);
            }
            if let Some(v) = self.fifo_7to9.pop_front() {
                self.last_read_9 = v;
                let now_empty = self.fifo_7to9.is_empty();
                (v, now_empty && self.cnt7_send_irq_en)
            } else {
                self.cnt9_err = true;
                (self.last_read_9, false)
            }
        } else {
            if !self.cnt7_enable {
                return (self.fifo_9to7.front().copied().unwrap_or(self.last_read_7), false);
            }
            if let Some(v) = self.fifo_9to7.pop_front() {
                self.last_read_7 = v;
                let now_empty = self.fifo_9to7.is_empty();
                (v, now_empty && self.cnt9_send_irq_en)
            } else {
                self.cnt7_err = true;
                (self.last_read_7, false)
            }
        }
    }
}
