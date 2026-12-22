//! Hybrid recursive + linear code discovery for ARM9, ITCM, OV9, and ARM7.

use crate::arm::{decode_arm, ArmInsn};
use crate::thumb::{decode_thumb, ThumbInsn};
use sj_nds::NdsRom;
use std::collections::{BTreeSet, VecDeque};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegionKind {
    Arm9Static,
    Arm9Itcm,
    Arm9Overlay(u32),
    Arm7Static,
    Arm7Autoload(usize),
}

#[derive(Debug, Clone)]
pub struct FunctionInfo {
    pub start: u32,
    pub end: u32,
    pub is_thumb: bool,
}

#[derive(Debug, Clone)]
pub struct CodeRegion {
    pub name: String,
    pub kind: RegionKind,
    pub is_arm9: bool,
    pub base_addr: u32,
    pub data: Vec<u8>,
    pub functions: Vec<FunctionInfo>,
}

impl CodeRegion {
    pub fn end_addr(&self) -> u32 {
        self.base_addr.wrapping_add(self.data.len() as u32)
    }

    pub fn contains(&self, addr: u32) -> bool {
        addr >= self.base_addr && addr < self.end_addr()
    }

    pub fn read_u16(&self, addr: u32) -> Option<u16> {
        let off = addr.checked_sub(self.base_addr)? as usize;
        if off + 2 <= self.data.len() {
            Some(u16::from_le_bytes([self.data[off], self.data[off + 1]]))
        } else {
            None
        }
    }

    pub fn read_u32(&self, addr: u32) -> Option<u32> {
        let off = addr.checked_sub(self.base_addr)? as usize;
        if off + 4 <= self.data.len() {
            Some(u32::from_le_bytes([
                self.data[off],
                self.data[off + 1],
                self.data[off + 2],
                self.data[off + 3],
            ]))
        } else {
            None
        }
    }
}

#[derive(Debug, Clone)]
pub struct AnalysisResult {
    pub regions: Vec<CodeRegion>,
}

const VIS_NONE: u8 = 0;
const VIS_ARM: u8 = 1;
const VIS_THUMB: u8 = 2;

const MAX_INSNS_PER_FN: usize = 200;

