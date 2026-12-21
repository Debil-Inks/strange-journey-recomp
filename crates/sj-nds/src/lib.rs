pub mod blz;

use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct NdsHeader {
    pub title: String,
    pub game_code: String,
    pub maker_code: String,
    pub unit_code: u8,
    pub arm9_rom_offset: u32,
    pub arm9_entry: u32,
    pub arm9_ram_addr: u32,
    pub arm9_size: u32,
    pub arm7_rom_offset: u32,
    pub arm7_entry: u32,
    pub arm7_ram_addr: u32,
    pub arm7_size: u32,
    pub fnt_offset: u32,
    pub fnt_size: u32,
    pub fat_offset: u32,
    pub fat_size: u32,
    pub ov9_offset: u32,
    pub ov9_size: u32,
    pub ov7_offset: u32,
    pub ov7_size: u32,
    pub header_size: u32,
    pub total_used_rom_size: u32,
    pub raw_header: [u8; 0x200],
}

#[derive(Debug, Clone)]
pub struct ModuleParams {
    pub autoload_list_start: u32,
    pub autoload_list_end: u32,
    pub autoload_start: u32,
    pub static_bss_start: u32,
    pub static_bss_end: u32,
    pub compressed_static_end: u32,
    pub sdk_version: u32,
}

