use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone)]
pub struct Rtc {
    pub reg: u8,
    pub cs: bool,
    pub sck: bool,
    pub sio: bool,

    pub bit_count: u8,
    pub cur_byte: u8,
    pub cmd: u8,
    pub cmd_received: bool,
    pub data_buf: [u8; 7],
    pub data_idx: usize,
    pub data_len: usize,
    pub reading: bool,

    pub status1: u8,
    pub status2: u8,
}

impl Default for Rtc {
    fn default() -> Self {
        Self::new()
    }
}

fn to_bcd(v: u8) -> u8 {
    ((v / 10) << 4) | (v % 10)
}

fn host_datetime_bcd() -> [u8; 7] {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let sec = (secs % 60) as u8;
    let min = ((secs / 60) % 60) as u8;
    let hour = ((secs / 3600) % 24) as u8;
    let days = (secs / 86400) as i64;
    let dow = ((days + 4) % 7) as u8; // 1970-01-01 was Thursday (4)

    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm)
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u8;
    let year = (y + if m <= 2 { 1 } else { 0 }) as i32;
    let yr2 = ((year - 2000).clamp(0, 99)) as u8;

    [
        to_bcd(yr2),
        to_bcd(m),
        to_bcd(d),
        to_bcd(dow),
        to_bcd(hour) | if hour >= 12 { 0x40 } else { 0 },
        to_bcd(min),
        to_bcd(sec),
    ]
}

impl Rtc {
    pub fn new() -> Self {
        Self {
            reg: 0,
            cs: false,
            sck: false,
            sio: false,
            bit_count: 0,
            cur_byte: 0,
            cmd: 0,
            cmd_received: false,
            data_buf: [0; 7],
            data_idx: 0,
            data_len: 0,
            reading: false,
            status1: 0x02, // 24-hour mode
            status2: 0x00,
        }
    }

    pub fn read(&self) -> u8 {
        (self.reg & !1) | (if self.sio { 1 } else { 0 })
    }

    pub fn write(&mut self, val: u8) {
        let new_cs = (val & 0x04) != 0;
        let new_sck = (val & 0x02) != 0;
        let new_sio = (val & 0x01) != 0;
        let sio_out = (val & 0x10) != 0;

        if !self.cs && new_cs {
            // CS rising edge: start transaction
            self.bit_count = 0;
            self.cur_byte = 0;
            self.cmd_received = false;
            self.data_idx = 0;
            self.data_len = 0;
            self.reading = false;
        } else if self.cs && new_cs {
            if !self.sck && new_sck {
                // SCK rising edge
                if !self.cmd_received {
                    if sio_out {
                        self.cur_byte = (self.cur_byte << 1) | (if new_sio { 1 } else { 0 });
                    }
                    self.bit_count += 1;
                    if self.bit_count == 8 {
                        self.bit_count = 0;
                        self.cmd = self.cur_byte;
                        self.cmd_received = true;
                        self.handle_command();
                    }
                } else if self.reading {
                    if self.data_idx < self.data_len {
                        let bit = (self.data_buf[self.data_idx] >> self.bit_count) & 1;
                        self.sio = bit != 0;
                    } else {
                        self.sio = false;
                    }
                    self.bit_count += 1;
                    if self.bit_count == 8 {
                        self.bit_count = 0;
                        self.data_idx += 1;
                    }
                } else {
                    if sio_out {
                        self.cur_byte |= (if new_sio { 1 } else { 0 }) << self.bit_count;
                    }
                    self.bit_count += 1;
                    if self.bit_count == 8 {
                        self.bit_count = 0;
                        self.handle_write_byte(self.cur_byte);
                        self.cur_byte = 0;
                    }
                }
            }
        }

        self.cs = new_cs;
        self.sck = new_sck;
        if sio_out {
            self.sio = new_sio;
        }
        self.reg = val;
    }

    fn handle_command(&mut self) {
        // Command format: 0110 CCC R (MSB first)
        if (self.cmd & 0xF0) != 0x60 {
            self.reading = false;
            self.data_idx = 0;
            self.data_len = 0;
            return;
        }
        let reg_id = (self.cmd >> 1) & 7;
        self.reading = (self.cmd & 1) != 0;
        self.data_idx = 0;

        if self.reading {
            match reg_id {
                0 => {
                    self.data_buf[0] = self.status1;
                    self.data_len = 1;
                }
                1 => {
                    self.data_buf[0] = self.status2;
                    self.data_len = 1;
                }
                2 => {
                    self.data_buf = host_datetime_bcd();
                    self.data_len = 7;
                }
                3 => {
                    let dt = host_datetime_bcd();
                    self.data_buf[0] = dt[4];
                    self.data_buf[1] = dt[5];
                    self.data_buf[2] = dt[6];
                    self.data_len = 3;
                }
                _ => {
                    self.data_buf = [0; 7];
                    self.data_len = 1;
                }
            }
        }
    }

    fn handle_write_byte(&mut self, byte: u8) {
        if (self.cmd & 0xF0) != 0x60 {
            return;
        }
        let reg_id = (self.cmd >> 1) & 7;
        match reg_id {
            0 => {
                if (byte & 0x01) != 0 {
                    // RESET bit restores power-on defaults
                    self.status1 = 0x02;
                    self.status2 = 0x00;
                } else {
                    self.status1 = byte & 0x0E;
                }
            }
            1 => self.status2 = byte,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send_byte_msb(rtc: &mut Rtc, byte: u8) {
        for bit in (0..8).rev() {
            let b = (byte >> bit) & 1;
            rtc.write(0x14 | b); // CS=1, SCK=0, SIO_OUT=1
            rtc.write(0x16 | b); // CS=1, SCK=1, SIO_OUT=1
        }
    }

    fn send_byte_lsb(rtc: &mut Rtc, byte: u8) {
        for bit in 0..8 {
            let b = (byte >> bit) & 1;
            rtc.write(0x14 | b);
            rtc.write(0x16 | b);
        }
    }

    #[test]
    fn test_rtc_prefix_validation_and_reset() {
        let mut rtc = Rtc::new();
        rtc.status2 = 0xAA;

        // Invalid prefix 0x00 should be ignored
        rtc.write(0x00);
        rtc.write(0x04);
        send_byte_msb(&mut rtc, 0x01);
        assert_eq!(rtc.data_len, 0);

        // Write Status1 with RESET bit (0x01) -> resets status2 to 0
        rtc.write(0x00);
        rtc.write(0x04);
        send_byte_msb(&mut rtc, 0x60); // write reg 0
        send_byte_lsb(&mut rtc, 0x01); // RESET=1
        assert_eq!(rtc.status1, 0x02);
        assert_eq!(rtc.status2, 0x00);
    }
}
