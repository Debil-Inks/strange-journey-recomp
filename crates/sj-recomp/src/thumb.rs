//! Full ARMv5T Thumb-16 instruction decoder (all 19 formats + BL/BLX).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThumbInsn {
    /// Format 1: Move shifted register (LSL=0, LSR=1, ASR=2)
    ShiftImm { op: u8, imm5: u8, rs: u8, rd: u8 },
    /// Format 2: Add/subtract register or 3-bit immediate
    AddSub { is_imm: bool, sub: bool, rn_or_imm: u8, rs: u8, rd: u8 },
    /// Format 3: Move/compare/add/subtract immediate (0=MOV, 1=CMP, 2=ADD, 3=SUB)
    MovCmpAddSubImm { op: u8, rd: u8, imm8: u8 },
    /// Format 4: ALU operations (op 0..15)
    Alu { op: u8, rs: u8, rd: u8 },
    /// Format 5: Hi register operations / branch exchange
    HiRegOp { op: u8, rs: u8, rd: u8 }, // op: 0=ADD, 1=CMP, 2=MOV
    Bx { rm: u8 },
    BlxReg { rm: u8 },
    /// Format 6: PC-relative load: LDR Rd, [PC, #imm8*4]
    LdrPc { rd: u8, imm: u32 },
    /// Format 7: Load/store with register offset (0=STR, 1=STRB, 2=LDR, 3=LDRB)
    LdrStrReg { op: u8, ro: u8, rb: u8, rd: u8 },
    /// Format 8: Load/store sign-extended byte/halfword (0=STRH, 1=LDSB, 2=LDRH, 3=LDSH)
    LdrStrSignedHalf { op: u8, ro: u8, rb: u8, rd: u8 },
    /// Format 9: Load/store with immediate offset (0=STR, 1=LDR, 2=STRB, 3=LDRB)
    LdrStrImm { op: u8, imm: u32, rb: u8, rd: u8 },
    /// Format 10: Load/store halfword immediate (load=false -> STRH, load=true -> LDRH)
    LdrStrHalfImm { load: bool, imm: u32, rb: u8, rd: u8 },
    /// Format 11: SP-relative load/store
    LdrStrSp { load: bool, rd: u8, imm: u32 },
    /// Format 12: Load address (sp=false -> PC, sp=true -> SP)
    LoadAddr { sp: bool, rd: u8, imm: u32 },
    /// Format 13: Add offset to stack pointer
    AddSp { offset: i32 },
    /// Format 14: Push/pop registers
    Push { lr: bool, mask: u8 },
    Pop { pc: bool, mask: u8 },
    /// Format 15: Multiple load/store (STMIA / LDMIA)
    LdmStm { load: bool, rb: u8, mask: u8 },
    /// Format 16: Conditional branch
    BranchCond { cond: u8, offset: i32 },
    /// Format 17: Software interrupt
    Swi { comment: u8 },
    /// BKPT
    Bkpt { imm: u8 },
    /// Format 18: Unconditional branch
    Branch { offset: i32 },
    /// Format 19: Long branch with link prefix (H=10): LR = PC + 4 + (sign_ext(imm11) << 12)
    BlPrefix { imm11: i32 },
    /// Format 19: Long branch with link suffix (H=11): target = LR + (imm11 << 1), LR = (PC+2)|1
    BlSuffix { imm11: u32 },
    /// Format 19 (ARMv5T): Long branch with link and exchange (H=01): target = (LR + (imm11 << 1)) & !3, ARM mode
    BlxSuffix { imm11: u32 },
    Undefined(u16),
}

