//! Chunked Rust code emitter for ARMv5TE and Thumb-16 functions.

use crate::analyzer::{AnalysisResult, CodeRegion, FunctionInfo, RegionKind};
use crate::arm::{decode_arm, ArmInsn, HalfwordOffset, HalfwordOp, ShifterOperand, SingleOffset};
use crate::thumb::{decode_thumb, ThumbInsn};
use std::fmt::Write as FmtWrite;
use std::fs;
use std::path::Path;

const FUNCS_PER_CHUNK: usize = 150;

#[derive(Debug, Clone)]
pub struct EmitStats {
    pub files_written: usize,
    pub total_functions: usize,
    pub total_instructions: usize,
}

/// Emit chunked Rust source files and `mod.rs` into `out_dir`.
pub fn emit_all(analysis: &AnalysisResult, out_dir: &Path) -> Result<EmitStats, String> {
    fs::create_dir_all(out_dir)
        .map_err(|e| format!("Failed to create output dir {}: {}", out_dir.display(), e))?;

    let mut module_names: Vec<String> = Vec::new();
    let mut arm9_static_entries: Vec<(u32, u32, String)> = Vec::new();
    let mut ov9_entries: Vec<(u32, Vec<(u32, u32, String)>)> = Vec::new();
    let mut arm7_entries: Vec<(u32, u32, String)> = Vec::new();

    let mut total_functions = 0usize;
    let mut total_instructions = 0usize;
    let mut files_written = 0usize;

    for region in &analysis.regions {
        if region.functions.is_empty() {
            continue;
        }
        let num_chunks = (region.functions.len() + FUNCS_PER_CHUNK - 1) / FUNCS_PER_CHUNK;
        let mut region_table: Vec<(u32, u32, String)> = Vec::with_capacity(region.functions.len());

        for (chunk_idx, chunk) in region.functions.chunks(FUNCS_PER_CHUNK).enumerate() {
            let mod_name = if num_chunks == 1 && matches!(region.kind, RegionKind::Arm9Overlay(_)) {
                region.name.clone()
            } else {
                format!("{}_{:03}", region.name, chunk_idx)
            };
            module_names.push(mod_name.clone());

            let mut code = String::with_capacity(64 * 1024);
            writeln!(
                code,
                "#![allow(unused_variables, unused_mut, unused_assignments, dead_code, unreachable_code, clippy::all)]"
            )
            .unwrap();
            writeln!(code, "use sj_runtime::bus::Bus;").unwrap();
            writeln!(code, "use sj_runtime::cpu::{{Cpu, DispatchAction}};\n").unwrap();

            for func in chunk {
                let fn_name = format!("fn_{:08x}", func.start);
                region_table.push((func.start, func.end, format!("{}::{}", mod_name, fn_name)));
                let insn_count = emit_function(&mut code, region, func, &fn_name);
                total_instructions += insn_count;
                total_functions += 1;
            }

            let file_path = out_dir.join(format!("{}.rs", mod_name));
            fs::write(&file_path, code)
                .map_err(|e| format!("Failed to write {}: {}", file_path.display(), e))?;
            files_written += 1;
        }

        match region.kind {
            RegionKind::Arm9Static | RegionKind::Arm9Itcm => {
                arm9_static_entries.extend(region_table);
            }
            RegionKind::Arm9Overlay(id) => {
                ov9_entries.push((id, region_table));
            }
            RegionKind::Arm7Static | RegionKind::Arm7Autoload(_) => {
                arm7_entries.extend(region_table);
            }
        }
    }

    sanitize_dispatch_table(&mut arm9_static_entries);
    sanitize_dispatch_table(&mut arm7_entries);
    for (_, entries) in &mut ov9_entries {
        sanitize_dispatch_table(entries);
    }

    // Emit mod.rs
    let mut mod_rs = String::with_capacity(64 * 1024);
    writeln!(mod_rs, "#![allow(dead_code, clippy::all)]").unwrap();
    writeln!(mod_rs, "use sj_runtime::cpu::RecompFn;\n").unwrap();
    for m in &module_names {
        writeln!(mod_rs, "pub mod {};", m).unwrap();
    }
    writeln!(mod_rs).unwrap();

    write_table(&mut mod_rs, "ARM9_STATIC_TABLE", &arm9_static_entries);
    for (id, entries) in &ov9_entries {
        write_table(&mut mod_rs, &format!("OV9_{}_TABLE", id), entries);
    }
    write_table(&mut mod_rs, "ARM7_TABLE", &arm7_entries);

    writeln!(
        mod_rs,
        r#"#[inline]
fn lookup(table: &[(u32, u32, RecompFn)], pc: u32) -> Option<RecompFn> {{
    let idx = table.binary_search_by(|&(start, end, _)| {{
        if pc < start {{
            std::cmp::Ordering::Greater
        }} else if pc >= end {{
            std::cmp::Ordering::Less
        }} else {{
            std::cmp::Ordering::Equal
        }}
    }}).ok()?;
    Some(table[idx].2)
}}

pub fn dispatch_arm9(pc: u32, active_ov9: Option<u32>) -> Option<RecompFn> {{
    if let Some(ov) = active_ov9 {{
        let ov_hit = match ov {{"#
    )
    .unwrap();
    for (id, _) in &ov9_entries {
        writeln!(mod_rs, "            {} => lookup(OV9_{}_TABLE, pc),", id, id).unwrap();
    }
    writeln!(
        mod_rs,
        r#"            _ => None,
        }};
        if ov_hit.is_some() {{
            return ov_hit;
        }}
    }}
    lookup(ARM9_STATIC_TABLE, pc)
}}

pub fn dispatch_arm7(pc: u32) -> Option<RecompFn> {{
    lookup(ARM7_TABLE, pc)
}}"#
    )
    .unwrap();

    let mod_path = out_dir.join("mod.rs");
    fs::write(&mod_path, mod_rs)
        .map_err(|e| format!("Failed to write {}: {}", mod_path.display(), e))?;
    files_written += 1;

    Ok(EmitStats {
        files_written,
        total_functions,
        total_instructions,
    })
}

/// Ensure dispatch table intervals `[start, end)` are strictly sorted and non-overlapping
/// so `binary_search_by` is guaranteed to behave deterministically.
fn sanitize_dispatch_table(entries: &mut Vec<(u32, u32, String)>) {
    entries.sort_by_key(|e| (e.0, std::cmp::Reverse(e.1)));
    let mut clean: Vec<(u32, u32, String)> = Vec::with_capacity(entries.len());
    for (start, end, path) in entries.drain(..) {
        if start >= end {
            continue;
        }
        if let Some(prev) = clean.last_mut() {
            if start < prev.1 {
                if end <= prev.1 {
                    // Completely covered by an earlier entry
                    continue;
                }
                // Trim previous entry's end to avoid interval overlap
                if start > prev.0 {
                    prev.1 = start;
                } else {
                    continue;
                }
            }
        }
        clean.push((start, end, path));
    }
    *entries = clean;
}

