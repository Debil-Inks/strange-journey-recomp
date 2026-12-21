use std::fs;
use std::path::PathBuf;

pub const SAVE_SIZE: usize = 64 * 1024; // 64KB (512Kbit) EEPROM (ST M95512)

#[derive(Debug, Clone)]
pub struct Gamecard {
    pub rom: Vec<u8>,
    pub save_path: Option<PathBuf>,
    pub save_data: Vec<u8>,
    pub save_dirty: bool,

    // AUXSPICNT (0x040001A0) & AUXSPIDATA (0x040001A2)
    pub auxspicnt: u16,
    pub auxspidata: u8,

    // ROMCTRL (0x040001A4) & Command (0x040001A8..0x040001AF)
    pub romctrl: u32,
    pub cmd: [u8; 8],

    // Active ROM read transfer
    pub data_buf: Vec<u32>,
    pub data_pos: usize,
    pub transfer_active: bool,
    pub transfer_irq_pending: bool,

    // AUXSPI Flash/EEPROM state machine
    pub spi_cmd: u8,
    pub spi_pos: u32,
    pub spi_addr: u32,
    pub spi_write_enable: bool,
}

impl Gamecard {
    pub fn new(rom: Vec<u8>, save_path: Option<PathBuf>) -> Self {
        let mut save_data = vec![0xFFu8; SAVE_SIZE];
        if let Some(ref p) = save_path {
            if let Ok(bytes) = fs::read(p) {
                let len = bytes.len().min(SAVE_SIZE);
                save_data[..len].copy_from_slice(&bytes[..len]);
            }
        }
        Self {
            rom,
            save_path,
            save_data,
            save_dirty: false,
            auxspicnt: 0,
            auxspidata: 0,
            romctrl: 0,
            cmd: [0; 8],
            data_buf: Vec::new(),
            data_pos: 0,
            transfer_active: false,
            transfer_irq_pending: false,
            spi_cmd: 0,
            spi_pos: 0,
            spi_addr: 0,
            spi_write_enable: false,
        }
    }

    pub fn flush_save(&mut self) {
        if !self.save_dirty {
            return;
        }
        let Some(ref path) = self.save_path else {
            self.save_dirty = false;
            return;
        };
        let mut tmp_os = path.as_os_str().to_os_string();
        tmp_os.push(".tmp");
        let tmp_path = PathBuf::from(tmp_os);
        match fs::write(&tmp_path, &self.save_data) {
            Ok(()) => match fs::rename(&tmp_path, path) {
                Ok(()) => {
                    self.save_dirty = false;
                }
                Err(e) => {
                    // Fallback on platforms where rename does not overwrite an existing target
                    if let Err(e2) = fs::write(path, &self.save_data) {
                        eprintln!(
                            "[Save] Failed to persist '{}' (rename: {}, direct: {})",
                            path.display(),
                            e,
                            e2
                        );
                    } else {
                        let _ = fs::remove_file(&tmp_path);
                        self.save_dirty = false;
                    }
                }
            },
            Err(e) => {
                eprintln!("[Save] Failed to write temp save '{}': {}", tmp_path.display(), e);
            }
        }
    }

    pub fn read_auxspicnt(&self) -> u16 {
        self.auxspicnt & !(1 << 7) // never busy
    }

    pub fn write_auxspicnt(&mut self, val: u16) {
        let was_spi = (self.auxspicnt & 0xA000) == 0xA000;
        let now_spi = (val & 0xA000) == 0xA000;
        self.auxspicnt = val & 0xE07F;
        // On NDS hardware, clearing bit 6 (HOLD) only releases CS AFTER the next
        // AUXSPIDATA transfer finishes (handled in write_auxspidata). Only reset
        // immediately if SPI mode or slot enable is turned off.
        if was_spi && !now_spi {
            if self.spi_cmd == 0x02 || self.spi_cmd == 0x0A {
                self.spi_write_enable = false;
            }
            self.spi_cmd = 0;
            self.spi_pos = 0;
            self.flush_save();
        }
    }

    pub fn read_auxspidata(&self) -> u8 {
        self.auxspidata
    }