#[derive(Debug, Clone)]
pub struct AutoloadBlock {
    pub load_addr: u32,
    pub size: u32,
    pub bss_size: u32,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct OverlayImage {
    pub id: u32,
    pub ram_addr: u32,
    pub ram_size: u32,
    pub bss_size: u32,
    pub static_init_start: u32,
    pub static_init_end: u32,
    pub file_id: u32,
    pub flags: u32,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct NdsRom {
    pub raw: Vec<u8>,
    pub sha256: String,
    pub header: NdsHeader,
    pub arm9_module_params: Option<ModuleParams>,
    pub arm9_static: Vec<u8>,
    pub arm9_autoloads: Vec<AutoloadBlock>,
    pub arm9_overlays: Vec<OverlayImage>,
    pub arm7_raw: Vec<u8>,
    pub arm7_autoloads: Vec<AutoloadBlock>,
}

fn r32(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(b[off..off + 4].try_into().unwrap())
}

impl NdsRom {
    pub fn from_file(path: &Path) -> Result<Self, String> {
        let raw = fs::read(path).map_err(|e| format!("Failed to read ROM {}: {}", path.display(), e))?;
        Self::from_bytes(raw)
    }

    pub fn from_bytes(raw: Vec<u8>) -> Result<Self, String> {
        if raw.len() < 0x200 {
            return Err(format!("ROM too small: {} bytes", raw.len()));
        }

        let mut hasher = Sha256::new();
        hasher.update(&raw);
        let sha256 = format!("{:x}", hasher.finalize());

        let mut raw_header = [0u8; 0x200];
        raw_header.copy_from_slice(&raw[..0x200]);

        let title = String::from_utf8_lossy(&raw[0..12])
            .trim_end_matches('\0')
            .to_string();
        let game_code = String::from_utf8_lossy(&raw[12..16]).to_string();
        let maker_code = String::from_utf8_lossy(&raw[16..18]).to_string();

        let header = NdsHeader {
            title,
            game_code,
            maker_code,
            unit_code: raw[0x12],
            arm9_rom_offset: r32(&raw, 0x20),
            arm9_entry: r32(&raw, 0x24),
            arm9_ram_addr: r32(&raw, 0x28),
            arm9_size: r32(&raw, 0x2C),
            arm7_rom_offset: r32(&raw, 0x30),
            arm7_entry: r32(&raw, 0x34),
            arm7_ram_addr: r32(&raw, 0x38),
            arm7_size: r32(&raw, 0x3C),
            fnt_offset: r32(&raw, 0x40),
            fnt_size: r32(&raw, 0x44),
            fat_offset: r32(&raw, 0x48),
            fat_size: r32(&raw, 0x4C),
            ov9_offset: r32(&raw, 0x50),
            ov9_size: r32(&raw, 0x54),
            ov7_offset: r32(&raw, 0x58),
            ov7_size: r32(&raw, 0x5C),
            header_size: r32(&raw, 0x84),
            total_used_rom_size: r32(&raw, 0x80),
            raw_header,
        };

        // Extract ARM9 raw slice
        let a9_start = header.arm9_rom_offset as usize;
        let a9_end = a9_start
            .checked_add(header.arm9_size as usize)
            .ok_or_else(|| "ARM9 range overflow".to_string())?;
        if a9_end > raw.len() {
            return Err("ARM9 range out of bounds".to_string());
        }
        let arm9_raw = &raw[a9_start..a9_end];

        // Parse NitroFooter (12 bytes right after ARM9 in ROM)
        let mut arm9_module_params = None;
        if a9_end.checked_add(12).map_or(false, |e| e <= raw.len()) && r32(&raw, a9_end) == 0xDEC0_0621 {
            let params_off = r32(&raw, a9_end + 4) as usize;
            if params_off.checked_add(0x1C).map_or(false, |e| e <= arm9_raw.len()) {
                arm9_module_params = Some(ModuleParams {
                    autoload_list_start: r32(arm9_raw, params_off),
                    autoload_list_end: r32(arm9_raw, params_off + 4),
                    autoload_start: r32(arm9_raw, params_off + 8),
                    static_bss_start: r32(arm9_raw, params_off + 12),
                    static_bss_end: r32(arm9_raw, params_off + 16),
                    compressed_static_end: r32(arm9_raw, params_off + 20),
                    sdk_version: r32(arm9_raw, params_off + 24),
                });
            }
        }

        // Decompress ARM9 if compressed_static_end != 0
        let arm9_decompressed = if let Some(ref mp) = arm9_module_params {
            if mp.compressed_static_end != 0 {
                let comp_end = mp
                    .compressed_static_end
                    .checked_sub(header.arm9_ram_addr)
                    .ok_or_else(|| "Invalid ARM9 compressed_static_end".to_string())?
                    as usize;
                if comp_end > arm9_raw.len() {
                    return Err(format!(
                        "ARM9 compressed_static_end out of bounds: 0x{:X} > 0x{:X}",
                        comp_end,
                        arm9_raw.len()
                    ));
                }
                let mut decomp = blz::decompress_blz(&arm9_raw[..comp_end])?;
                if comp_end < arm9_raw.len() {
                    decomp.extend_from_slice(&arm9_raw[comp_end..]);
                }
                decomp
            } else {
                arm9_raw.to_vec()
            }
        } else {
            arm9_raw.to_vec()
        };

        // Extract ARM9 autoload blocks (ITCM, DTCM, etc.)
        let mut arm9_autoloads = Vec::new();
        let mut arm9_static = arm9_decompressed.clone();
        if let Some(ref mp) = arm9_module_params {
            if mp.autoload_list_end > mp.autoload_list_start {
                if let (Some(ls), Some(le), Some(ast)) = (
                    mp.autoload_list_start.checked_sub(header.arm9_ram_addr),
                    mp.autoload_list_end.checked_sub(header.arm9_ram_addr),
                    mp.autoload_start.checked_sub(header.arm9_ram_addr),
                ) {
                    let list_start = ls as usize;
                    let list_end = le as usize;
                    let static_len = ast as usize;
                    let mut data_cursor = static_len;
                    if list_end <= arm9_decompressed.len() {
                        let mut p = list_start;
                        while p + 12 <= list_end {
                            let load_addr = r32(&arm9_decompressed, p);
                            let size = r32(&arm9_decompressed, p + 4);
                            let bss_size = r32(&arm9_decompressed, p + 8);
                            let Some(end_cursor) = data_cursor.checked_add(size as usize) else {
                                return Err("ARM9 autoload size overflow".to_string());
                            };
                            if end_cursor <= arm9_decompressed.len() {
                                arm9_autoloads.push(AutoloadBlock {
                                    load_addr,
                                    size,
                                    bss_size,
                                    data: arm9_decompressed[data_cursor..end_cursor].to_vec(),
                                });
                            }
                            data_cursor = end_cursor;
                            p += 12;
                        }
                        if static_len <= arm9_decompressed.len() {
                            arm9_static = arm9_decompressed[..static_len].to_vec();
                        }
                    }
                }
            }
        }

        // Extract ARM9 overlays
        let mut arm9_overlays = Vec::new();
        let ov9_count = (header.ov9_size / 32) as usize;
        for i in 0..ov9_count {
            let off = (header.ov9_offset as usize)
                .checked_add(i * 32)
                .ok_or_else(|| "OV9 table offset overflow".to_string())?;
            if off.checked_add(32).map_or(true, |e| e > raw.len()) {
                return Err(format!("OV9 table entry {} out of bounds", i));
            }
            let id = r32(&raw, off);
            let ram_addr = r32(&raw, off + 4);
            let ram_size = r32(&raw, off + 8);
            let bss_size = r32(&raw, off + 12);
            let static_init_start = r32(&raw, off + 16);
            let static_init_end = r32(&raw, off + 20);
            let file_id = r32(&raw, off + 24);
            let flags = r32(&raw, off + 28);

            let fat_entry = (header.fat_offset as usize)
                .checked_add((file_id as usize).saturating_mul(8))
                .ok_or_else(|| format!("OV9 {} FAT offset overflow", id))?;
            if fat_entry.checked_add(8).map_or(true, |e| e > raw.len()) {
                return Err(format!("OV9 {} FAT entry out of bounds", id));
            }
            let f_start = r32(&raw, fat_entry) as usize;
            let f_end = r32(&raw, fat_entry + 4) as usize;
            if f_start > f_end || f_end > raw.len() {
                return Err(format!("OV9 {} file range out of bounds", id));
            }
            let ov_raw = &raw[f_start..f_end];

            let data = if (flags & 0x0100_0000) != 0 {
                let comp_sz = (flags & 0x00FF_FFFF) as usize;
                if comp_sz > ov_raw.len() {
                    return Err(format!("OV9 {} compressed size out of bounds", id));
                }
                let mut decomp = blz::decompress_blz(&ov_raw[..comp_sz])?;
                if comp_sz < ov_raw.len() {
                    decomp.extend_from_slice(&ov_raw[comp_sz..]);
                }
                decomp
            } else {
                ov_raw.to_vec()
            };

            arm9_overlays.push(OverlayImage {
                id,
                ram_addr,
                ram_size,
                bss_size,
                static_init_start,
                static_init_end,
                file_id,
                flags,
                data,
            });
        }

        // Extract ARM7 raw binary
        let a7_start = header.arm7_rom_offset as usize;
        let a7_end = a7_start
            .checked_add(header.arm7_size as usize)
            .ok_or_else(|| "ARM7 range overflow".to_string())?;
        if a7_end > raw.len() {
            return Err("ARM7 range out of bounds".to_string());
        }
        let arm7_raw = raw[a7_start..a7_end].to_vec();

        // Check for ARM7 NitroSDK autoload table (usually referenced by ARM7 _start)
        let mut arm7_autoloads = Vec::new();
        // Scan first 0x1000 bytes of ARM7 for autoload list pattern (load_addr in 0x037F8000..0x03810000)
        // NitroSDK ARM7 stores [autoload_list_start, autoload_list_end, autoload_start] in a literal pool near _start
        for off in (0..arm7_raw.len().min(0x400)).step_by(4) {
            if off + 12 <= arm7_raw.len() {
                let s = r32(&arm7_raw, off);
                let e = r32(&arm7_raw, off + 4);
                let d = r32(&arm7_raw, off + 8);
                let base = header.arm7_ram_addr;
                let limit = base + header.arm7_size;
                if s >= base && e > s && e <= limit && (e - s) % 12 == 0 && (e - s) <= 48 && d >= base && d < limit {
                    let ls = (s - base) as usize;
                    let le = (e - base) as usize;
                    let mut cursor = (d - base) as usize;
                    let mut valid = true;
                    let mut blocks = Vec::new();
                    let mut p = ls;
                    while p + 12 <= le {
                        let la = r32(&arm7_raw, p);
                        let sz = r32(&arm7_raw, p + 4);
                        let bss = r32(&arm7_raw, p + 8);
                        let valid_la = (la >= 0x0200_0000 && la < 0x0280_0000)
                            || (la >= 0x037F_8000 && la < 0x0381_0000);
                        if valid_la && cursor + sz as usize <= arm7_raw.len() {
                            blocks.push(AutoloadBlock {
                                load_addr: la,
                                size: sz,
                                bss_size: bss,
                                data: arm7_raw[cursor..cursor + sz as usize].to_vec(),
                            });
                            cursor += sz as usize;
                        } else {
                            valid = false;
                            break;
                        }
                        p += 12;
                    }
                    if valid && !blocks.is_empty() {
                        arm7_autoloads = blocks;
                        break;
                    }
                }
            }
        }

        Ok(Self {
            raw,
            sha256,
            header,
            arm9_module_params,
            arm9_static,
            arm9_autoloads,
            arm9_overlays,
            arm7_raw,
            arm7_autoloads,
        })
    }

    pub fn read_rom(&self, addr: u32, dst: &mut [u8]) {
        let len = dst.len();
        let start = addr as usize;
        if start >= self.raw.len() {
            dst.fill(0xFF);
            return;
        }
        let avail = (self.raw.len() - start).min(len);
        dst[..avail].copy_from_slice(&self.raw[start..start + avail]);
        if avail < len {
            dst[avail..].fill(0xFF);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_strange_journey_rom() {
        let rom_path = Path::new("../../Shin Megami Tensei - Strange Journey (USA).nds");
        if !rom_path.exists() {
            return;
        }
        let rom = NdsRom::from_file(rom_path).expect("ROM should parse cleanly");
        assert_eq!(rom.header.game_code, "BMTE");
        assert_eq!(rom.header.arm9_entry, 0x0200_0800);
        assert_eq!(rom.header.arm7_entry, 0x0238_0000);
        assert!(rom.arm9_module_params.is_some());
        assert_eq!(rom.arm9_autoloads.len(), 2);
        assert_eq!(rom.arm9_overlays.len(), 2);
        assert_eq!(rom.arm9_overlays[0].data.len(), rom.arm9_overlays[0].ram_size as usize);
        assert_eq!(rom.arm9_overlays[1].data.len(), rom.arm9_overlays[1].ram_size as usize);
        println!("SHA256: {}", rom.sha256);
        println!("ARM9 static size: 0x{:X}", rom.arm9_static.len());
        for (i, b) in rom.arm9_autoloads.iter().enumerate() {
            println!("ARM9 autoload[{}]: addr=0x{:08X} size=0x{:X} bss=0x{:X}", i, b.load_addr, b.size, b.bss_size);
        }
        for (i, b) in rom.arm7_autoloads.iter().enumerate() {
            println!("ARM7 autoload[{}]: addr=0x{:08X} size=0x{:X} bss=0x{:X}", i, b.load_addr, b.size, b.bss_size);
        }
    }
}
