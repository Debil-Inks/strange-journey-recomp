pub const FIRMWARE_SIZE: usize = 256 * 1024;

#[derive(Debug, Clone)]
pub struct SpiBus {
    pub spicnt: u16,
    pub spidata: u8,

    // Firmware Flash (256KB)
    pub firmware: Vec<u8>,
    pub fw_cmd: u8,
    pub fw_pos: u32,
    pub fw_addr: u32,

    // PMIC
    pub pmic_regs: [u8; 8],
    pub pmic_reg: usize,
    pub pmic_pos: u32,
    pub pmic_read: bool,

    // TSC2046 Touchscreen
    pub touch_x: u16,
    pub touch_y: u16,
    pub touch_down: bool,
    pub tsc_val: u16,
    pub tsc_byte: u8,
}

impl Default for SpiBus {
    fn default() -> Self {
        Self::new()
    }
}

pub fn crc16_modbus(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in data {
        crc ^= b as u16;
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xA001;
            } else {
                crc >>= 1;
            }
        }
    }
    crc
}

pub fn build_firmware() -> Vec<u8> {
    let mut fw = vec![0u8; FIRMWARE_SIZE];

    // User settings offset at 0x0020 (in 8-byte units): 0x3FE00 / 8 = 0x7FC0
    fw[0x20] = 0xC0;
    fw[0x21] = 0x7F;

    // Build user settings at 0x3FE00 and copy to 0x3FF00
    let mut user = [0u8; 0x100];
    user[0x00] = 5; // version
    user[0x02] = 1; // favorite color (brown/blue)
    user[0x03] = 1; // birthday month
    user[0x04] = 1; // birthday day
    // Nickname "PLAYER" in UTF-16LE at 0x06
    for (i, ch) in "PLAYER".encode_utf16().enumerate() {
        user[0x06 + i * 2] = ch as u8;
        user[0x06 + i * 2 + 1] = (ch >> 8) as u8;
    }
    user[0x1A] = 6; // nickname length

    // Touch calibration: exact 1:1 mapping (ADC = screen * 16)
    // adc_x1=0, adc_y1=0, scr_x1=0, scr_y1=0
    // adc_x2=255*16=0x0FF0, adc_y2=191*16=0x0BF0, scr_x2=255, scr_y2=191
    let write_u16 = |buf: &mut [u8], off: usize, v: u16| {
        buf[off] = v as u8;
        buf[off + 1] = (v >> 8) as u8;
    };
    write_u16(&mut user, 0x58, 0x0000); // adc_x1
    write_u16(&mut user, 0x5A, 0x0000); // adc_y1
    user[0x5C] = 0; // scr_x1
    user[0x5D] = 0; // scr_y1
    write_u16(&mut user, 0x5E, 255 * 16); // adc_x2
    write_u16(&mut user, 0x60, 191 * 16); // adc_y2
    user[0x62] = 255; // scr_x2
    user[0x63] = 191; // scr_y2

    // Language = English (1)
    write_u16(&mut user, 0x64, 0x0001);

    // Update counter
    write_u16(&mut user, 0x70, 0x0001);

    // CRC16 over 0x00..0x70 stored at 0x72
    let crc = crc16_modbus(&user[0..0x70]);
    write_u16(&mut user, 0x72, crc);

    fw[0x3FE00..0x3FF00].copy_from_slice(&user);
    fw[0x3FF00..0x40000].copy_from_slice(&user);
    fw
}

impl SpiBus {
    pub fn new() -> Self {
        Self {
            spicnt: 0,
            spidata: 0,
            firmware: build_firmware(),
            fw_cmd: 0,
            fw_pos: 0,
            fw_addr: 0,
            pmic_regs: [0x0D, 0, 0, 0, 0, 0, 0, 0],
            pmic_reg: 0,
            pmic_pos: 0,
            pmic_read: false,
            touch_x: 0,
            touch_y: 0,
            touch_down: false,
            tsc_val: 0,
            tsc_byte: 0,
        }
    }

    pub fn read_cnt(&self) -> u16 {
        self.spicnt & !(1 << 7) // not busy
    }

    pub fn write_cnt(&mut self, val: u16) {
        let was_en = (self.spicnt & (1 << 15)) != 0;
        let now_en = (val & (1 << 15)) != 0;
        self.spicnt = val & 0xCF03;
        // On NDS hardware, clearing bit 11 (HOLD) releases CS after the next SPIDATA
        // transfer completes (already handled in write_data). Only reset if disabled.
        if was_en && !now_en {
            self.fw_pos = 0;
            self.pmic_pos = 0;
            self.pmic_read = false;
        }
    }