fn write_table(out: &mut String, name: &str, entries: &[(u32, u32, String)]) {
    writeln!(out, "static {}: &[(u32, u32, RecompFn)] = &[", name).unwrap();
    for (start, end, path) in entries {
        writeln!(out, "    (0x{:08X}, 0x{:08X}, {}),", start, end, path).unwrap();
    }
    writeln!(out, "];\n").unwrap();
}

/// Emit a single function into `out` and return the number of instructions emitted.
pub fn emit_function(out: &mut String, region: &CodeRegion, func: &FunctionInfo, fn_name: &str) -> usize {
    writeln!(
        out,
        "pub fn {}(cpu: &mut Cpu, bus: &mut Bus, entry_pc: u32) -> DispatchAction {{",
        fn_name
    )
    .unwrap();
    writeln!(out, "    let mut pc = entry_pc;").unwrap();
    writeln!(out, "    loop {{").unwrap();
    writeln!(out, "        match pc {{").unwrap();

    let mut count = 0usize;
    let is_arm9 = region.is_arm9;

    if !func.is_thumb {
        let mut addr = func.start;
        while addr + 4 <= func.end {
            let word = region.read_u32(addr).unwrap_or(0);
            let insn = decode_arm(word);
            writeln!(out, "            0x{:08X} => {{", addr).unwrap();
            writeln!(out, "                cpu.cycles -= 1;").unwrap();
            emit_arm_insn(out, insn, addr, func, is_arm9);
            writeln!(out, "            }}").unwrap();
            addr = addr.wrapping_add(4);
            count += 1;
        }
    } else {
        let mut addr = func.start;
        while addr + 2 <= func.end {
            let half = region.read_u16(addr).unwrap_or(0);
            let insn = decode_thumb(half);
            writeln!(out, "            0x{:08X} => {{", addr).unwrap();
            writeln!(out, "                cpu.cycles -= 1;").unwrap();
            emit_thumb_insn(out, insn, addr, func, is_arm9);
            writeln!(out, "            }}").unwrap();
            addr = addr.wrapping_add(2);
            count += 1;
        }
    }

    writeln!(out, "            _ => return DispatchAction::Uncompiled(pc),").unwrap();
    writeln!(out, "        }}").unwrap();
    writeln!(out, "    }}").unwrap();
    writeln!(out, "}}\n").unwrap();
    count
}

fn arm_reg(r: u8, pc_val: u32) -> String {
    if r == 15 {
        format!("0x{:08X}u32", pc_val)
    } else {
        format!("cpu.r[{}]", r)
    }
}

fn emit_branch_to(out: &mut String, indent: &str, target: u32, cur_pc: u32, func: &FunctionInfo, same_isa: bool) {
    if same_isa && target >= func.start && target < func.end {
        if target <= cur_pc {
            writeln!(
                out,
                "{}if cpu.should_yield(bus) {{ return DispatchAction::Yield(0x{:08X}); }}",
                indent, target
            )
            .unwrap();
        }
        writeln!(out, "{}pc = 0x{:08X}; continue;", indent, target).unwrap();
    } else {
        writeln!(
            out,
            "{}if cpu.should_yield(bus) {{ return DispatchAction::Yield(0x{:08X}); }}",
            indent, target
        )
        .unwrap();
        writeln!(out, "{}return DispatchAction::Jump(0x{:08X});", indent, target).unwrap();
    }
}

fn emit_indirect_branch(out: &mut String, indent: &str, expr: &str) {
    writeln!(out, "{}let target = {};", indent, expr).unwrap();
    writeln!(
        out,
        "{}if cpu.should_yield(bus) {{ return DispatchAction::Yield(target); }}",
        indent
    )
    .unwrap();
    writeln!(out, "{}return DispatchAction::Jump(target);", indent).unwrap();
}

fn emit_fallthrough(out: &mut String, indent: &str, next_pc: u32, func: &FunctionInfo) {
    if next_pc < func.end {
        writeln!(out, "{}pc = 0x{:08X};", indent, next_pc).unwrap();
    } else {
        writeln!(
            out,
            "{}if cpu.should_yield(bus) {{ return DispatchAction::Yield(0x{:08X}); }}",
            indent, next_pc
        )
        .unwrap();
        writeln!(out, "{}return DispatchAction::Jump(0x{:08X});", indent, next_pc).unwrap();
    }
}