/// Analyze an NDS ROM and discover ARM9, ITCM, OV9, and ARM7 code regions.
pub fn analyze_rom(rom: &NdsRom) -> AnalysisResult {
    let mut arm9_regions = Vec::new();

    // 1. ARM9 static Main RAM
    arm9_regions.push(CodeRegion {
        name: "arm9".to_string(),
        kind: RegionKind::Arm9Static,
        is_arm9: true,
        base_addr: rom.header.arm9_ram_addr,
        data: rom.arm9_static.clone(),
        functions: Vec::new(),
    });

    // 2. ARM9 ITCM autoload (0x01FF8000.. or any autoload below 0x02000000)
    for blk in &rom.arm9_autoloads {
        if blk.load_addr < 0x0200_0000 && !blk.data.is_empty() {
            arm9_regions.push(CodeRegion {
                name: "itcm".to_string(),
                kind: RegionKind::Arm9Itcm,
                is_arm9: true,
                base_addr: blk.load_addr,
                data: blk.data.clone(),
                functions: Vec::new(),
            });
        }
    }

    // 2b. Relocated Mobiclip ITCM video-decoder kernel (copied at runtime from arm9_static to 0x01FF85C0)
    let mobi_sig = [0xBAu8, 0x05, 0x00, 0xEA, 0x00, 0x01, 0x00, 0x00, 0x9E, 0x00, 0x00, 0x00];
    if let Some(pos) = rom.arm9_static.windows(mobi_sig.len()).position(|w| w == mobi_sig) {
        let len = (0x65A0usize).min(rom.arm9_static.len() - pos);
        arm9_regions.push(CodeRegion {
            name: "itcm_mobi".to_string(),
            kind: RegionKind::Arm9Itcm,
            is_arm9: true,
            base_addr: 0x01FF_85C0,
            data: rom.arm9_static[pos..pos + len].to_vec(),
            functions: Vec::new(),
        });
    }

    // 3. ARM9 overlays
    let mut ds_protect_seeds: Vec<u32> = Vec::new();
    for ov in &rom.arm9_overlays {
        if !ov.data.is_empty() {
            let mut data = ov.data.clone();
            let extra = decrypt_ds_protect_overlay(
                ov.ram_addr,
                ov.static_init_start,
                ov.static_init_end,
                &mut data,
            );
            ds_protect_seeds.extend(extra);
            arm9_regions.push(CodeRegion {
                name: format!("ov9_{}", ov.id),
                kind: RegionKind::Arm9Overlay(ov.id),
                is_arm9: true,
                base_addr: ov.ram_addr,
                data,
                functions: Vec::new(),
            });
        }
    }

    let mut arm9_seeds: Vec<(u32, bool)> = vec![
        (rom.header.arm9_entry & !1, (rom.header.arm9_entry & 1) != 0),
        (0x01FF_85C0, false),
    ];
    for addr in ds_protect_seeds {
        arm9_seeds.push((addr, false));
    }
    // Overlay static_init tables
    for ov in &rom.arm9_overlays {
        if ov.static_init_end > ov.static_init_start {
            let mut p = ov.static_init_start;
            while p + 4 <= ov.static_init_end {
                if let Some(off) = p.checked_sub(ov.ram_addr) {
                    let off = off as usize;
                    if off + 4 <= ov.data.len() {
                        let ptr = u32::from_le_bytes(ov.data[off..off + 4].try_into().unwrap());
                        if ptr != 0 {
                            arm9_seeds.push((ptr & !1, (ptr & 1) != 0));
                        }
                    }
                }
                p = p.wrapping_add(4);
            }
        }
    }
    discover_cpu_regions(&mut arm9_regions, &arm9_seeds);

    // 4. ARM7 static + autoloads
    let mut arm7_regions = Vec::new();
    arm7_regions.push(CodeRegion {
        name: "arm7".to_string(),
        kind: RegionKind::Arm7Static,
        is_arm9: false,
        base_addr: rom.header.arm7_ram_addr,
        data: rom.arm7_raw.clone(),
        functions: Vec::new(),
    });
    for (idx, blk) in rom.arm7_autoloads.iter().enumerate() {
        if !blk.data.is_empty() {
            arm7_regions.push(CodeRegion {
                name: format!("arm7_al{}", idx),
                kind: RegionKind::Arm7Autoload(idx),
                is_arm9: false,
                base_addr: blk.load_addr,
                data: blk.data.clone(),
                functions: Vec::new(),
            });
        }
    }
    let arm7_seeds = vec![(rom.header.arm7_entry & !1, (rom.header.arm7_entry & 1) != 0)];
    discover_cpu_regions(&mut arm7_regions, &arm7_seeds);

    let mut regions = arm9_regions;
    regions.extend(arm7_regions);
    AnalysisResult { regions }
}

/// Analyze a single custom region (useful for unit tests).
pub fn analyze_single_region(
    name: &str,
    kind: RegionKind,
    is_arm9: bool,
    base_addr: u32,
    data: Vec<u8>,
    seeds: &[(u32, bool)],
) -> CodeRegion {
    let mut regions = vec![CodeRegion {
        name: name.to_string(),
        kind,
        is_arm9,
        base_addr,
        data,
        functions: Vec::new(),
    }];
    discover_cpu_regions(&mut regions, seeds);
    regions.pop().unwrap()
}