    pub fn read_data(&self) -> u8 {
        self.spidata
    }

    /// Writes SPIDATA. Returns true if SPI IRQ (ARM7 bit 23) should fire.
    pub fn write_data(&mut self, val: u8) -> bool {
        if (self.spicnt & (1 << 15)) == 0 {
            return false;
        }
        let dev = (self.spicnt >> 8) & 3;
        let hold = (self.spicnt & (1 << 11)) != 0;

        match dev {
            0 => {
                // PMIC: command byte carries register index in bits 0..2 and R/W direction in bit 7 (1 = read, 0 = write)
                if self.pmic_pos == 0 {
                    self.pmic_reg = (val & 7) as usize;
                    self.pmic_read = (val & 0x80) != 0;
                    self.spidata = 0;
                    self.pmic_pos = 1;
                } else {
                    if self.pmic_read {
                        self.spidata = self.pmic_regs[self.pmic_reg];
                    } else {
                        self.pmic_regs[self.pmic_reg] = val;
                        self.spidata = 0;
                    }
                    self.pmic_pos += 1;
                }
                if !hold {
                    self.pmic_pos = 0;
                    self.pmic_read = false;
                }
            }
            1 => {
                // Firmware Flash
                if self.fw_pos == 0 {
                    self.fw_cmd = val;
                    self.fw_addr = 0;
                    self.spidata = 0;
                    self.fw_pos = 1;
                } else {
                    match self.fw_cmd {
                        0x05 => self.spidata = 0x00, // RDSR
                        0x9F => {
                            self.spidata = match self.fw_pos {
                                1 => 0x20,
                                2 => 0x40,
                                3 => 0x12,
                                _ => 0,
                            };
                        }
                        0x03 => {
                            if self.fw_pos <= 3 {
                                self.fw_addr = (self.fw_addr << 8) | (val as u32);
                                self.spidata = 0;
                            } else {
                                let idx = (self.fw_addr as usize) % self.firmware.len();
                                self.spidata = self.firmware[idx];
                                self.fw_addr = self.fw_addr.wrapping_add(1);
                            }
                        }
                        _ => self.spidata = 0,
                    }
                    self.fw_pos += 1;
                }
                if !hold {
                    self.fw_pos = 0;
                }
            }
            2 => {
                // TSC2046 Touchscreen
                if (val & 0x80) != 0 {
                    let channel = (val >> 4) & 7;
                    self.tsc_val = match channel {
                        1 => {
                            // Touch Y
                            if self.touch_down {
                                (self.touch_y.min(191) * 16) << 3
                            } else {
                                0x0FFF << 3
                            }
                        }
                        5 => {
                            // Touch X
                            if self.touch_down {
                                (self.touch_x.min(255) * 16) << 3
                            } else {
                                0
                            }
                        }
                        _ => 0x0800 << 3,
                    };
                    self.tsc_byte = 0;
                    self.spidata = 0;
                } else {
                    if self.tsc_byte == 0 {
                        self.spidata = (self.tsc_val >> 8) as u8;
                        self.tsc_byte = 1;
                    } else {
                        self.spidata = self.tsc_val as u8;
                        self.tsc_byte = 0;
                    }
                }
            }
            _ => {
                self.spidata = 0;
            }
        }

        (self.spicnt & (1 << 14)) != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pmic_read_and_write_protocol() {
        let mut spi = SpiBus::new();
        // Enable SPI, device 0 (PMIC), HOLD=1
        spi.write_cnt((1 << 15) | (1 << 11));
        // Write 0x85 to PMIC register 2 (bit 7 = 0 on command byte)
        spi.write_data(0x02);
        spi.write_cnt(1 << 15); // release HOLD on second byte
        spi.write_data(0x85);
        assert_eq!(spi.pmic_regs[2], 0x85);

        // Read back PMIC register 2 (bit 7 = 1 on command byte, dummy 0x00 data byte)
        spi.write_cnt((1 << 15) | (1 << 11));
        spi.write_data(0x80 | 0x02);
        spi.write_cnt(1 << 15);
        spi.write_data(0x00);
        assert_eq!(spi.read_data(), 0x85);
        assert_eq!(spi.pmic_regs[2], 0x85, "Reading PMIC register must not overwrite it");
    }
}