fn emit_arm_insn(out: &mut String, insn: ArmInsn, pc: u32, func: &FunctionInfo, is_arm9: bool) {
    let next_pc = pc.wrapping_add(4);
    let pc8 = pc.wrapping_add(8);

    // Handle unconditional instructions first
    match insn {
        ArmInsn::BlxImm { offset } => {
            let target = pc8.wrapping_add(offset as u32) & !1;
            writeln!(out, "                cpu.r[14] = 0x{:08X};", next_pc).unwrap();
            writeln!(out, "                cpu.set_thumb(true);").unwrap();
            emit_branch_to(out, "                ", target, pc, func, false);
            return;
        }
        ArmInsn::Pld | ArmInsn::Bkpt { .. } | ArmInsn::Undefined(_) => {
            emit_fallthrough(out, "                ", next_pc, func);
            return;
        }
        _ => {}
    }

    let cond = match insn {
        ArmInsn::DataProc { cond, .. }
        | ArmInsn::Mul { cond, .. }
        | ArmInsn::MulLong { cond, .. }
        | ArmInsn::SmlaXy { cond, .. }
        | ArmInsn::SmlawY { cond, .. }
        | ArmInsn::SmulwY { cond, .. }
        | ArmInsn::SmlalXy { cond, .. }
        | ArmInsn::SmulXy { cond, .. }
        | ArmInsn::QAddSub { cond, .. }
        | ArmInsn::Clz { cond, .. }
        | ArmInsn::Branch { cond, .. }
        | ArmInsn::Bx { cond, .. }
        | ArmInsn::BlxReg { cond, .. }
        | ArmInsn::SingleTransfer { cond, .. }
        | ArmInsn::HalfwordTransfer { cond, .. }
        | ArmInsn::BlockTransfer { cond, .. }
        | ArmInsn::Swp { cond, .. }
        | ArmInsn::Mrs { cond, .. }
        | ArmInsn::MsrReg { cond, .. }
        | ArmInsn::MsrImm { cond, .. }
        | ArmInsn::Mrc { cond, .. }
        | ArmInsn::Mcr { cond, .. }
        | ArmInsn::Swi { cond, .. }
        | ArmInsn::CoprocNop { cond } => cond,
        _ => 0xE,
    };

    let conditional = cond != 0xE;
    let ind = if conditional {
        writeln!(out, "                if cpu.cond({}) {{", cond).unwrap();
        "                    "
    } else {
        "                "
    };

    let mut always_branches = false;

    match insn {
        ArmInsn::Branch { link, offset, .. } => {
            if link {
                writeln!(out, "{}cpu.r[14] = 0x{:08X};", ind, next_pc).unwrap();
            }
            let target = pc8.wrapping_add(offset as u32) & !3;
            emit_branch_to(out, ind, target, pc, func, true);
            always_branches = true;
        }
        ArmInsn::Bx { rm, .. } => {
            writeln!(out, "{}let addr = {};", ind, arm_reg(rm, pc8)).unwrap();
            writeln!(out, "{}cpu.set_thumb((addr & 1) != 0);", ind).unwrap();
            emit_indirect_branch(out, ind, "if (addr & 1) != 0 { addr & !1 } else { addr & !3 }");
            always_branches = true;
        }
        ArmInsn::BlxReg { rm, .. } => {
            writeln!(out, "{}let addr = {};", ind, arm_reg(rm, pc8)).unwrap();
            writeln!(out, "{}cpu.r[14] = 0x{:08X};", ind, next_pc).unwrap();
            writeln!(out, "{}cpu.set_thumb((addr & 1) != 0);", ind).unwrap();
            emit_indirect_branch(out, ind, "if (addr & 1) != 0 { addr & !1 } else { addr & !3 }");
            always_branches = true;
        }
        ArmInsn::DataProc { op, s, rn, rd, rhs, .. } => {
            let pc_read = if matches!(rhs, ShifterOperand::RegReg { .. }) {
                pc.wrapping_add(12)
            } else {
                pc8
            };
            match rhs {
                ShifterOperand::Imm { val, rot } => {
                    writeln!(out, "{}let rhs = 0x{:08X}u32;", ind, val).unwrap();
                    if rot != 0 {
                        writeln!(out, "{}let carry = (0x{:08X}u32 >> 31) != 0;", ind, val).unwrap();
                    } else {
                        writeln!(out, "{}let carry = (cpu.cpsr & (1 << 29)) != 0;", ind).unwrap();
                    }
                }
                ShifterOperand::RegImm { rm, st, amt } => {
                    writeln!(
                        out,
                        "{}let (rhs, carry) = cpu.shift_imm({}, {}, {});",
                        ind,
                        arm_reg(rm, pc_read),
                        st as u8,
                        amt
                    )
                    .unwrap();
                }
                ShifterOperand::RegReg { rm, st, rs } => {
                    writeln!(
                        out,
                        "{}let (rhs, carry) = cpu.shift_reg({}, {}, cpu.r[{}]);",
                        ind,
                        arm_reg(rm, pc_read),
                        st as u8,
                        rs
                    )
                    .unwrap();
                }
            }
            let lhs = arm_reg(rn, pc_read);
            let set_flags = s && rd != 15;
            let res_expr = match op {
                0 => format!("{} & rhs", lhs),                         // AND
                1 => format!("{} ^ rhs", lhs),                         // EOR
                2 => format!("cpu.sub({}, rhs, {})", lhs, set_flags),  // SUB
                3 => format!("cpu.sub(rhs, {}, {})", lhs, set_flags),  // RSB
                4 => format!("cpu.add({}, rhs, {})", lhs, set_flags),  // ADD
                5 => format!("cpu.adc({}, rhs, {})", lhs, set_flags),  // ADC
                6 => format!("cpu.sbc({}, rhs, {})", lhs, set_flags),  // SBC
                7 => format!("cpu.sbc(rhs, {}, {})", lhs, set_flags),  // RSC
                8 => format!("{} & rhs", lhs),                         // TST
                9 => format!("{} ^ rhs", lhs),                         // TEQ
                10 => format!("cpu.sub({}, rhs, true)", lhs),          // CMP
                11 => format!("cpu.add({}, rhs, true)", lhs),          // CMN
                12 => format!("{} | rhs", lhs),                        // ORR
                13 => "rhs".to_string(),                               // MOV
                14 => format!("{} & !rhs", lhs),                       // BIC
                _ => "!rhs".to_string(),                               // MVN
            };
            writeln!(out, "{}let res = {};", ind, res_expr).unwrap();
            let is_logical = matches!(op, 0 | 1 | 8 | 9 | 12 | 13 | 14 | 15);
            let is_test = (8..=11).contains(&op);
            if is_test {
                if is_logical {
                    writeln!(out, "{}cpu.set_nzc(res, carry);", ind).unwrap();
                }
            } else {
                if set_flags && is_logical {
                    writeln!(out, "{}cpu.set_nzc(res, carry);", ind).unwrap();
                }
                if rd == 15 {
                    if s {
                        writeln!(out, "{}cpu.restore_cpsr_from_spsr();", ind).unwrap();
                    }
                    emit_indirect_branch(out, ind, "if cpu.is_thumb() { res & !1 } else { res & !3 }");
                    always_branches = true;
                } else {
                    writeln!(out, "{}cpu.r[{}] = res;", ind, rd).unwrap();
                }
            }
        }
        ArmInsn::Mul { accumulate, s, rd, rn, rs, rm, .. } => {
            if accumulate {
                writeln!(
                    out,
                    "{}let res = cpu.r[{}].wrapping_mul(cpu.r[{}]).wrapping_add(cpu.r[{}]);",
                    ind, rm, rs, rn
                )
                .unwrap();
            } else {
                writeln!(
                    out,
                    "{}let res = cpu.r[{}].wrapping_mul(cpu.r[{}]);",
                    ind, rm, rs
                )
                .unwrap();
            }
            writeln!(out, "{}cpu.r[{}] = res;", ind, rd).unwrap();
            if s {
                writeln!(out, "{}cpu.set_nz(res);", ind).unwrap();
            }
        }
        ArmInsn::MulLong { signed, accumulate, s, rd_hi, rd_lo, rs, rm, .. } => {
            if signed {
                writeln!(
                    out,
                    "{}let mut prod = (cpu.r[{}] as i32 as i64).wrapping_mul(cpu.r[{}] as i32 as i64) as u64;",
                    ind, rm, rs
                )
                .unwrap();
            } else {
                writeln!(
                    out,
                    "{}let mut prod = (cpu.r[{}] as u64).wrapping_mul(cpu.r[{}] as u64);",
                    ind, rm, rs
                )
                .unwrap();
            }
            if accumulate {
                writeln!(
                    out,
                    "{}let acc = ((cpu.r[{}] as u64) << 32) | (cpu.r[{}] as u64);",
                    ind, rd_hi, rd_lo
                )
                .unwrap();
                writeln!(out, "{}prod = prod.wrapping_add(acc);", ind).unwrap();
            }
            writeln!(out, "{}cpu.r[{}] = prod as u32;", ind, rd_lo).unwrap();
            writeln!(out, "{}cpu.r[{}] = (prod >> 32) as u32;", ind, rd_hi).unwrap();
            if s {
                writeln!(
                    out,
                    "{}let n = (prod >> 63) != 0; let z = prod == 0;",
                    ind
                )
                .unwrap();
                writeln!(
                    out,
                    "{}cpu.cpsr = (cpu.cpsr & !0xC000_0000) | ((n as u32) << 31) | ((z as u32) << 30);",
                    ind
                )
                .unwrap();
            }
        }
        ArmInsn::SmlaXy { rd, rn, rs, rm, x, y, .. } => {
            writeln!(
                out,
                "{}cpu.r[{}] = cpu.smla_xy(cpu.r[{}], cpu.r[{}], cpu.r[{}], {}, {});",
                ind, rd, rm, rs, rn, x, y
            )
            .unwrap();
        }
        ArmInsn::SmlawY { rd, rn, rs, rm, y, .. } => {
            writeln!(
                out,
                "{}cpu.r[{}] = cpu.smlaw_y(cpu.r[{}], cpu.r[{}], cpu.r[{}], {});",
                ind, rd, rm, rs, rn, y
            )
            .unwrap();
        }
        ArmInsn::SmulwY { rd, rs, rm, y, .. } => {
            writeln!(
                out,
                "{}cpu.r[{}] = cpu.smulw_y(cpu.r[{}], cpu.r[{}], {});",
                ind, rd, rm, rs, y
            )
            .unwrap();
        }
        ArmInsn::SmlalXy { rd_hi, rd_lo, rs, rm, x, y, .. } => {
            writeln!(
                out,
                "{}let (lo, hi) = cpu.smlal_xy(cpu.r[{}], cpu.r[{}], cpu.r[{}], cpu.r[{}], {}, {});",
                ind, rd_lo, rd_hi, rm, rs, x, y
            )
            .unwrap();
            writeln!(out, "{}cpu.r[{}] = lo; cpu.r[{}] = hi;", ind, rd_lo, rd_hi).unwrap();
        }
        ArmInsn::SmulXy { rd, rs, rm, x, y, .. } => {
            writeln!(
                out,
                "{}cpu.r[{}] = cpu.smul_xy(cpu.r[{}], cpu.r[{}], {}, {});",
                ind, rd, rm, rs, x, y
            )
            .unwrap();
        }
        ArmInsn::QAddSub { op, rn, rd, rm, .. } => {
            let method = match op {
                0 => "qadd",
                1 => "qsub",
                2 => "qdadd",
                _ => "qdsub",
            };
            writeln!(
                out,
                "{}cpu.r[{}] = cpu.{}(cpu.r[{}], cpu.r[{}]);",
                ind, rd, method, rm, rn
            )
            .unwrap();
        }
        ArmInsn::Clz { rd, rm, .. } => {
            writeln!(out, "{}cpu.r[{}] = cpu.r[{}].leading_zeros();", ind, rd, rm).unwrap();
        }
        ArmInsn::SingleTransfer { load, byte, p, u, w, rn, rd, offset, .. } => {
            writeln!(out, "{}let base = {};", ind, arm_reg(rn, pc8)).unwrap();
            match offset {
                SingleOffset::Imm(imm) => {
                    writeln!(out, "{}let off = 0x{:08X}u32;", ind, imm).unwrap();
                }
                SingleOffset::RegImm { rm, st, amt } => {
                    writeln!(
                        out,
                        "{}let (off, _) = cpu.shift_imm(cpu.r[{}], {}, {});",
                        ind, rm, st as u8, amt
                    )
                    .unwrap();
                }
            }
            let calc = if u { "base.wrapping_add(off)" } else { "base.wrapping_sub(off)" };
            writeln!(out, "{}let wb_addr = {};", ind, calc).unwrap();
            let eff = if p { "wb_addr" } else { "base" };
            let do_wb = (!p || w) && rn != 15;
            if load {
                if byte {
                    writeln!(out, "{}let val = bus.read8({}, {}) as u32;", ind, is_arm9, eff).unwrap();
                } else {
                    writeln!(out, "{}let val = bus.read32_rot({}, {});", ind, is_arm9, eff).unwrap();
                }
                if do_wb && rn != rd {
                    writeln!(out, "{}cpu.r[{}] = wb_addr;", ind, rn).unwrap();
                }
                if rd == 15 {
                    if is_arm9 {
                        writeln!(out, "{}cpu.set_thumb((val & 1) != 0);", ind).unwrap();
                        emit_indirect_branch(out, ind, "if (val & 1) != 0 { val & !1 } else { val & !3 }");
                    } else {
                        emit_indirect_branch(out, ind, "val & !3");
                    }
                    always_branches = true;
                } else {
                    writeln!(out, "{}cpu.r[{}] = val;", ind, rd).unwrap();
                }
            } else {
                let st_val = if rd == 15 {
                    format!("0x{:08X}u32", pc.wrapping_add(12))
                } else {
                    format!("cpu.r[{}]", rd)
                };
                if byte {
                    writeln!(out, "{}bus.write8({}, {}, ({}) as u8);", ind, is_arm9, eff, st_val).unwrap();
                } else {
                    writeln!(out, "{}bus.write32({}, {}, {});", ind, is_arm9, eff, st_val).unwrap();
                }
                if do_wb {
                    writeln!(out, "{}cpu.r[{}] = wb_addr;", ind, rn).unwrap();
                }
            }
        }
        ArmInsn::HalfwordTransfer { op, p, u, w, rn, rd, offset, .. } => {
            writeln!(out, "{}let base = {};", ind, arm_reg(rn, pc8)).unwrap();
            match offset {
                HalfwordOffset::Imm(imm) => writeln!(out, "{}let off = 0x{:08X}u32;", ind, imm).unwrap(),
                HalfwordOffset::Reg(rm) => writeln!(out, "{}let off = cpu.r[{}];", ind, rm).unwrap(),
            }
            let calc = if u { "base.wrapping_add(off)" } else { "base.wrapping_sub(off)" };
            writeln!(out, "{}let wb_addr = {};", ind, calc).unwrap();
            let eff = if p { "wb_addr" } else { "base" };
            let do_wb = (!p || w) && rn != 15;
            match op {
                HalfwordOp::Strh => {
                    writeln!(out, "{}bus.write16({}, {}, cpu.r[{}] as u16);", ind, is_arm9, eff, rd).unwrap();
                    if do_wb {
                        writeln!(out, "{}cpu.r[{}] = wb_addr;", ind, rn).unwrap();
                    }
                }
                HalfwordOp::Ldrh => {
                    if is_arm9 {
                        writeln!(out, "{}let val = bus.read16(true, {}) as u32;", ind, eff).unwrap();
                    } else {
                        writeln!(out, "{}let val = bus.read16_arm7_rot({});", ind, eff).unwrap();
                    }
                    if do_wb && rn != rd {
                        writeln!(out, "{}cpu.r[{}] = wb_addr;", ind, rn).unwrap();
                    }
                    writeln!(out, "{}cpu.r[{}] = val;", ind, rd).unwrap();
                }
                HalfwordOp::Ldrsb => {
                    writeln!(out, "{}let val = bus.read8({}, {}) as i8 as i32 as u32;", ind, is_arm9, eff).unwrap();
                    if do_wb && rn != rd {
                        writeln!(out, "{}cpu.r[{}] = wb_addr;", ind, rn).unwrap();
                    }
                    writeln!(out, "{}cpu.r[{}] = val;", ind, rd).unwrap();
                }
                HalfwordOp::Ldrsh => {
                    if is_arm9 {
                        writeln!(out, "{}let val = bus.read16(true, {}) as i16 as i32 as u32;", ind, eff).unwrap();
                    } else {
                        writeln!(out, "{}let val = bus.read16_arm7_signed({});", ind, eff).unwrap();
                    }
                    if do_wb && rn != rd {
                        writeln!(out, "{}cpu.r[{}] = wb_addr;", ind, rn).unwrap();
                    }
                    writeln!(out, "{}cpu.r[{}] = val;", ind, rd).unwrap();
                }
                HalfwordOp::Ldrd => {
                    writeln!(out, "{}let a = {} & !3;", ind, eff).unwrap();
                    writeln!(out, "{}let lo = bus.read32({}, a);", ind, is_arm9).unwrap();
                    writeln!(out, "{}let hi = bus.read32({}, a.wrapping_add(4));", ind, is_arm9).unwrap();
                    if do_wb && rn != rd && rn != (rd + 1) {
                        writeln!(out, "{}cpu.r[{}] = wb_addr;", ind, rn).unwrap();
                    }
                    writeln!(out, "{}cpu.r[{}] = lo;", ind, rd).unwrap();
                    if rd + 1 < 15 {
                        writeln!(out, "{}cpu.r[{}] = hi;", ind, rd + 1).unwrap();
                    }
                }
                HalfwordOp::Strd => {
                    writeln!(out, "{}let a = {} & !3;", ind, eff).unwrap();
                    writeln!(out, "{}bus.write32({}, a, cpu.r[{}]);", ind, is_arm9, rd).unwrap();
                    if rd + 1 < 16 {
                        writeln!(out, "{}bus.write32({}, a.wrapping_add(4), cpu.r[{}]);", ind, is_arm9, rd + 1).unwrap();
                    }
                    if do_wb {
                        writeln!(out, "{}cpu.r[{}] = wb_addr;", ind, rn).unwrap();
                    }
                }
            }
        }
        ArmInsn::BlockTransfer { load, p, u, s, w, rn, mask, .. } => {
            if load {
                writeln!(
                    out,
                    "{}if let Some(target) = cpu.ldm(bus, cpu.r[{}], 0x{:04X}, {}, {}, {}, {}, {}) {{",
                    ind, rn, mask, p, u, s, w, rn
                )
                .unwrap();
                writeln!(
                    out,
                    "{}    if cpu.should_yield(bus) {{ return DispatchAction::Yield(target); }}",
                    ind
                )
                .unwrap();
                writeln!(out, "{}    return DispatchAction::Jump(target);", ind).unwrap();
                writeln!(out, "{}}}", ind).unwrap();
            } else {
                writeln!(
                    out,
                    "{}cpu.stm(bus, cpu.r[{}], 0x{:04X}, {}, {}, {}, {}, {}, 0x{:08X});",
                    ind, rn, mask, p, u, s, w, rn, pc.wrapping_add(12)
                )
                .unwrap();
            }
        }
        ArmInsn::Swp { byte, rn, rd, rm, .. } => {
            writeln!(out, "{}let addr = cpu.r[{}];", ind, rn).unwrap();
            if byte {
                writeln!(out, "{}let tmp = bus.read8({}, addr) as u32;", ind, is_arm9).unwrap();
                writeln!(out, "{}bus.write8({}, addr, cpu.r[{}] as u8);", ind, is_arm9, rm).unwrap();
            } else {
                writeln!(out, "{}let tmp = bus.read32_rot({}, addr);", ind, is_arm9).unwrap();
                writeln!(out, "{}bus.write32({}, addr, cpu.r[{}]);", ind, is_arm9, rm).unwrap();
            }
            writeln!(out, "{}cpu.r[{}] = tmp;", ind, rd).unwrap();
        }
        ArmInsn::Mrs { spsr, rd, .. } => {
            if spsr {
                writeln!(out, "{}cpu.r[{}] = cpu.spsr();", ind, rd).unwrap();
            } else {
                writeln!(out, "{}cpu.r[{}] = cpu.cpsr;", ind, rd).unwrap();
            }
        }
        ArmInsn::MsrReg { spsr, mask, rm, .. } => {
            if spsr {
                writeln!(out, "{}cpu.set_spsr_masked(cpu.r[{}], {});", ind, rm, mask).unwrap();
            } else {
                writeln!(out, "{}cpu.set_cpsr_masked(cpu.r[{}], {});", ind, rm, mask).unwrap();
            }
        }
        ArmInsn::MsrImm { spsr, mask, imm, .. } => {
            if spsr {
                writeln!(out, "{}cpu.set_spsr_masked(0x{:08X}, {});", ind, imm, mask).unwrap();
            } else {
                writeln!(out, "{}cpu.set_cpsr_masked(0x{:08X}, {});", ind, imm, mask).unwrap();
            }
        }
        ArmInsn::Mrc { cp, op1, crn, rd, crm, op2, .. } => {
            if cp == 15 {
                writeln!(
                    out,
                    "{}let val = cpu.cp15_mrc({}, {}, {}, {});",
                    ind, crn, crm, op1, op2
                )
                .unwrap();
                if rd == 15 {
                    writeln!(out, "{}cpu.cpsr = (cpu.cpsr & 0x0FFF_FFFF) | (val & 0xF000_0000);", ind).unwrap();
                } else {
                    writeln!(out, "{}cpu.r[{}] = val;", ind, rd).unwrap();
                }
            }
        }
        ArmInsn::Mcr { cp, op1, crn, rd, crm, op2, .. } => {
            if cp == 15 {
                writeln!(
                    out,
                    "{}cpu.cp15_mcr(bus, {}, {}, {}, {}, cpu.r[{}]);",
                    ind, crn, crm, op1, op2, rd
                )
                .unwrap();
                writeln!(
                    out,
                    "{}if cpu.halted {{ return DispatchAction::Yield(0x{:08X}); }}",
                    ind, next_pc
                )
                .unwrap();
            }
        }
        ArmInsn::Swi { comment, .. } => {
            writeln!(out, "{}cpu.r[15] = 0x{:08X};", ind, next_pc).unwrap();
            writeln!(out, "{}if let Some(target) = cpu.swi(bus, 0x{:06X}) {{", ind, comment).unwrap();
            writeln!(out, "{}    return DispatchAction::Jump(target);", ind).unwrap();
            writeln!(out, "{}}}", ind).unwrap();
            writeln!(
                out,
                "{}if cpu.halted {{ return DispatchAction::Yield(0x{:08X}); }}",
                ind, next_pc
            )
            .unwrap();
        }
        ArmInsn::CoprocNop { .. } | ArmInsn::BlxImm { .. } | ArmInsn::Pld | ArmInsn::Bkpt { .. } | ArmInsn::Undefined(_) => {}
    }

    if conditional {
        writeln!(out, "                }}").unwrap();
        emit_fallthrough(out, "                ", next_pc, func);
    } else if !always_branches {
        emit_fallthrough(out, "                ", next_pc, func);
    }
}