#[inline]
fn ds_read_u32(data: &[u8], base_addr: u32, addr: u32) -> Option<u32> {
    let off = addr.checked_sub(base_addr)? as usize;
    let bytes: [u8; 4] = data.get(off..off.checked_add(4)?)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

#[inline]
fn ds_write_u32(data: &mut [u8], base_addr: u32, addr: u32, val: u32) {
    if let Some(off) = addr.checked_sub(base_addr) {
        let off = off as usize;
        if let Some(dst) = data.get_mut(off..off + 4) {
            dst.copy_from_slice(&val.to_le_bytes());
        }
    }
}

#[inline]
fn ds_arm_imm(word: u32) -> u32 {
    let imm8 = word & 0xFF;
    let rot = ((word >> 8) & 0xF) * 2;
    imm8.rotate_right(rot)
}

#[inline]
fn ds_classify_branch(word: u32) -> u8 {
    let hi = (word >> 24) & 0xFF;
    if (hi & 0x0E) != 0x0A {
        0
    } else if (hi & 0xF0) == 0xF0 {
        1
    } else if (hi & 0x01) != 0 {
        2
    } else {
        3
    }
}

/// Statically decrypt Nintendo DS-Protect two-stage self-decrypting ARM9 overlays.
///
/// Leaves non-DS-Protect overlays untouched. Returns newly discovered ARM32 entry points
/// (all Stage-1 decrypted blocks and all Stage-2 decrypted payload starts) so the analyzer
/// seeds them even when they do not start with a standard `STMFD sp!, {..., lr}` prologue.
pub fn decrypt_ds_protect_overlay(
    base_addr: u32,
    static_init_start: u32,
    static_init_end: u32,
    data: &mut [u8],
) -> Vec<u32> {
    let mut seeds = Vec::new();
    if static_init_end <= static_init_start {
        return seeds;
    }

    let end_addr = base_addr.wrapping_add(data.len() as u32);
    // (start, size, ov_end_lit, bias, branch_add_lit)
    let mut stage1_blocks: Vec<(u32, u32, u32, u32, u32)> = Vec::new();

    // Stage 1: match static_init constructor stubs that call the Stage-1 decryptor
    let mut p = static_init_start;
    while p.wrapping_add(4) <= static_init_end {
        let Some(fn_addr) = ds_read_u32(data, base_addr, p) else {
            break;
        };
        p = p.wrapping_add(4);
        if fn_addr == 0 || fn_addr < base_addr || fn_addr.wrapping_add(0x10) > end_addr {
            continue;
        }
        let (Some(w0), Some(w1), Some(w2), Some(w3)) = (
            ds_read_u32(data, base_addr, fn_addr),
            ds_read_u32(data, base_addr, fn_addr.wrapping_add(4)),
            ds_read_u32(data, base_addr, fn_addr.wrapping_add(8)),
            ds_read_u32(data, base_addr, fn_addr.wrapping_add(12)),
        ) else {
            continue;
        };
        // STMFD sp!, {lr}; ADD r0, pc, #4; BL stage1_fn; LDMFD sp!, {pc}
        if w0 != 0xE92D_4000
            || w1 != 0xE28F_0004
            || (w2 & 0xFF00_0000) != 0xEB00_0000
            || w3 != 0xE8BD_8000
        {
            continue;
        }

        let imm24 = ((w2 & 0x00FF_FFFF) as i32) << 8 >> 8;
        let stage1_fn = fn_addr
            .wrapping_add(8)
            .wrapping_add(8)
            .wrapping_add((imm24 as u32).wrapping_shl(2));

        let Some(ldr_r6) = ds_read_u32(data, base_addr, stage1_fn.wrapping_add(0x14)) else {
            continue;
        };
        let Some(sub_bias) = ds_read_u32(data, base_addr, stage1_fn.wrapping_add(0x24)) else {
            continue;
        };
        let Some(ldr_r9) = ds_read_u32(data, base_addr, stage1_fn.wrapping_add(0x40)) else {
            continue;
        };
        let (Some(eor0), Some(eor1), Some(eor2), Some(eor3)) = (
            ds_read_u32(data, base_addr, stage1_fn.wrapping_add(0xBC)),
            ds_read_u32(data, base_addr, stage1_fn.wrapping_add(0xC0)),
            ds_read_u32(data, base_addr, stage1_fn.wrapping_add(0xC4)),
            ds_read_u32(data, base_addr, stage1_fn.wrapping_add(0xCC)),
        ) else {
            continue;
        };

        // Validate expected ARM32 opcodes (LDR pc-rel U=1, SUB imm, EOR imm)
        if (ldr_r6 & 0xFFFF_F000) != 0xE59F_6000
            || (sub_bias & 0xFFE0_0000) != 0xE240_0000
            || (ldr_r9 & 0xFFFF_F000) != 0xE59F_9000
            || (eor0 & 0xFFE0_0000) != 0xE220_0000
            || (eor1 & 0xFFE0_0000) != 0xE220_0000
            || (eor2 & 0xFFE0_0000) != 0xE220_0000
            || (eor3 & 0xFFE0_0000) != 0xE220_0000
        {
            continue;
        }

        let ov_end_addr = stage1_fn
            .wrapping_add(0x14)
            .wrapping_add(8)
            .wrapping_add(ldr_r6 & 0xFFF);
        let branch_add_addr = stage1_fn
            .wrapping_add(0x40)
            .wrapping_add(8)
            .wrapping_add(ldr_r9 & 0xFFF);
        let (Some(ov_end_lit), Some(branch_add_lit)) = (
            ds_read_u32(data, base_addr, ov_end_addr),
            ds_read_u32(data, base_addr, branch_add_addr),
        ) else {
            continue;
        };
        let bias = ds_arm_imm(sub_bias);
        let xor_word = (ds_arm_imm(eor0) & 0xFF)
            | ((ds_arm_imm(eor1) & 0xFF) << 8)
            | ((ds_arm_imm(eor2) & 0xFF) << 16)
            | ((ds_arm_imm(eor3) & 0xFF) << 24);

        // Walk (w0, w1) descriptor table immediately following the stub
        let mut desc = fn_addr.wrapping_add(0x10);
        while desc.wrapping_add(8) <= end_addr {
            let Some(dw0) = ds_read_u32(data, base_addr, desc) else {
                break;
            };
            if dw0 == 0 {
                break;
            }
            let Some(dw1) = ds_read_u32(data, base_addr, desc.wrapping_add(4)) else {
                break;
            };
            desc = desc.wrapping_add(8);

            let start = dw0.wrapping_sub(bias);
            let size = dw1.wrapping_sub(ov_end_lit).wrapping_sub(bias) & !3;
            let Some(blk_end) = start.checked_add(size) else {
                continue;
            };
            if start < base_addr || blk_end > end_addr {
                continue;
            }

            let mut a = start;
            while a < blk_end {
                if let Some(w) = ds_read_u32(data, base_addr, a) {
                    let dec = match ds_classify_branch(w) {
                        1 | 2 => {
                            let hi = (w & 0xFF00_0000) ^ 0x0100_0000;
                            let lo = (w & 0x00FF_FFFF).wrapping_sub(bias) & 0x00FF_FFFF;
                            hi | lo
                        }
                        3 => {
                            let hi = (w & 0xFF00_0000) ^ 0x0100_0000;
                            let lo = (w & 0x00FF_FFFF).wrapping_add(branch_add_lit) & 0x00FF_FFFF;
                            hi | lo
                        }
                        _ => w ^ xor_word,
                    };
                    ds_write_u32(data, base_addr, a, dec);
                }
                a = a.wrapping_add(4);
            }
            stage1_blocks.push((start, size, ov_end_lit, bias, branch_add_lit));
            seeds.push(start);
        }
    }

    // Stage 2: decrypt RC4-protected payload functions referenced by Stage-1 wrappers
    if !stage1_blocks.is_empty() {
        let mut decrypted_dsts: BTreeSet<u32> = BTreeSet::new();

        for (waddr, wsize, ov_end_lit, bias, branch_add_lit) in stage1_blocks {
            let key_base = ov_end_lit.wrapping_add(bias);
            if wsize != 0x68 || waddr.wrapping_add(0x78) > end_addr {
                continue;
            }
            let (Some(h0), Some(h1), Some(bl1)) = (
                ds_read_u32(data, base_addr, waddr),
                ds_read_u32(data, base_addr, waddr.wrapping_add(4)),
                ds_read_u32(data, base_addr, waddr.wrapping_add(0x20)),
            ) else {
                continue;
            };
            if h0 != 0xE92D_00F0 || h1 != 0xE92D_000F || (bl1 & 0xFF00_0000) != 0xEB00_0000 {
                continue;
            }

            let (Some(r2_raw), Some(r0_raw), Some(r1_raw)) = (
                ds_read_u32(data, base_addr, waddr.wrapping_add(0x6C)),
                ds_read_u32(data, base_addr, waddr.wrapping_add(0x70)),
                ds_read_u32(data, base_addr, waddr.wrapping_add(0x74)),
            ) else {
                continue;
            };

            let key = r0_raw.wrapping_sub(key_base);
            let dst = r1_raw.wrapping_sub(bias);
            let len = r2_raw.wrapping_sub(key_base) & !3;
            let Some(dst_end) = dst.checked_add(len) else {
                continue;
            };
            if len == 0 || dst < base_addr || dst_end > end_addr || !decrypted_dsts.insert(dst) {
                continue;
            }

            let mut key_bytes = [0u8; 16];
            key_bytes[0..4].copy_from_slice(&(key ^ len).to_le_bytes());
            key_bytes[4..8].copy_from_slice(&(len ^ key.rotate_left(8)).to_le_bytes());
            key_bytes[8..12].copy_from_slice(&(len ^ key.rotate_right(16)).to_le_bytes());
            key_bytes[12..16].copy_from_slice(&(len ^ key.rotate_right(8)).to_le_bytes());

            // Nintendo NitroSDK reverse-KSA RC4
            let mut s = [0u8; 256];
            for i in 0..256 {
                s[i] = i as u8;
            }
            let mut j = 0u8;
            let mut ki = 0usize;
            for k in (0..256).rev() {
                j = j.wrapping_add(s[k]).wrapping_add(key_bytes[ki]);
                ki += 1;
                if ki >= key_bytes.len() {
                    ki = 0;
                }
                s.swap(k, j as usize);
            }

            let mut ri = 0u8;
            let mut rj = 0u8;
            let mut a = dst;
            while a < dst_end {
                if let Some(w) = ds_read_u32(data, base_addr, a) {
                    let dec = match ds_classify_branch(w) {
                        1 | 2 => {
                            let hi = (w & 0xFF00_0000) ^ 0x0100_0000;
                            let lo = (w & 0x00FF_FFFF).wrapping_sub(bias) & 0x00FF_FFFF;
                            hi | lo
                        }
                        3 => {
                            let hi = (w & 0xFF00_0000) ^ 0x0100_0000;
                            let lo = (w & 0x00FF_FFFF).wrapping_add(branch_add_lit) & 0x00FF_FFFF;
                            hi | lo
                        }
                        _ => {
                            ri = ri.wrapping_add(1);
                            rj = rj.wrapping_add(s[ri as usize]);
                            s.swap(ri as usize, rj as usize);
                            let k0 = s[s[ri as usize].wrapping_add(s[rj as usize]) as usize];
                            ri = ri.wrapping_add(1);
                            rj = rj.wrapping_add(s[ri as usize]);
                            s.swap(ri as usize, rj as usize);
                            let k1 = s[s[ri as usize].wrapping_add(s[rj as usize]) as usize];
                            let mut bytes = w.to_le_bytes();
                            bytes[0] ^= k0;
                            bytes[1] ^= k1;
                            bytes[2] ^= 1;
                            u32::from_le_bytes(bytes)
                        }
                    };
                    ds_write_u32(data, base_addr, a, dec);
                }
                a = a.wrapping_add(4);
            }
            seeds.push(dst);
        }
    }

    seeds
}

fn find_region(regions: &[CodeRegion], addr: u32, prefer_idx: usize) -> Option<usize> {
    if prefer_idx < regions.len() && regions[prefer_idx].contains(addr) {
        return Some(prefer_idx);
    }
    for (i, r) in regions.iter().enumerate() {
        if r.contains(addr) {
            return Some(i);
        }
    }
    None
}

fn discover_cpu_regions(regions: &mut [CodeRegion], initial_seeds: &[(u32, bool)]) {
    let mut visited: Vec<Vec<u8>> = regions.iter().map(|r| vec![VIS_NONE; r.data.len()]).collect();
    let mut func_starts: Vec<BTreeSet<u32>> = vec![BTreeSet::new(); regions.len()];
    let mut worklist: VecDeque<(usize, u32, bool)> = VecDeque::new();

    // Enqueue initial seeds
    for &(addr, is_thumb) in initial_seeds {
        let aligned = if is_thumb { addr & !1 } else { addr & !3 };
        if let Some(ridx) = find_region(regions, aligned, 0) {
            func_starts[ridx].insert(aligned);
            worklist.push_back((ridx, aligned, is_thumb));
        }
    }

    // Scan for ARM/Thumb prologues & literal-pool code pointers
    for ridx in 0..regions.len() {
        let base = regions[ridx].base_addr;
        let len = regions[ridx].data.len();

        // ARM prologues: STMFD sp!, {..., lr} -> 0xE92D4xxx
        let mut off = 0usize;
        while off + 4 <= len {
            let w = u32::from_le_bytes(regions[ridx].data[off..off + 4].try_into().unwrap());
            if (w & 0xFFFF_4000) == 0xE92D_4000 {
                let addr = base + off as u32;
                func_starts[ridx].insert(addr);
                worklist.push_back((ridx, addr, false));
            }
            // ARM-to-Thumb / long-branch veneer: ldr r12, [pc, #0] (0xE59FC000); bx r12 (0xE12FFF1C); .word target
            if w == 0xE59F_C000 && off + 12 <= len {
                let w1 = u32::from_le_bytes(regions[ridx].data[off + 4..off + 8].try_into().unwrap());
                if w1 == 0xE12F_FF1C {
                    let target = u32::from_le_bytes(regions[ridx].data[off + 8..off + 12].try_into().unwrap());
                    let t_thumb = (target & 1) != 0;
                    let t_addr = if t_thumb { target & !1 } else { target & !3 };
                    if let Some(target_ridx) = find_region(regions, t_addr, ridx) {
                        func_starts[target_ridx].insert(t_addr);
                        worklist.push_back((target_ridx, t_addr, t_thumb));
                    }
                }
            }
            // Literal-pool / vtable pointer check
            let ptr_thumb = (w & 1) != 0;
            let ptr_addr = w & !1;
            if let Some(target_ridx) = find_region(regions, ptr_addr, ridx) {
                if ptr_thumb {
                    if let Some(h) = regions[target_ridx].read_u16(ptr_addr) {
                        if (h & 0xFF00) == 0xB500 {
                            func_starts[target_ridx].insert(ptr_addr);
                            worklist.push_back((target_ridx, ptr_addr, true));
                        }
                    }
                } else if (ptr_addr & 3) == 0 {
                    if let Some(tw) = regions[target_ridx].read_u32(ptr_addr) {
                        if (tw & 0xFFFF_4000) == 0xE92D_4000 {
                            func_starts[target_ridx].insert(ptr_addr);
                            worklist.push_back((target_ridx, ptr_addr, false));
                        }
                    }
                }
            }
            off += 4;
        }
    }

    // Pass 1: Recursive traversal from authoritative ARM/entry/veneer seeds
    run_worklist(regions, &mut visited, &mut func_starts, &mut worklist);

    // Pass 2: Gap-only Thumb prologue discovery (PUSH {..., lr} -> 0xB5xx, 4-byte aligned,
    // strictly unvisited, and NEVER matching an unconditional ARM32 word 0xExxx_B5xx).
    // Runs BEFORE linear ARM32 gap sweep so Thumb functions containing `0xExxx` branches
    // at 4n+2 offsets are not misclassified as unconditional ARM32 instructions.
    for ridx in 0..regions.len() {
        let base = regions[ridx].base_addr;
        let len = regions[ridx].data.len();
        let mut toff = 0usize;
        while toff + 4 <= len {
            if visited[ridx][toff] == VIS_NONE
                && visited[ridx][toff + 1] == VIS_NONE
                && visited[ridx][toff + 2] == VIS_NONE
                && visited[ridx][toff + 3] == VIS_NONE
            {
                let w = u32::from_le_bytes(regions[ridx].data[toff..toff + 4].try_into().unwrap());
                let h = w as u16;
                let cond = (w >> 28) & 0xF;
                if (h & 0xFF00) == 0xB500 && (h & 0x00FF) != 0 && cond != 0xE {
                    let addr = base + toff as u32;
                    func_starts[ridx].insert(addr);
                    worklist.push_back((ridx, addr, true));
                }
            }
            toff += 4;
        }
    }
    run_worklist(regions, &mut visited, &mut func_starts, &mut worklist);

    // Pass 3: Linear sweep of executable ARM32 gaps within discovered code bounds
    for ridx in 0..regions.len() {
        let len = regions[ridx].data.len();
        let base = regions[ridx].base_addr;
        let mut min_off = len;
        let mut max_off = 0usize;
        for (i, &v) in visited[ridx].iter().enumerate() {
            if v != VIS_NONE {
                if i < min_off {
                    min_off = i;
                }
                if i > max_off {
                    max_off = i;
                }
            }
        }
        if min_off >= max_off {
            continue;
        }

        let mut off = min_off & !3;
        while off + 4 <= max_off {
            if visited[ridx][off] == VIS_NONE
                && visited[ridx][off + 1] == VIS_NONE
                && visited[ridx][off + 2] == VIS_NONE
                && visited[ridx][off + 3] == VIS_NONE
            {
                let w = u32::from_le_bytes(regions[ridx].data[off..off + 4].try_into().unwrap());
                if w != 0 && w != 0xFFFF_FFFF {
                    let cond = (w >> 28) & 0xF;
                    if cond == 0xE && !matches!(decode_arm(w), ArmInsn::Undefined(_)) {
                        worklist.push_back((ridx, base + off as u32, false));
                        run_worklist(regions, &mut visited, &mut func_starts, &mut worklist);
                    }
                }
            }
            off += 4;
        }
    }

    // Build non-overlapping FunctionInfo list for each region
    for ridx in 0..regions.len() {
        let base = regions[ridx].base_addr;
        let vis = &visited[ridx];
        let starts = &func_starts[ridx];
        let len = vis.len();
        let mut funcs = Vec::new();
        let mut i = 0usize;

        while i < len {
            let mode = vis[i];
            if mode == VIS_NONE {
                i += 2;
                continue;
            }
            let is_thumb = mode == VIS_THUMB;
            let step = if is_thumb { 2usize } else { 4usize };
            if !is_thumb && (i & 3) != 0 {
                i += 2;
                continue;
            }

            let fn_start = base + i as u32;
            let mut count = 0usize;
            while i + step <= len && vis[i] == mode && count < MAX_INSNS_PER_FN {
                let cur_addr = base + i as u32;
                if count > 0 && starts.contains(&cur_addr) {
                    break;
                }
                i += step;
                count += 1;
            }
            let fn_end = base + i as u32;
            if fn_end > fn_start {
                funcs.push(FunctionInfo {
                    start: fn_start,
                    end: fn_end,
                    is_thumb,
                });
            }
        }

        regions[ridx].functions = funcs;
    }
}

fn run_worklist(
    regions: &[CodeRegion],
    visited: &mut [Vec<u8>],
    func_starts: &mut [BTreeSet<u32>],
    worklist: &mut VecDeque<(usize, u32, bool)>,
) {
    while let Some((ridx, start_addr, is_thumb)) = worklist.pop_front() {
        let mut addr = if is_thumb { start_addr & !1 } else { start_addr & !3 };
        let base = regions[ridx].base_addr;
        let end = regions[ridx].end_addr();

        loop {
            let step = if is_thumb { 2u32 } else { 4u32 };
            if addr < base || addr + step > end {
                break;
            }
            let off = (addr - base) as usize;
            if visited[ridx][off] != VIS_NONE {
                break;
            }

            if !is_thumb {
                let Some(word) = regions[ridx].read_u32(addr) else {
                    break;
                };
                let insn = decode_arm(word);
                if matches!(insn, ArmInsn::Undefined(_)) {
                    break;
                }
                for b in 0..4 {
                    visited[ridx][off + b] = VIS_ARM;
                }

                match insn {
                    ArmInsn::Branch { cond, link, offset } => {
                        let target = addr.wrapping_add(8).wrapping_add(offset as u32) & !3;
                        if let Some(tr) = find_region(regions, target, ridx) {
                            if link {
                                func_starts[tr].insert(target);
                            }
                            worklist.push_back((tr, target, false));
                        }
                        if cond == 0xE && !link {
                            break;
                        }
                    }
                    ArmInsn::BlxImm { offset } => {
                        let target = addr.wrapping_add(8).wrapping_add(offset as u32) & !1;
                        if let Some(tr) = find_region(regions, target, ridx) {
                            func_starts[tr].insert(target);
                            worklist.push_back((tr, target, true));
                        }
                    }
                    ArmInsn::Bx { cond, .. } => {
                        if cond == 0xE {
                            break;
                        }
                    }
                    ArmInsn::BlockTransfer { cond, load: true, mask, .. } if (mask & (1 << 15)) != 0 => {
                        if cond == 0xE {
                            break;
                        }
                    }
                    ArmInsn::DataProc { cond, rd: 15, op, .. } if !(8..=11).contains(&op) => {
                        if cond == 0xE {
                            break;
                        }
                    }
                    ArmInsn::SingleTransfer { cond, load: true, rd: 15, .. } => {
                        if cond == 0xE {
                            break;
                        }
                    }
                    _ => {}
                }
                addr = addr.wrapping_add(4);
            } else {
                let Some(half) = regions[ridx].read_u16(addr) else {
                    break;
                };
                let insn = decode_thumb(half);
                if matches!(insn, ThumbInsn::Undefined(_)) {
                    break;
                }
                visited[ridx][off] = VIS_THUMB;
                visited[ridx][off + 1] = VIS_THUMB;

                match insn {
                    ThumbInsn::Branch { offset } => {
                        let target = addr.wrapping_add(4).wrapping_add(offset as u32) & !1;
                        if let Some(tr) = find_region(regions, target, ridx) {
                            worklist.push_back((tr, target, true));
                        }
                        break;
                    }
                    ThumbInsn::BranchCond { offset, .. } => {
                        let target = addr.wrapping_add(4).wrapping_add(offset as u32) & !1;
                        if let Some(tr) = find_region(regions, target, ridx) {
                            worklist.push_back((tr, target, true));
                        }
                    }
                    ThumbInsn::BlPrefix { imm11 } => {
                        if let Some(next_half) = regions[ridx].read_u16(addr + 2) {
                            match decode_thumb(next_half) {
                                ThumbInsn::BlSuffix { imm11: low } => {
                                    let target = addr
                                        .wrapping_add(4)
                                        .wrapping_add(((imm11 as u32) << 12) | (low << 1))
                                        & !1;
                                    if let Some(tr) = find_region(regions, target, ridx) {
                                        func_starts[tr].insert(target);
                                        worklist.push_back((tr, target, true));
                                    }
                                    visited[ridx][off + 2] = VIS_THUMB;
                                    visited[ridx][off + 3] = VIS_THUMB;
                                    addr = addr.wrapping_add(4);
                                    continue;
                                }
                                ThumbInsn::BlxSuffix { imm11: low } => {
                                    let target = addr
                                        .wrapping_add(4)
                                        .wrapping_add(((imm11 as u32) << 12) | (low << 1))
                                        & !3;
                                    if let Some(tr) = find_region(regions, target, ridx) {
                                        func_starts[tr].insert(target);
                                        worklist.push_back((tr, target, false));
                                    }
                                    visited[ridx][off + 2] = VIS_THUMB;
                                    visited[ridx][off + 3] = VIS_THUMB;
                                    addr = addr.wrapping_add(4);
                                    continue;
                                }
                                _ => {}
                            }
                        }
                    }
                    ThumbInsn::Bx { .. } => break,
                    ThumbInsn::Pop { pc: true, .. } => break,
                    ThumbInsn::HiRegOp { op: 2, rd: 15, .. } => break,
                    _ => {}
                }
                addr = addr.wrapping_add(2);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn test_decrypt_ds_protect_ov9_0() {
        let rom_path = Path::new("../../Shin Megami Tensei - Strange Journey (USA).nds");
        if !rom_path.exists() {
            return;
        }
        let rom = NdsRom::from_file(rom_path).expect("ROM should parse cleanly");
        let ov0 = &rom.arm9_overlays[0];
        let mut data = ov0.data.clone();
        let seeds = decrypt_ds_protect_overlay(
            ov0.ram_addr,
            ov0.static_init_start,
            ov0.static_init_end,
            &mut data,
        );
        assert!(seeds.len() >= 16);
        assert_eq!(ds_read_u32(&data, ov0.ram_addr, 0x0217_6EA0), Some(0xE92D_4FF8));
        assert_eq!(ds_read_u32(&data, ov0.ram_addr, 0x0217_73A0), Some(0xE92D_00F0));
        assert_eq!(ds_read_u32(&data, ov0.ram_addr, 0x0217_75CC), Some(0xE59F_00CC));
    }
}
