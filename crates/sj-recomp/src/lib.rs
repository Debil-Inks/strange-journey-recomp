pub mod analyzer;
pub mod arm;
pub mod emitter;
pub mod thumb;

use sj_nds::NdsRom;
use std::path::Path;

pub fn recompile_rom(rom_path: &Path, out_dir: &Path) -> Result<emitter::EmitStats, String> {
    let rom = NdsRom::from_file(rom_path)?;
    let analysis = analyzer::analyze_rom(&rom);
    emitter::emit_all(&analysis, out_dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyzer::{analyze_single_region, RegionKind};
    use crate::arm::{decode_arm, ArmInsn, HalfwordOp, ShiftType, ShifterOperand};
    use crate::thumb::{decode_thumb, ThumbInsn};

    #[test]
    fn test_arm_decoder_coverage() {
        // MOV R0, #1 -> E3A00001
        assert_eq!(
            decode_arm(0xE3A0_0001),
            ArmInsn::DataProc {
                cond: 0xE,
                op: 13,
                s: false,
                rn: 0,
                rd: 0,
                rhs: ShifterOperand::Imm { val: 1, rot: 0 }
            }
        );
        // BX LR -> E12FFF1E
        assert_eq!(decode_arm(0xE12F_FF1E), ArmInsn::Bx { cond: 0xE, rm: 14 });
        // BLX R3 -> E12FFF33
        assert_eq!(decode_arm(0xE12F_FF33), ArmInsn::BlxReg { cond: 0xE, rm: 3 });
        // BLX #imm (unconditional) -> FA000004
        assert_eq!(decode_arm(0xFA00_0004), ArmInsn::BlxImm { offset: 16 });
        // CLZ R1, R2 -> E16F1F12
        assert_eq!(decode_arm(0xE16F_1F12), ArmInsn::Clz { cond: 0xE, rd: 1, rm: 2 });
        // QADD R0, R1, R2 -> E1020051
        assert_eq!(
            decode_arm(0xE102_0051),
            ArmInsn::QAddSub { cond: 0xE, op: 0, rn: 2, rd: 0, rm: 1 }
        );
        // SMULBB R0, R1, R2 -> E1600281
        assert_eq!(
            decode_arm(0xE160_0281),
            ArmInsn::SmulXy { cond: 0xE, rd: 0, rs: 2, rm: 1, x: false, y: false }
        );
        // LDRH R0, [R1, #4] -> E1D100B4
        match decode_arm(0xE1D1_00B4) {
            ArmInsn::HalfwordTransfer { op: HalfwordOp::Ldrh, rn: 1, rd: 0, .. } => {}
            other => panic!("unexpected: {:?}", other),
        }
        // MRC p15, 0, R0, c1, c0, 0 -> EE110F10
        assert_eq!(
            decode_arm(0xEE11_0F10),
            ArmInsn::Mrc { cond: 0xE, cp: 15, op1: 0, crn: 1, rd: 0, crm: 0, op2: 0 }
        );
        // ADD R0, R1, R2, LSL #3 -> E0810182
        assert_eq!(
            decode_arm(0xE081_0182),
            ArmInsn::DataProc {
                cond: 0xE,
                op: 4,
                s: false,
                rn: 1,
                rd: 0,
                rhs: ShifterOperand::RegImm { rm: 2, st: ShiftType::Lsl, amt: 3 }
            }
        );
    }

    #[test]
    fn test_thumb_decoder_coverage() {
        // PUSH {r4, lr} -> B510
        assert_eq!(decode_thumb(0xB510), ThumbInsn::Push { lr: true, mask: 0x10 });
        // POP {r4, pc} -> BD10
        assert_eq!(decode_thumb(0xBD10), ThumbInsn::Pop { pc: true, mask: 0x10 });
        // BX LR -> 4770
        assert_eq!(decode_thumb(0x4770), ThumbInsn::Bx { rm: 14 });
        // BLX R3 -> 4798
        assert_eq!(decode_thumb(0x4798), ThumbInsn::BlxReg { rm: 3 });
        // SWI #5 -> DF05
        assert_eq!(decode_thumb(0xDF05), ThumbInsn::Swi { comment: 5 });
        // BL prefix F000 / suffix F804
        assert_eq!(decode_thumb(0xF000), ThumbInsn::BlPrefix { imm11: 0 });
        assert_eq!(decode_thumb(0xF804), ThumbInsn::BlSuffix { imm11: 4 });
        assert_eq!(decode_thumb(0xE804), ThumbInsn::BlxSuffix { imm11: 4 });
    }

    #[test]
    fn test_analyzer_and_emitter_roundtrip() {
        // Tiny ARM9 function:
        // 0x02000800: MOV R0, #42    (E3A0002A)
        // 0x02000804: ADD R0, R0, #1 (E2800001)
        // 0x02000808: BX LR          (E12FFF1E)
        let mut bytes = Vec::new();
        for w in [0xE3A0_002Au32, 0xE280_0001, 0xE12F_FF1E] {
            bytes.extend_from_slice(&w.to_le_bytes());
        }
        let region = analyze_single_region(
            "arm9",
            RegionKind::Arm9Static,
            true,
            0x0200_0800,
            bytes,
            &[(0x0200_0800, false)],
        );
        assert_eq!(region.functions.len(), 1);
        assert_eq!(region.functions[0].start, 0x0200_0800);
        assert_eq!(region.functions[0].end, 0x0200_080C);

        let mut out = String::new();
        let count = emitter::emit_function(&mut out, &region, &region.functions[0], "fn_02000800");
        assert_eq!(count, 3);
        assert!(out.contains("pub fn fn_02000800(cpu: &mut Cpu, bus: &mut Bus, entry_pc: u32) -> DispatchAction"));
        assert!(out.contains("cpu.set_thumb((addr & 1) != 0);"));
        assert!(out.contains("DispatchAction::Jump"));
    }

    #[test]
    fn test_halfword_reg_nonzero_reserved_bits_undefined() {
        // Valid: LDRH R0, [R1, R2] -> E19100B2 (bits 11..8 = 0)
        assert!(matches!(
            decode_arm(0xE191_00B2),
            ArmInsn::HalfwordTransfer { op: HalfwordOp::Ldrh, .. }
        ));
        // Invalid: bits 11..8 = 0x5 with I=0 -> Undefined
        assert_eq!(decode_arm(0xE191_05B2), ArmInsn::Undefined(0xE191_05B2));
    }

    #[test]
    fn test_swi_and_mcr_emit_halt_yield() {
        // 0x02000800: SWI 0x050000 (EF050000)
        // 0x02000804: MCR p15, 0, R0, c7, c0, 4 (EE070F90)
        // 0x02000808: BX LR (E12FFF1E)
        let mut bytes = Vec::new();
        for w in [0xEF05_0000u32, 0xEE07_0F90, 0xE12F_FF1E] {
            bytes.extend_from_slice(&w.to_le_bytes());
        }
        let region = analyze_single_region(
            "arm9",
            RegionKind::Arm9Static,
            true,
            0x0200_0800,
            bytes,
            &[(0x0200_0800, false)],
        );
        let mut out = String::new();
        emitter::emit_function(&mut out, &region, &region.functions[0], "fn_02000800");
        assert!(out.contains("cpu.cp15_mcr(bus, 7, 0, 0, 4, cpu.r[0]);"));
        assert!(out.contains("if cpu.halted { return DispatchAction::Yield(0x02000804); }"));
        assert!(out.contains("if cpu.halted { return DispatchAction::Yield(0x02000808); }"));
    }
}