fn emit_thumb_insn(out: &mut String, insn: ThumbInsn, pc: u32, func: &FunctionInfo, is_arm9: bool) {
    let next_pc = pc.wrapping_add(2);
    let pc4 = pc.wrapping_add(4);
    let ind = "                ";

    match insn {
        ThumbInsn::ShiftImm { op, imm5, rs, rd } => {
            writeln!(
                out,
                "{}let (res, carry) = cpu.shift_imm(cpu.r[{}], {}, {});",
                ind, rs, op, imm5
            )
            .unwrap();
            writeln!(out, "{}cpu.r[{}] = res;", ind, rd).unwrap();
            if op == 0 && imm5 == 0 {
                writeln!(out, "{}cpu.set_nz(res);", ind).unwrap();
            } else {
                writeln!(out, "{}cpu.set_nzc(res, carry);", ind).unwrap();
            }
            emit_fallthrough(out, ind, next_pc, func);
        }
        ThumbInsn::AddSub { is_imm, sub, rn_or_imm, rs, rd } => {
            let rhs = if is_imm {
                format!("{}u32", rn_or_imm)
            } else {
                format!("cpu.r[{}]", rn_or_imm)
            };
            let method = if sub { "sub" } else { "add" };
            writeln!(out, "{}cpu.r[{}] = cpu.{}(cpu.r[{}], {}, true);", ind, rd, method, rs, rhs).unwrap();
            emit_fallthrough(out, ind, next_pc, func);
        }
        ThumbInsn::MovCmpAddSubImm { op, rd, imm8 } => {
            match op {
                0 => {
                    writeln!(out, "{}cpu.r[{}] = {}; cpu.set_nz({});", ind, rd, imm8, imm8).unwrap();
                }
                1 => {
                    writeln!(out, "{}let _ = cpu.sub(cpu.r[{}], {}, true);", ind, rd, imm8).unwrap();
                }
                2 => {
                    writeln!(out, "{}cpu.r[{}] = cpu.add(cpu.r[{}], {}, true);", ind, rd, rd, imm8).unwrap();
                }
                _ => {
                    writeln!(out, "{}cpu.r[{}] = cpu.sub(cpu.r[{}], {}, true);", ind, rd, rd, imm8).unwrap();
                }
            }
            emit_fallthrough(out, ind, next_pc, func);
        }
        ThumbInsn::Alu { op, rs, rd } => {
            match op {
                0 => writeln!(out, "{}cpu.r[{}] &= cpu.r[{}]; cpu.set_nz(cpu.r[{}]);", ind, rd, rs, rd).unwrap(),
                1 => writeln!(out, "{}cpu.r[{}] ^= cpu.r[{}]; cpu.set_nz(cpu.r[{}]);", ind, rd, rs, rd).unwrap(),
                2 => writeln!(out, "{}let (v, c) = cpu.shift_reg(cpu.r[{}], 0, cpu.r[{}]); cpu.r[{}] = v; cpu.set_nzc(v, c);", ind, rd, rs, rd).unwrap(),
                3 => writeln!(out, "{}let (v, c) = cpu.shift_reg(cpu.r[{}], 1, cpu.r[{}]); cpu.r[{}] = v; cpu.set_nzc(v, c);", ind, rd, rs, rd).unwrap(),
                4 => writeln!(out, "{}let (v, c) = cpu.shift_reg(cpu.r[{}], 2, cpu.r[{}]); cpu.r[{}] = v; cpu.set_nzc(v, c);", ind, rd, rs, rd).unwrap(),
                5 => writeln!(out, "{}cpu.r[{}] = cpu.adc(cpu.r[{}], cpu.r[{}], true);", ind, rd, rd, rs).unwrap(),
                6 => writeln!(out, "{}cpu.r[{}] = cpu.sbc(cpu.r[{}], cpu.r[{}], true);", ind, rd, rd, rs).unwrap(),
                7 => writeln!(out, "{}let (v, c) = cpu.shift_reg(cpu.r[{}], 3, cpu.r[{}]); cpu.r[{}] = v; cpu.set_nzc(v, c);", ind, rd, rs, rd).unwrap(),
                8 => writeln!(out, "{}cpu.set_nz(cpu.r[{}] & cpu.r[{}]);", ind, rd, rs).unwrap(),
                9 => writeln!(out, "{}cpu.r[{}] = cpu.sub(0, cpu.r[{}], true);", ind, rd, rs).unwrap(),
                10 => writeln!(out, "{}let _ = cpu.sub(cpu.r[{}], cpu.r[{}], true);", ind, rd, rs).unwrap(),
                11 => writeln!(out, "{}let _ = cpu.add(cpu.r[{}], cpu.r[{}], true);", ind, rd, rs).unwrap(),
                12 => writeln!(out, "{}cpu.r[{}] |= cpu.r[{}]; cpu.set_nz(cpu.r[{}]);", ind, rd, rs, rd).unwrap(),
                13 => writeln!(out, "{}cpu.r[{}] = cpu.r[{}].wrapping_mul(cpu.r[{}]); cpu.set_nz(cpu.r[{}]);", ind, rd, rd, rs, rd).unwrap(),
                14 => writeln!(out, "{}cpu.r[{}] &= !cpu.r[{}]; cpu.set_nz(cpu.r[{}]);", ind, rd, rs, rd).unwrap(),
                _ => writeln!(out, "{}cpu.r[{}] = !cpu.r[{}]; cpu.set_nz(cpu.r[{}]);", ind, rd, rs, rd).unwrap(),
            }
            emit_fallthrough(out, ind, next_pc, func);
        }
        ThumbInsn::HiRegOp { op, rs, rd } => {
            let rhs = arm_reg(rs, pc4);
            let lhs = arm_reg(rd, pc4);
            match op {
                0 => {
                    if rd == 15 {
                        emit_indirect_branch(out, ind, &format!("({}).wrapping_add({}) & !1", lhs, rhs));
                    } else {
                        writeln!(out, "{}cpu.r[{}] = ({}).wrapping_add({});", ind, rd, lhs, rhs).unwrap();
                        emit_fallthrough(out, ind, next_pc, func);
                    }
                }
                1 => {
                    writeln!(out, "{}let _ = cpu.sub({}, {}, true);", ind, lhs, rhs).unwrap();
                    emit_fallthrough(out, ind, next_pc, func);
                }
                _ => {
                    if rd == 15 {
                        emit_indirect_branch(out, ind, &format!("({}) & !1", rhs));
                    } else {
                        writeln!(out, "{}cpu.r[{}] = {};", ind, rd, rhs).unwrap();
                        emit_fallthrough(out, ind, next_pc, func);
                    }
                }
            }
        }
        ThumbInsn::Bx { rm } => {
            writeln!(out, "{}let addr = {};", ind, arm_reg(rm, pc4)).unwrap();
            writeln!(out, "{}cpu.set_thumb((addr & 1) != 0);", ind).unwrap();
            emit_indirect_branch(out, ind, "if (addr & 1) != 0 { addr & !1 } else { addr & !3 }");
        }
        ThumbInsn::BlxReg { rm } => {
            writeln!(out, "{}let addr = {};", ind, arm_reg(rm, pc4)).unwrap();
            writeln!(out, "{}cpu.r[14] = 0x{:08X};", ind, next_pc | 1).unwrap();
            writeln!(out, "{}cpu.set_thumb((addr & 1) != 0);", ind).unwrap();
            emit_indirect_branch(out, ind, "if (addr & 1) != 0 { addr & !1 } else { addr & !3 }");
        }
        ThumbInsn::LdrPc { rd, imm } => {
            let addr = (pc4 & !3).wrapping_add(imm);
            writeln!(out, "{}cpu.r[{}] = bus.read32({}, 0x{:08X});", ind, rd, is_arm9, addr).unwrap();
            emit_fallthrough(out, ind, next_pc, func);
        }
        ThumbInsn::LdrStrReg { op, ro, rb, rd } => {
            writeln!(out, "{}let addr = cpu.r[{}].wrapping_add(cpu.r[{}]);", ind, rb, ro).unwrap();
            match op {
                0 => writeln!(out, "{}bus.write32({}, addr, cpu.r[{}]);", ind, is_arm9, rd).unwrap(),
                1 => writeln!(out, "{}bus.write8({}, addr, cpu.r[{}] as u8);", ind, is_arm9, rd).unwrap(),
                2 => writeln!(out, "{}cpu.r[{}] = bus.read32_rot({}, addr);", ind, rd, is_arm9).unwrap(),
                _ => writeln!(out, "{}cpu.r[{}] = bus.read8({}, addr) as u32;", ind, rd, is_arm9).unwrap(),
            }
            emit_fallthrough(out, ind, next_pc, func);
        }
        ThumbInsn::LdrStrSignedHalf { op, ro, rb, rd } => {
            writeln!(out, "{}let addr = cpu.r[{}].wrapping_add(cpu.r[{}]);", ind, rb, ro).unwrap();
            match op {
                0 => writeln!(out, "{}bus.write16({}, addr, cpu.r[{}] as u16);", ind, is_arm9, rd).unwrap(),
                1 => writeln!(out, "{}cpu.r[{}] = bus.read8({}, addr) as i8 as i32 as u32;", ind, rd, is_arm9).unwrap(),
                2 => {
                    if is_arm9 {
                        writeln!(out, "{}cpu.r[{}] = bus.read16(true, addr) as u32;", ind, rd).unwrap();
                    } else {
                        writeln!(out, "{}cpu.r[{}] = bus.read16_arm7_rot(addr);", ind, rd).unwrap();
                    }
                }
                _ => {
                    if is_arm9 {
                        writeln!(out, "{}cpu.r[{}] = bus.read16(true, addr) as i16 as i32 as u32;", ind, rd).unwrap();
                    } else {
                        writeln!(out, "{}cpu.r[{}] = bus.read16_arm7_signed(addr);", ind, rd).unwrap();
                    }
                }
            }
            emit_fallthrough(out, ind, next_pc, func);
        }
        ThumbInsn::LdrStrImm { op, imm, rb, rd } => {
            writeln!(out, "{}let addr = cpu.r[{}].wrapping_add(0x{:X});", ind, rb, imm).unwrap();
            match op {
                0 => writeln!(out, "{}bus.write32({}, addr, cpu.r[{}]);", ind, is_arm9, rd).unwrap(),
                1 => writeln!(out, "{}cpu.r[{}] = bus.read32_rot({}, addr);", ind, rd, is_arm9).unwrap(),
                2 => writeln!(out, "{}bus.write8({}, addr, cpu.r[{}] as u8);", ind, is_arm9, rd).unwrap(),
                _ => writeln!(out, "{}cpu.r[{}] = bus.read8({}, addr) as u32;", ind, rd, is_arm9).unwrap(),
            }
            emit_fallthrough(out, ind, next_pc, func);
        }
        ThumbInsn::LdrStrHalfImm { load, imm, rb, rd } => {
            writeln!(out, "{}let addr = cpu.r[{}].wrapping_add(0x{:X});", ind, rb, imm).unwrap();
            if load {
                if is_arm9 {
                    writeln!(out, "{}cpu.r[{}] = bus.read16(true, addr) as u32;", ind, rd).unwrap();
                } else {
                    writeln!(out, "{}cpu.r[{}] = bus.read16_arm7_rot(addr);", ind, rd).unwrap();
                }
            } else {
                writeln!(out, "{}bus.write16({}, addr, cpu.r[{}] as u16);", ind, is_arm9, rd).unwrap();
            }
            emit_fallthrough(out, ind, next_pc, func);
        }
        ThumbInsn::LdrStrSp { load, rd, imm } => {
            writeln!(out, "{}let addr = cpu.r[13].wrapping_add(0x{:X});", ind, imm).unwrap();
            if load {
                writeln!(out, "{}cpu.r[{}] = bus.read32_rot({}, addr);", ind, rd, is_arm9).unwrap();
            } else {
                writeln!(out, "{}bus.write32({}, addr, cpu.r[{}]);", ind, is_arm9, rd).unwrap();
            }
            emit_fallthrough(out, ind, next_pc, func);
        }
        ThumbInsn::LoadAddr { sp, rd, imm } => {
            if sp {
                writeln!(out, "{}cpu.r[{}] = cpu.r[13].wrapping_add(0x{:X});", ind, rd, imm).unwrap();
            } else {
                writeln!(out, "{}cpu.r[{}] = 0x{:08X};", ind, rd, (pc4 & !3).wrapping_add(imm)).unwrap();
            }
            emit_fallthrough(out, ind, next_pc, func);
        }
        ThumbInsn::AddSp { offset } => {
            writeln!(out, "{}cpu.r[13] = cpu.r[13].wrapping_add(0x{:08X});", ind, offset as u32).unwrap();
            emit_fallthrough(out, ind, next_pc, func);
        }
        ThumbInsn::Push { lr, mask } => {
            let full_mask = (mask as u16) | if lr { 1 << 14 } else { 0 };
            writeln!(
                out,
                "{}cpu.stm(bus, cpu.r[13], 0x{:04X}, true, false, false, true, 13, 0x{:08X});",
                ind, full_mask, pc4
            )
            .unwrap();
            emit_fallthrough(out, ind, next_pc, func);
        }
        ThumbInsn::Pop { pc: pop_pc, mask } => {
            let full_mask = (mask as u16) | if pop_pc { 1 << 15 } else { 0 };
            if pop_pc {
                writeln!(
                    out,
                    "{}if let Some(target) = cpu.ldm(bus, cpu.r[13], 0x{:04X}, false, true, false, true, 13) {{",
                    ind, full_mask
                )
                .unwrap();
                writeln!(
                    out,
                    "{}    if cpu.should_yield(bus) {{ return DispatchAction::Yield(target); }}",
                    ind
                )
                .unwrap();
                writeln!(out, "{}    return DispatchAction::Jump(target);", ind).unwrap();
                writeln!(out, "{}}}", ind).unwrap();
                emit_fallthrough(out, ind, next_pc, func);
            } else {
                writeln!(
                    out,
                    "{}let _ = cpu.ldm(bus, cpu.r[13], 0x{:04X}, false, true, false, true, 13);",
                    ind, full_mask
                )
                .unwrap();
                emit_fallthrough(out, ind, next_pc, func);
            }
        }
        ThumbInsn::LdmStm { load, rb, mask } => {
            if load {
                writeln!(
                    out,
                    "{}let _ = cpu.ldm(bus, cpu.r[{}], 0x{:04X}, false, true, false, true, {});",
                    ind, rb, mask as u16, rb
                )
                .unwrap();
            } else {
                writeln!(
                    out,
                    "{}cpu.stm(bus, cpu.r[{}], 0x{:04X}, false, true, false, true, {}, 0x{:08X});",
                    ind, rb, mask as u16, rb, pc4
                )
                .unwrap();
            }
            emit_fallthrough(out, ind, next_pc, func);
        }
        ThumbInsn::BranchCond { cond, offset } => {
            let target = pc4.wrapping_add(offset as u32) & !1;
            writeln!(out, "{}if cpu.cond({}) {{", ind, cond).unwrap();
            emit_branch_to(out, "                    ", target, pc, func, true);
            writeln!(out, "{}}} else {{", ind).unwrap();
            emit_fallthrough(out, "                    ", next_pc, func);
            writeln!(out, "{}}}", ind).unwrap();
        }
        ThumbInsn::Swi { comment } => {
            writeln!(out, "{}cpu.r[15] = 0x{:08X};", ind, next_pc).unwrap();
            writeln!(out, "{}if let Some(target) = cpu.swi(bus, 0x{:02X}) {{", ind, comment).unwrap();
            writeln!(out, "{}    return DispatchAction::Jump(target);", ind).unwrap();
            writeln!(out, "{}}}", ind).unwrap();
            writeln!(
                out,
                "{}if cpu.halted {{ return DispatchAction::Yield(0x{:08X}); }}",
                ind, next_pc
            )
            .unwrap();
            emit_fallthrough(out, ind, next_pc, func);
        }
        ThumbInsn::Branch { offset } => {
            let target = pc4.wrapping_add(offset as u32) & !1;
            emit_branch_to(out, ind, target, pc, func, true);
        }
        ThumbInsn::BlPrefix { imm11 } => {
            let hi = pc4.wrapping_add((imm11 as u32) << 12);
            writeln!(out, "{}cpu.r[14] = 0x{:08X};", ind, hi).unwrap();
            emit_fallthrough(out, ind, next_pc, func);
        }
        ThumbInsn::BlSuffix { imm11 } => {
            writeln!(out, "{}let target = cpu.r[14].wrapping_add(0x{:X}) & !1;", ind, imm11 << 1).unwrap();
            writeln!(out, "{}cpu.r[14] = 0x{:08X};", ind, next_pc | 1).unwrap();
            emit_indirect_branch(out, ind, "target");
        }
        ThumbInsn::BlxSuffix { imm11 } => {
            writeln!(out, "{}let target = cpu.r[14].wrapping_add(0x{:X}) & !3;", ind, imm11 << 1).unwrap();
            writeln!(out, "{}cpu.r[14] = 0x{:08X};", ind, next_pc | 1).unwrap();
            writeln!(out, "{}cpu.set_thumb(false);", ind).unwrap();
            emit_indirect_branch(out, ind, "target");
        }
        ThumbInsn::Bkpt { .. } | ThumbInsn::Undefined(_) => {
            emit_fallthrough(out, ind, next_pc, func);
        }
    }
}
