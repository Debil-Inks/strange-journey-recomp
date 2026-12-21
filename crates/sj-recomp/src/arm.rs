//! Full ARMv5TE 32-bit instruction decoder.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShiftType {
    Lsl = 0,
    Lsr = 1,
    Asr = 2,
    Ror = 3,
}

impl ShiftType {
    pub fn from_bits(v: u8) -> Self {
        match v & 3 {
            0 => ShiftType::Lsl,
            1 => ShiftType::Lsr,
            2 => ShiftType::Asr,
            _ => ShiftType::Ror,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShifterOperand {
    /// Immediate value and whether rotation was non-zero (for carry-out).
    Imm { val: u32, rot: u8 },
    /// Register shifted by immediate amount (0..31).
    RegImm { rm: u8, st: ShiftType, amt: u8 },
    /// Register shifted by register Rs.
    RegReg { rm: u8, st: ShiftType, rs: u8 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HalfwordOffset {
    Imm(u32),
    Reg(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HalfwordOp {
    Strh,
    Ldrh,
    Ldrsb,
    Ldrsh,
    Ldrd,
    Strd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SingleOffset {
    Imm(u32),
    RegImm { rm: u8, st: ShiftType, amt: u8 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArmInsn {
    DataProc {
        cond: u8,
        op: u8,
        s: bool,
        rn: u8,
        rd: u8,
        rhs: ShifterOperand,
    },
    Mul {
        cond: u8,
        accumulate: bool,
        s: bool,
        rd: u8,
        rn: u8,
        rs: u8,
        rm: u8,
    },
    MulLong {
        cond: u8,
        signed: bool,
        accumulate: bool,
        s: bool,
        rd_hi: u8,
        rd_lo: u8,
        rs: u8,
        rm: u8,
    },
    SmlaXy {
        cond: u8,
        rd: u8,
        rn: u8,
        rs: u8,
        rm: u8,
        x: bool,
        y: bool,
    },
    SmlawY {
        cond: u8,
        rd: u8,
        rn: u8,
        rs: u8,
        rm: u8,
        y: bool,
    },
    SmulwY {
        cond: u8,
        rd: u8,
        rs: u8,
        rm: u8,
        y: bool,
    },
    SmlalXy {
        cond: u8,
        rd_hi: u8,
        rd_lo: u8,
        rs: u8,
        rm: u8,
        x: bool,
        y: bool,
    },
    SmulXy {
        cond: u8,
        rd: u8,
        rs: u8,
        rm: u8,
        x: bool,
        y: bool,
    },
    QAddSub {
        cond: u8,
        op: u8, // 0=QADD, 1=QSUB, 2=QDADD, 3=QDSUB
        rn: u8,
        rd: u8,
        rm: u8,
    },
    Clz {
        cond: u8,
        rd: u8,
        rm: u8,
    },
    Branch {
        cond: u8,
        link: bool,
        offset: i32,
    },
    BlxImm {
        offset: i32,
    },
    Bx {
        cond: u8,
        rm: u8,
    },
    BlxReg {
        cond: u8,
        rm: u8,
    },
    SingleTransfer {
        cond: u8,
        load: bool,
        byte: bool,
        p: bool,
        u: bool,
        w: bool,
        rn: u8,
        rd: u8,
        offset: SingleOffset,
    },
    HalfwordTransfer {
        cond: u8,
        op: HalfwordOp,
        p: bool,
        u: bool,
        w: bool,
        rn: u8,
        rd: u8,
        offset: HalfwordOffset,
    },
    BlockTransfer {
        cond: u8,
        load: bool,
        p: bool,
        u: bool,
        s: bool,
        w: bool,
        rn: u8,
        mask: u16,
    },
    Swp {
        cond: u8,
        byte: bool,
        rn: u8,
        rd: u8,
        rm: u8,
    },
    Mrs {
        cond: u8,
        spsr: bool,
        rd: u8,
    },
    MsrReg {
        cond: u8,
        spsr: bool,
        mask: u8,
        rm: u8,
    },
    MsrImm {
        cond: u8,
        spsr: bool,
        mask: u8,
        imm: u32,
    },
    Mrc {
        cond: u8,
        cp: u8,
        op1: u8,
        crn: u8,
        rd: u8,
        crm: u8,
        op2: u8,
    },
    Mcr {
        cond: u8,
        cp: u8,
        op1: u8,
        crn: u8,
        rd: u8,
        crm: u8,
        op2: u8,
    },
    Swi {
        cond: u8,
        comment: u32,
    },
    Pld,
    Bkpt {
        imm: u16,
    },
    CoprocNop {
        cond: u8,
    },
    Undefined(u32),
}

/// Decode a single 32-bit ARMv5TE instruction.
pub fn decode_arm(word: u32) -> ArmInsn {
    let cond = ((word >> 28) & 0xF) as u8;

    // Unconditional space (cond == 0xF) in ARMv5TE
    if cond == 0xF {
        // BLX imm: 1111 101H <imm24>
        if (word & 0xFE00_0000) == 0xFA00_0000 {
            let h = ((word >> 24) & 1) as i32;
            let imm24 = ((word & 0x00FF_FFFF) as i32) << 8 >> 8; // sign-extend 24-bit
            let offset = (imm24 << 2) | (h << 1);
            return ArmInsn::BlxImm { offset };
        }
        // PLD: 1111 01I1 U101 Rn 1111 <addr_mode>
        if (word & 0xFD70_F000) == 0xF550_F000 {
            return ArmInsn::Pld;
        }
        return ArmInsn::Undefined(word);
    }

    // BX Rm: cccc 0001 0010 1111 1111 1111 0001 Rm
    if (word & 0x0FFF_FFF0) == 0x012F_FF10 {
        return ArmInsn::Bx {
            cond,
            rm: (word & 0xF) as u8,
        };
    }

    // BLX Rm: cccc 0001 0010 1111 1111 1111 0011 Rm
    if (word & 0x0FFF_FFF0) == 0x012F_FF30 {
        return ArmInsn::BlxReg {
            cond,
            rm: (word & 0xF) as u8,
        };
    }

    // CLZ Rd, Rm: cccc 0001 0110 1111 Rd 1111 0001 Rm
    if (word & 0x0FFF_0FF0) == 0x016F_0F10 {
        return ArmInsn::Clz {
            cond,
            rd: ((word >> 12) & 0xF) as u8,
            rm: (word & 0xF) as u8,
        };
    }

    // BKPT: cccc 0001 0010 imm12 0111 imm4
    if (word & 0x0FF0_00F0) == 0x0120_0070 {
        let imm = (((word >> 4) & 0xFFF0) | (word & 0xF)) as u16;
        return ArmInsn::Bkpt { imm };
    }

    // Saturating Add/Sub: cccc 0001 0oo0 Rn Rd 0000 0101 Rm
    if (word & 0x0F90_0FF0) == 0x0100_0050 {
        return ArmInsn::QAddSub {
            cond,
            op: ((word >> 21) & 3) as u8,
            rn: ((word >> 16) & 0xF) as u8,
            rd: ((word >> 12) & 0xF) as u8,
            rm: (word & 0xF) as u8,
        };
    }

    // Enhanced DSP Multiplies: cccc 0001 0oo0 Rd Rn Rs 1yx0 Rm
    if (word & 0x0F90_0090) == 0x0100_0080 {
        let op = ((word >> 21) & 3) as u8;
        let rd = ((word >> 16) & 0xF) as u8;
        let rn = ((word >> 12) & 0xF) as u8;
        let rs = ((word >> 8) & 0xF) as u8;
        let y = ((word >> 6) & 1) != 0;
        let x = ((word >> 5) & 1) != 0;
        let rm = (word & 0xF) as u8;
        return match op {
            0 => ArmInsn::SmlaXy { cond, rd, rn, rs, rm, x, y },
            1 => {
                if !x {
                    ArmInsn::SmlawY { cond, rd, rn, rs, rm, y }
                } else {
                    ArmInsn::SmulwY { cond, rd, rs, rm, y }
                }
            }
            2 => ArmInsn::SmlalXy {
                cond,
                rd_hi: rd,
                rd_lo: rn,
                rs,
                rm,
                x,
                y,
            },
            _ => ArmInsn::SmulXy { cond, rd, rs, rm, x, y },
        };
    }

    // MRS: cccc 0001 0R00 1111 Rd 0000 0000 0000
    if (word & 0x0FBF_0FFF) == 0x010F_0000 {
        return ArmInsn::Mrs {
            cond,
            spsr: ((word >> 22) & 1) != 0,
            rd: ((word >> 12) & 0xF) as u8,
        };
    }

    // MSR (reg): cccc 0001 0R10 mask 1111 0000 0000 Rm
    if (word & 0x0FB0_FFF0) == 0x0120_F000 {
        return ArmInsn::MsrReg {
            cond,
            spsr: ((word >> 22) & 1) != 0,
            mask: ((word >> 16) & 0xF) as u8,
            rm: (word & 0xF) as u8,
        };
    }

    // MSR (imm): cccc 0011 0R10 mask 1111 rot imm8
    if (word & 0x0FB0_F000) == 0x0320_F000 {
        let rot = ((word >> 8) & 0xF) * 2;
        let imm = (word & 0xFF).rotate_right(rot);
        return ArmInsn::MsrImm {
            cond,
            spsr: ((word >> 22) & 1) != 0,
            mask: ((word >> 16) & 0xF) as u8,
            imm,
        };
    }

    // SWP / SWPB: cccc 0001 0B00 Rn Rd 0000 1001 Rm
    if (word & 0x0FB0_0FF0) == 0x0100_0090 {
        return ArmInsn::Swp {
            cond,
            byte: ((word >> 22) & 1) != 0,
            rn: ((word >> 16) & 0xF) as u8,
            rd: ((word >> 12) & 0xF) as u8,
            rm: (word & 0xF) as u8,
        };
    }

    // MUL / MLA: cccc 0000 00AS Rd Rn Rs 1001 Rm
    if (word & 0x0FC0_00F0) == 0x0000_0090 {
        return ArmInsn::Mul {
            cond,
            accumulate: ((word >> 21) & 1) != 0,
            s: ((word >> 20) & 1) != 0,
            rd: ((word >> 16) & 0xF) as u8,
            rn: ((word >> 12) & 0xF) as u8,
            rs: ((word >> 8) & 0xF) as u8,
            rm: (word & 0xF) as u8,
        };
    }

    // UMULL / UMLAL / SMULL / SMLAL: cccc 0000 1UAS RdHi RdLo Rs 1001 Rm
    if (word & 0x0F80_00F0) == 0x0080_0090 {
        return ArmInsn::MulLong {
            cond,
            signed: ((word >> 22) & 1) != 0,
            accumulate: ((word >> 21) & 1) != 0,
            s: ((word >> 20) & 1) != 0,
            rd_hi: ((word >> 16) & 0xF) as u8,
            rd_lo: ((word >> 12) & 0xF) as u8,
            rs: ((word >> 8) & 0xF) as u8,
            rm: (word & 0xF) as u8,
        };
    }

    // Halfword / Signed Byte / Doubleword Data Transfer:
    // cccc 000P UIWL Rn Rd imm4H 1SH1 imm4L/Rm (where SH != 00)
    if (word & 0x0E00_0090) == 0x0000_0090 && (word & 0x0000_0060) != 0 {
        let p = ((word >> 24) & 1) != 0;
        let u = ((word >> 23) & 1) != 0;
        let i = ((word >> 22) & 1) != 0;
        let w = ((word >> 21) & 1) != 0;
        let l = ((word >> 20) & 1) != 0;
        let sh = ((word >> 5) & 3) as u8;
        let rn = ((word >> 16) & 0xF) as u8;
        let rd = ((word >> 12) & 0xF) as u8;
        let offset = if i {
            HalfwordOffset::Imm(((word >> 4) & 0xF0) | (word & 0xF))
        } else {
            if (word & 0x0F00) != 0 {
                return ArmInsn::Undefined(word);
            }
            HalfwordOffset::Reg((word & 0xF) as u8)
        };
        let op = match (l, sh) {
            (false, 1) => HalfwordOp::Strh,
            (false, 2) => HalfwordOp::Ldrd,
            (false, 3) => HalfwordOp::Strd,
            (true, 1) => HalfwordOp::Ldrh,
            (true, 2) => HalfwordOp::Ldrsb,
            (true, 3) => HalfwordOp::Ldrsh,
            _ => return ArmInsn::Undefined(word),
        };
        return ArmInsn::HalfwordTransfer {
            cond,
            op,
            p,
            u,
            w,
            rn,
            rd,
            offset,
        };
    }

    let bits27_25 = (word >> 25) & 7;
    match bits27_25 {
        // Data Processing (register or immediate)
        0 | 1 => {
            let i = bits27_25 == 1;
            let op = ((word >> 21) & 0xF) as u8;
            let s = ((word >> 20) & 1) != 0;
            let rn = ((word >> 16) & 0xF) as u8;
            let rd = ((word >> 12) & 0xF) as u8;
            // Test ops (TST/TEQ/CMP/CMN = 8..=11) with S=0 are not valid data processing
            if (8..=11).contains(&op) && !s {
                return ArmInsn::Undefined(word);
            }
            let rhs = if i {
                let rot = (((word >> 8) & 0xF) * 2) as u8;
                let val = (word & 0xFF).rotate_right(rot as u32);
                ShifterOperand::Imm { val, rot }
            } else if (word & 0x10) == 0 {
                ShifterOperand::RegImm {
                    rm: (word & 0xF) as u8,
                    st: ShiftType::from_bits(((word >> 5) & 3) as u8),
                    amt: ((word >> 7) & 0x1F) as u8,
                }
            } else if (word & 0x80) == 0 {
                ShifterOperand::RegReg {
                    rm: (word & 0xF) as u8,
                    st: ShiftType::from_bits(((word >> 5) & 3) as u8),
                    rs: ((word >> 8) & 0xF) as u8,
                }
            } else {
                return ArmInsn::Undefined(word);
            };
            ArmInsn::DataProc {
                cond,
                op,
                s,
                rn,
                rd,
                rhs,
            }
        }
        // Single Data Transfer (LDR/STR/LDRB/STRB)
        2 | 3 => {
            let is_reg = bits27_25 == 3;
            if is_reg && (word & 0x10) != 0 {
                return ArmInsn::Undefined(word);
            }
            let p = ((word >> 24) & 1) != 0;
            let u = ((word >> 23) & 1) != 0;
            let byte = ((word >> 22) & 1) != 0;
            let w = ((word >> 21) & 1) != 0;
            let load = ((word >> 20) & 1) != 0;
            let rn = ((word >> 16) & 0xF) as u8;
            let rd = ((word >> 12) & 0xF) as u8;
            let offset = if is_reg {
                SingleOffset::RegImm {
                    rm: (word & 0xF) as u8,
                    st: ShiftType::from_bits(((word >> 5) & 3) as u8),
                    amt: ((word >> 7) & 0x1F) as u8,
                }
            } else {
                SingleOffset::Imm(word & 0xFFF)
            };
            ArmInsn::SingleTransfer {
                cond,
                load,
                byte,
                p,
                u,
                w,
                rn,
                rd,
                offset,
            }
        }
        // Block Data Transfer (LDM/STM)
        4 => ArmInsn::BlockTransfer {
            cond,
            p: ((word >> 24) & 1) != 0,
            u: ((word >> 23) & 1) != 0,
            s: ((word >> 22) & 1) != 0,
            w: ((word >> 21) & 1) != 0,
            load: ((word >> 20) & 1) != 0,
            rn: ((word >> 16) & 0xF) as u8,
            mask: (word & 0xFFFF) as u16,
        },
        // Branch (B/BL)
        5 => {
            let link = ((word >> 24) & 1) != 0;
            let imm24 = ((word & 0x00FF_FFFF) as i32) << 8 >> 8;
            ArmInsn::Branch {
                cond,
                link,
                offset: imm24 << 2,
            }
        }
        // Coprocessor Data Transfer (LDC/STC)
        6 => ArmInsn::CoprocNop { cond },
        // Coprocessor Register Transfer / Data Op / SWI
        7 => {
            if (word & 0x0100_0000) != 0 {
                ArmInsn::Swi {
                    cond,
                    comment: word & 0x00FF_FFFF,
                }
            } else if (word & 0x10) != 0 {
                let op1 = ((word >> 21) & 7) as u8;
                let load = ((word >> 20) & 1) != 0;
                let crn = ((word >> 16) & 0xF) as u8;
                let rd = ((word >> 12) & 0xF) as u8;
                let cp = ((word >> 8) & 0xF) as u8;
                let op2 = ((word >> 5) & 7) as u8;
                let crm = (word & 0xF) as u8;
                if load {
                    ArmInsn::Mrc {
                        cond,
                        cp,
                        op1,
                        crn,
                        rd,
                        crm,
                        op2,
                    }
                } else {
                    ArmInsn::Mcr {
                        cond,
                        cp,
                        op1,
                        crn,
                        rd,
                        crm,
                        op2,
                    }
                }
            } else {
                ArmInsn::CoprocNop { cond }
            }
        }
        _ => ArmInsn::Undefined(word),
    }
}