    pub fn write_auxspidata(&mut self, val: u8) {
        let hold = (self.auxspicnt & (1 << 6)) != 0;
        if self.spi_pos == 0 {
            self.spi_cmd = val;
            self.spi_addr = 0;
            self.auxspidata = 0;
            if crate::trace_enabled() {
                eprintln!("[AUXSPI] cmd=0x{:02X} hold={}", val, hold);
            }
            match val {
                0x06 => self.spi_write_enable = true,  // WREN
                0x04 => self.spi_write_enable = false, // WRDI
                _ => {}
            }
            self.spi_pos = 1;
        } else {
            match self.spi_cmd {
                0x05 => {
                    // RDSR
                    self.auxspidata = if self.spi_write_enable { 0x02 } else { 0x00 };
                }
                0x01 => {
                    // WRSR (1 status byte)
                    self.auxspidata = 0;
                }
                0x9F => {
                    // RDID (not implemented on EEPROM)
                    self.auxspidata = 0xFF;
                }
                0x03 => {
                    // READ (2-byte address for 64KB EEPROM)
                    if self.spi_pos <= 2 {
                        self.spi_addr = (self.spi_addr << 8) | (val as u32);
                        self.auxspidata = 0;
                    } else {
                        let idx = (self.spi_addr as usize) & (SAVE_SIZE - 1);
                        self.auxspidata = self.save_data[idx];
                        self.spi_addr = self.spi_addr.wrapping_add(1) & (SAVE_SIZE as u32 - 1);
                    }
                }
                0x02 | 0x0A => {
                    // WRITE (2-byte address, 128-byte page wrap)
                    if self.spi_pos <= 2 {
                        self.spi_addr = (self.spi_addr << 8) | (val as u32);
                        self.auxspidata = 0;
                    } else if self.spi_write_enable {
                        let idx = (self.spi_addr as usize) & (SAVE_SIZE - 1);
                        self.save_data[idx] = val;
                        self.save_dirty = true;
                        self.spi_addr = (self.spi_addr & !0x7F) | ((self.spi_addr + 1) & 0x7F);
                    }
                }
                _ => {
                    self.auxspidata = 0;
                }
            }
            self.spi_pos += 1;
        }

        if !hold {
            if self.spi_cmd == 0x02 || self.spi_cmd == 0x0A {
                self.spi_write_enable = false;
            }
            self.spi_cmd = 0;
            self.spi_pos = 0;
        }
    }

    pub fn read_romctrl(&self) -> u32 {
        let mut v = self.romctrl & !((1 << 31) | (1 << 23));
        if self.transfer_active {
            v |= 1 << 31; // busy
            if self.data_pos < self.data_buf.len() {
                v |= 1 << 23; // data ready
            }
        }
        v
    }

    pub fn write_cmd_byte(&mut self, idx: usize, val: u8) {
        if idx < 8 {
            self.cmd[idx] = val;
        }
    }

    pub fn read_cmd_byte(&self, idx: usize) -> u8 {
        if idx < 8 { self.cmd[idx] } else { 0 }
    }

    /// Writes ROMCTRL. Returns `(dma_ready, transfer_irq)`.
    pub fn write_romctrl(&mut self, val: u32) -> (bool, bool) {
        self.romctrl = val;
        if (val & (1 << 31)) == 0 {
            return (false, false);
        }

        let block_size_code = (val >> 24) & 7;
        let transfer_bytes: usize = match block_size_code {
            0 => 0,
            1..=6 => 0x100 << block_size_code,
            7 => 4,
            _ => 0,
        };
        let word_count = transfer_bytes / 4;

        self.data_buf.clear();
        self.data_pos = 0;

        let chip_id: u32 = 0x0000_7FC2; // 128MB Macronix chip ID
        match self.cmd[0] {
            0x00 => {
                // Read header
                self.fill_from_rom(0, word_count);
            }
            0x90 | 0xB8 => {
                // Get Chip ID
                for _ in 0..word_count {
                    self.data_buf.push(chip_id);
                }
            }
            0xB7 => {
                // Encrypted/Main ROM data read
                let mut addr = ((self.cmd[1] as u32) << 24)
                    | ((self.cmd[2] as u32) << 16)
                    | ((self.cmd[3] as u32) << 8)
                    | (self.cmd[4] as u32);
                if addr < 0x8000 {
                    addr = 0x8000 | (addr & 0x1FF);
                }
                self.fill_from_rom(addr as usize, word_count);
            }
            0x9F => {
                // Dummy read (0xFF)
                for _ in 0..word_count {
                    self.data_buf.push(0xFFFF_FFFF);
                }
            }
            0x3C => {
                // Activate KEY1 / nop
                for _ in 0..word_count {
                    self.data_buf.push(0xFFFF_FFFF);
                }
            }
            _ => {
                for _ in 0..word_count {
                    self.data_buf.push(0xFFFF_FFFF);
                }
            }
        }

        if word_count == 0 {
            self.transfer_active = false;
            let irq = (self.auxspicnt & (1 << 14)) != 0;
            (false, irq)
        } else {
            self.transfer_active = true;
            (true, false)
        }
    }

    fn fill_from_rom(&mut self, offset: usize, word_count: usize) {
        self.data_buf.reserve(word_count);
        for i in 0..word_count {
            let pos = offset + i * 4;
            let w = if pos + 4 <= self.rom.len() {
                u32::from_le_bytes(self.rom[pos..pos + 4].try_into().unwrap())
            } else {
                0xFFFF_FFFF
            };
            self.data_buf.push(w);
        }
    }

    /// Reads one 32-bit word from `0x04100010`. Returns `(word, transfer_complete_irq)`.
    pub fn read_data(&mut self) -> (u32, bool) {
        if !self.transfer_active || self.data_pos >= self.data_buf.len() {
            return (0xFFFF_FFFF, false);
        }
        let w = self.data_buf[self.data_pos];
        self.data_pos += 1;
        if self.data_pos >= self.data_buf.len() {
            self.transfer_active = false;
            let irq = (self.auxspicnt & (1 << 14)) != 0;
            (w, irq)
        } else {
            (w, false)
        }
    }
}

impl Drop for Gamecard {
    fn drop(&mut self) {
        self.flush_save();
    }
}