/// Decode a single 16-bit Thumb instruction.
pub fn decode_thumb(half: u16) -> ThumbInsn {
    let top3 = half >> 13;
    match top3 {
        0 => {
            let op = ((half >> 11) & 3) as u8;
            if op == 3 {
                // Format 2: Add/subtract
                ThumbInsn::AddSub {
                    is_imm: ((half >> 10) & 1) != 0,
                    sub: ((half >> 9) & 1) != 0,
                    rn_or_imm: ((half >> 6) & 7) as u8,
                    rs: ((half >> 3) & 7) as u8,
                    rd: (half & 7) as u8,
                }
            } else {
                // Format 1: Move shifted register
                ThumbInsn::ShiftImm {
                    op,
                    imm5: ((half >> 6) & 0x1F) as u8,
                    rs: ((half >> 3) & 7) as u8,
                    rd: (half & 7) as u8,
                }
            }
        }
        1 => {
            // Format 3: Move/compare/add/subtract immediate
            ThumbInsn::MovCmpAddSubImm {
                op: ((half >> 11) & 3) as u8,
                rd: ((half >> 8) & 7) as u8,
                imm8: (half & 0xFF) as u8,
            }
        }
        2 => {
            let sub = (half >> 10) & 7;
            match sub {
                0 => {
                    // Format 4: ALU operations
                    ThumbInsn::Alu {
                        op: ((half >> 6) & 0xF) as u8,
                        rs: ((half >> 3) & 7) as u8,
                        rd: (half & 7) as u8,
                    }
                }
                1 => {
                    // Format 5: Hi register ops / BX / BLX
                    let op = ((half >> 8) & 3) as u8;
                    let h1 = ((half >> 7) & 1) as u8;
                    let h2 = ((half >> 6) & 1) as u8;
                    let rs = (h2 << 3) | (((half >> 3) & 7) as u8);
                    let rd = (h1 << 3) | ((half & 7) as u8);
                    if op == 3 {
                        if h1 == 0 {
                            ThumbInsn::Bx { rm: rs }
                        } else {
                            ThumbInsn::BlxReg { rm: rs }
                        }
                    } else {
                        ThumbInsn::HiRegOp { op, rs, rd }
                    }
                }
                2 | 3 => {
                    // Format 6: PC-relative load
                    ThumbInsn::LdrPc {
                        rd: ((half >> 8) & 7) as u8,
                        imm: ((half & 0xFF) as u32) << 2,
                    }
                }
                _ => {
                    let bit9 = (half >> 9) & 1;
                    let op = ((half >> 10) & 3) as u8;
                    let ro = ((half >> 6) & 7) as u8;
                    let rb = ((half >> 3) & 7) as u8;
                    let rd = (half & 7) as u8;
                    if bit9 == 0 {
                        // Format 7: Load/store with register offset
                        ThumbInsn::LdrStrReg { op, ro, rb, rd }
                    } else {
                        // Format 8: Load/store sign-extended byte/halfword
                        ThumbInsn::LdrStrSignedHalf { op, ro, rb, rd }
                    }
                }
            }
        }
        3 => {
            // Format 9: Load/store with immediate offset
            let op = ((half >> 11) & 3) as u8;
            let imm5 = ((half >> 6) & 0x1F) as u32;
            let imm = if op < 2 { imm5 << 2 } else { imm5 };
            ThumbInsn::LdrStrImm {
                op,
                imm,
                rb: ((half >> 3) & 7) as u8,
                rd: (half & 7) as u8,
            }
        }
        4 => {
            if (half & 0x1000) == 0 {
                // Format 10: Load/store halfword immediate
                ThumbInsn::LdrStrHalfImm {
                    load: ((half >> 11) & 1) != 0,
                    imm: (((half >> 6) & 0x1F) as u32) << 1,
                    rb: ((half >> 3) & 7) as u8,
                    rd: (half & 7) as u8,
                }
            } else {
                // Format 11: SP-relative load/store
                ThumbInsn::LdrStrSp {
                    load: ((half >> 11) & 1) != 0,
                    rd: ((half >> 8) & 7) as u8,
                    imm: ((half & 0xFF) as u32) << 2,
                }
            }
        }
        5 => {
            if (half & 0x1000) == 0 {
                // Format 12: Load address
                ThumbInsn::LoadAddr {
                    sp: ((half >> 11) & 1) != 0,
                    rd: ((half >> 8) & 7) as u8,
                    imm: ((half & 0xFF) as u32) << 2,
                }
            } else {
                // Misc (Format 13, 14, BKPT)
                let sub = (half >> 8) & 0xF;
                match sub {
                    0 => {
                        let imm7 = ((half & 0x7F) as i32) << 2;
                        let offset = if (half & 0x80) != 0 { -imm7 } else { imm7 };
                        ThumbInsn::AddSp { offset }
                    }
                    4 | 5 => ThumbInsn::Push {
                        lr: ((half >> 8) & 1) != 0,
                        mask: (half & 0xFF) as u8,
                    },
                    12 | 13 => ThumbInsn::Pop {
                        pc: ((half >> 8) & 1) != 0,
                        mask: (half & 0xFF) as u8,
                    },
                    14 => ThumbInsn::Bkpt {
                        imm: (half & 0xFF) as u8,
                    },
                    _ => ThumbInsn::Undefined(half),
                }
            }
        }
        6 => {
            if (half & 0x1000) == 0 {
                // Format 15: Multiple load/store
                ThumbInsn::LdmStm {
                    load: ((half >> 11) & 1) != 0,
                    rb: ((half >> 8) & 7) as u8,
                    mask: (half & 0xFF) as u8,
                }
            } else {
                let cond = ((half >> 8) & 0xF) as u8;
                if cond == 0xF {
                    // Format 17: SWI
                    ThumbInsn::Swi {
                        comment: (half & 0xFF) as u8,
                    }
                } else if cond == 0xE {
                    ThumbInsn::Undefined(half)
                } else {
                    // Format 16: Conditional branch
                    let off = ((half & 0xFF) as i8 as i32) << 1;
                    ThumbInsn::BranchCond { cond, offset: off }
                }
            }
        }
        7 => {
            let h = (half >> 11) & 3;
            match h {
                0 => {
                    // Format 18: Unconditional branch
                    let imm11 = ((half & 0x7FF) as i32) << 21 >> 21;
                    ThumbInsn::Branch { offset: imm11 << 1 }
                }
                1 => {
                    // Format 19: BLX suffix (ARMv5T)
                    ThumbInsn::BlxSuffix {
                        imm11: (half & 0x7FF) as u32,
                    }
                }
                2 => {
                    // Format 19: BL/BLX prefix
                    let imm11 = ((half & 0x7FF) as i32) << 21 >> 21;
                    ThumbInsn::BlPrefix { imm11 }
                }
                _ => {
                    // Format 19: BL suffix
                    ThumbInsn::BlSuffix {
                        imm11: (half & 0x7FF) as u32,
                    }
                }
            }
        }
        _ => ThumbInsn::Undefined(half),
    }
}
