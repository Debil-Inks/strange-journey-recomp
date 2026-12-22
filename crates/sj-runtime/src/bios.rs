use crate::bus::Bus;
use crate::cpu::Cpu;
use crate::spi::crc16_modbus;

pub fn handle_swi(cpu: &mut Cpu, bus: &mut Bus, num: u8) {
    match num {
        0x03 => {
            // WaitByLoop(r0 = count)
            let count = cpu.r[0] as i32;
            if count > 0 {
                cpu.cycles -= count.min(1000);
            }
        }
        0x04 => {
            // IntrWait(r0 = discard_old, r1 = irq_mask)
            intr_wait(cpu, bus, cpu.r[0] != 0, cpu.r[1]);
        }
        0x05 => {
            // VBlankIntrWait() -> IntrWait(1, 1)
            intr_wait(cpu, bus, true, 1);
        }
        0x06 => {
            // Halt()
            cpu.halted = true;
        }
        0x08 => {
            // SoundBias (ARM7) - no-op
        }
        0x09 => {
            // Div(r0 = num, r1 = den) -> r0 = quot, r1 = rem, r3 = |quot|
            let num = cpu.r[0] as i32;
            let den = cpu.r[1] as i32;
            if den == 0 {
                cpu.r[0] = if num < 0 { 1 } else { u32::MAX };
                cpu.r[1] = num as u32;
                cpu.r[3] = 1;
            } else if num == i32::MIN && den == -1 {
                cpu.r[0] = i32::MIN as u32;
                cpu.r[1] = 0;
                cpu.r[3] = i32::MIN as u32;
            } else {
                let q = num / den;
                let r = num % den;
                cpu.r[0] = q as u32;
                cpu.r[1] = r as u32;
                cpu.r[3] = q.unsigned_abs();
            }
        }
        0x0B => {
            // CpuSet(r0 = src, r1 = dst, r2 = cnt)
            let mut src = cpu.r[0];
            let mut dst = cpu.r[1];
            let cnt = cpu.r[2];
            let count = cnt & 0x001F_FFFF;
            let fixed = (cnt & (1 << 24)) != 0;
            let word32 = (cnt & (1 << 26)) != 0;
            if word32 {
                src &= !3;
                dst &= !3;
                for _ in 0..count {
                    let v = bus.read32(cpu.is_arm9, src);
                    bus.write32(cpu.is_arm9, dst, v);
                    if !fixed {
                        src = src.wrapping_add(4);
                    }
                    dst = dst.wrapping_add(4);
                }
            } else {
                src &= !1;
                dst &= !1;
                for _ in 0..count {
                    let v = bus.read16(cpu.is_arm9, src);
                    bus.write16(cpu.is_arm9, dst, v);
                    if !fixed {
                        src = src.wrapping_add(2);
                    }
                    dst = dst.wrapping_add(2);
                }
            }
        }
        0x0C => {
            // CpuFastSet(r0 = src, r1 = dst, r2 = cnt)
            let mut src = cpu.r[0] & !3;
            let mut dst = cpu.r[1] & !3;
            let cnt = cpu.r[2];
            let count = ((cnt & 0x001F_FFFF) + 7) & !7;
            let fixed = (cnt & (1 << 24)) != 0;
            for _ in 0..count {
                let v = bus.read32(cpu.is_arm9, src);
                bus.write32(cpu.is_arm9, dst, v);
                if !fixed {
                    src = src.wrapping_add(4);
                }
                dst = dst.wrapping_add(4);
            }
        }
        0x0D => {
            // Sqrt(r0 = val) -> r0 = isqrt(val)
            let val = cpu.r[0];
            let mut res = 0u32;
            let mut bit = 1u32 << 30;
            let mut rem = val;
            while bit > rem {
                bit >>= 2;
            }
            while bit != 0 {
                if rem >= res + bit {
                    rem -= res + bit;
                    res = (res >> 1) + bit;
                } else {
                    res >>= 1;
                }
                bit >>= 2;
            }
            cpu.r[0] = res;
        }
        0x0E => {
            // GetCRC16(r0 = initial, r1 = addr, r2 = len)
            let mut crc = cpu.r[0] as u16;
            let addr = cpu.r[1];
            let len = cpu.r[2];
            for i in 0..len {
                let b = bus.read8(cpu.is_arm9, addr.wrapping_add(i));
                crc ^= b as u16;
                for _ in 0..8 {
                    if (crc & 1) != 0 {
                        crc = (crc >> 1) ^ 0xA001;
                    } else {
                        crc >>= 1;
                    }
                }
            }
            let _ = crc16_modbus; // keep import used
            cpu.r[0] = crc as u32;
        }
        0x0F => {
            // IsDebugger() -> 0
            cpu.r[0] = 0;
        }
        0x10 => {
            // BitUnPack(r0 = src, r1 = dst, r2 = info)
            let mut src = cpu.r[0];
            let mut dst = cpu.r[1];
            let info = cpu.r[2];
            let src_len = bus.read16(cpu.is_arm9, info) as u32;
            let src_width = bus.read8(cpu.is_arm9, info.wrapping_add(2)) as u32;
            let dst_width = bus.read8(cpu.is_arm9, info.wrapping_add(3)) as u32;
            let data_offset_word = bus.read32(cpu.is_arm9, info.wrapping_add(4));
            let data_offset = data_offset_word & 0x7FFF_FFFF;
            let zero_flag = (data_offset_word & 0x8000_0000) != 0;

            if src_width == 0 || dst_width == 0 {
                return;
            }
            let src_mask = (1u32 << src_width) - 1;
            let mut out_word = 0u32;
            let mut out_bits = 0u32;

            for _ in 0..src_len {
                let byte = bus.read8(cpu.is_arm9, src) as u32;
                src = src.wrapping_add(1);
                let mut bit_pos = 0u32;
                while bit_pos < 8 {
                    let mut v = (byte >> bit_pos) & src_mask;
                    if v != 0 || zero_flag {
                        v = v.wrapping_add(data_offset);
                    }
                    out_word |= v << out_bits;
                    out_bits += dst_width;
                    if out_bits >= 32 {
                        bus.write32(cpu.is_arm9, dst, out_word);
                        dst = dst.wrapping_add(4);
                        out_word = 0;
                        out_bits = 0;
                    }
                    bit_pos += src_width;
                }
            }
        }
        0x11 => {
            // LZ77UnCompWram(r0 = src, r1 = dst)
            lz77_uncomp(cpu.is_arm9, bus, cpu.r[0], cpu.r[1], false);
        }
        0x12 => {
            // LZ77UnCompVram(r0 = src, r1 = dst)
            lz77_uncomp(cpu.is_arm9, bus, cpu.r[0], cpu.r[1], true);
        }
        0x13 => {
            // HuffUnComp(r0 = src, r1 = dst)
            huff_uncomp(cpu.is_arm9, bus, cpu.r[0], cpu.r[1]);
        }
        0x14 => {
            // RLUnCompWram(r0 = src, r1 = dst)
            rl_uncomp(cpu.is_arm9, bus, cpu.r[0], cpu.r[1], false);
        }
        0x15 => {
            // RLUnCompVram(r0 = src, r1 = dst)
            rl_uncomp(cpu.is_arm9, bus, cpu.r[0], cpu.r[1], true);
        }
        0x16 => {
            // Diff8bitUnFilterWram(r0 = src, r1 = dst)
            diff_unfilter8(cpu.is_arm9, bus, cpu.r[0], cpu.r[1], false);
        }
        0x17 => {
            // Diff8bitUnFilterVram(r0 = src, r1 = dst)
            diff_unfilter8(cpu.is_arm9, bus, cpu.r[0], cpu.r[1], true);
        }
        0x18 => {
            // Diff16bitUnFilter(r0 = src, r1 = dst)
            diff_unfilter16(cpu.is_arm9, bus, cpu.r[0], cpu.r[1]);
        }
        0x1A => {
            // GetSineTable(r0 = idx) -> r0 (ARM7)
            let idx = (cpu.r[0] & 0x3F) as f64;
            let s = (idx * std::f64::consts::FRAC_PI_2 / 64.0).sin();
            cpu.r[0] = ((s * 32767.0).round() as i32) as u32;
        }
        0x1B => {
            // GetPitchTable(r0 = idx 0..=767) -> r0 (ARM7)
            let idx = (cpu.r[0] as usize).min(767) as f64;
            let p = ((2.0f64.powf(idx / 768.0) - 1.0) * 65536.0).round() as u32;
            cpu.r[0] = p.min(0xFFFF);
        }
        0x1C => {
            // GetVolumeTable(r0 = idx 0..=723) -> r0 (ARM7)
            let idx = cpu.r[0];
            cpu.r[0] = if idx == 0 {
                0
            } else if idx >= 723 {
                127
            } else {
                let v = (10.0f64.powf((idx as f64 - 723.0) / 200.0) * 127.0).round() as u32;
                v.min(127)
            };
        }
        _ => {}
    }
}

fn intr_wait(cpu: &mut Cpu, bus: &mut Bus, discard: bool, mask: u32) {
    let flags_addr = if cpu.is_arm9 {
        cpu.dtcm_base.wrapping_add(0x3FF8)
    } else {
        0x0380_FFF8
    };
    if discard {
        let cur = bus.read32(cpu.is_arm9, flags_addr);
        bus.write32(cpu.is_arm9, flags_addr, cur & !mask);
    }
    let cur = bus.read32(cpu.is_arm9, flags_addr);
    if mask != 0 && (cur & mask) != 0 {
        bus.write32(cpu.is_arm9, flags_addr, cur & !mask);
        cpu.intr_wait_mask = None;
    } else {
        if cpu.is_arm9 {
            bus.ime9 = 1;
        } else {
            bus.ime7 = 1;
        }
        cpu.intr_wait_mask = if mask != 0 { Some(mask) } else { None };
        cpu.halted = true;
    }
}

fn lz77_uncomp(is_arm9: bool, bus: &mut Bus, mut src: u32, mut dst: u32, vram_16bit: bool) {
    let header = bus.read32(is_arm9, src);
    src = src.wrapping_add(4);
    let mut rem = header >> 8;
    let mut buf = Vec::with_capacity(rem as usize);

    while rem > 0 {
        let flags = bus.read8(is_arm9, src);
        src = src.wrapping_add(1);
        for bit in (0..8).rev() {
            if rem == 0 {
                break;
            }
            if (flags & (1 << bit)) == 0 {
                let b = bus.read8(is_arm9, src);
                src = src.wrapping_add(1);
                buf.push(b);
                rem -= 1;
            } else {
                let b1 = bus.read8(is_arm9, src) as u32;
                let b2 = bus.read8(is_arm9, src.wrapping_add(1)) as u32;
                src = src.wrapping_add(2);
                let len = ((b1 >> 4) + 3).min(rem);
                let disp = (((b1 & 0xF) << 8) | b2) + 1;
                for _ in 0..len {
                    let b = if (disp as usize) <= buf.len() {
                        buf[buf.len() - disp as usize]
                    } else {
                        0
                    };
                    buf.push(b);
                    rem -= 1;
                }
            }
        }
    }

    if vram_16bit {
        let mut i = 0;
        while i + 1 < buf.len() {
            let hw = u16::from_le_bytes([buf[i], buf[i + 1]]);
            bus.write16(is_arm9, dst, hw);
            dst = dst.wrapping_add(2);
            i += 2;
        }
        if i < buf.len() {
            bus.write16(is_arm9, dst, buf[i] as u16);
        }
    } else {
        for &b in &buf {
            bus.write8(is_arm9, dst, b);
            dst = dst.wrapping_add(1);
        }
    }
}

fn huff_uncomp(is_arm9: bool, bus: &mut Bus, src: u32, mut dst: u32) {
    let header = bus.read32(is_arm9, src);
    let data_bits = header & 0xF;
    if data_bits == 0 {
        return;
    }
    let out_size = (header >> 8) as usize;
    let tree_size = (bus.read8(is_arm9, src.wrapping_add(4)) as u32 + 1) * 2;
    let tree_base = src.wrapping_add(5);
    let mut data_pos = src.wrapping_add(4 + tree_size);

    let mut out_word = 0u32;
    let mut out_bits = 0u32;
    let mut written = 0usize;

    let mut node_off = 0u32;
    let mut cur_word = 0u32;
    let mut cur_bits = 0u32;

    while written < out_size {
        if cur_bits == 0 {
            cur_word = bus.read32(is_arm9, data_pos);
            data_pos = data_pos.wrapping_add(4);
            cur_bits = 32;
        }
        let bit = (cur_word >> 31) & 1;
        cur_word <<= 1;
        cur_bits -= 1;

        let node = bus.read8(is_arm9, tree_base.wrapping_add(node_off));
        let offset = (node & 0x3F) as u32;
        let is_leaf = if bit == 0 {
            (node & 0x80) != 0
        } else {
            (node & 0x40) != 0
        };
        let next_off = (node_off & !1) + offset * 2 + 2 + bit;
        if is_leaf {
            let val = bus.read8(is_arm9, tree_base.wrapping_add(next_off)) as u32;
            out_word |= val << out_bits;
            out_bits += data_bits;
            if out_bits >= 32 {
                bus.write32(is_arm9, dst, out_word);
                dst = dst.wrapping_add(4);
                written += 4;
                out_word = 0;
                out_bits = 0;
            }
            node_off = 0;
        } else {
            node_off = next_off;
        }
    }
}

fn rl_uncomp(is_arm9: bool, bus: &mut Bus, mut src: u32, mut dst: u32, vram_16bit: bool) {
    let header = bus.read32(is_arm9, src);
    src = src.wrapping_add(4);
    let mut rem = header >> 8;
    let mut buf = Vec::with_capacity(rem as usize);

    while rem > 0 {
        let flag = bus.read8(is_arm9, src);
        src = src.wrapping_add(1);
        if (flag & 0x80) != 0 {
            let len = (((flag & 0x7F) as u32) + 3).min(rem);
            let b = bus.read8(is_arm9, src);
            src = src.wrapping_add(1);
            for _ in 0..len {
                buf.push(b);
                rem -= 1;
            }
        } else {
            let len = (((flag & 0x7F) as u32) + 1).min(rem);
            for _ in 0..len {
                let b = bus.read8(is_arm9, src);
                src = src.wrapping_add(1);
                buf.push(b);
                rem -= 1;
            }
        }
    }

    if vram_16bit {
        let mut i = 0;
        while i + 1 < buf.len() {
            let hw = u16::from_le_bytes([buf[i], buf[i + 1]]);
            bus.write16(is_arm9, dst, hw);
            dst = dst.wrapping_add(2);
            i += 2;
        }
        if i < buf.len() {
            bus.write16(is_arm9, dst, buf[i] as u16);
        }
    } else {
        for &b in &buf {
            bus.write8(is_arm9, dst, b);
            dst = dst.wrapping_add(1);
        }
    }
}

fn diff_unfilter8(is_arm9: bool, bus: &mut Bus, mut src: u32, mut dst: u32, vram_16bit: bool) {
    let header = bus.read32(is_arm9, src);
    src = src.wrapping_add(4);
    let len = (header >> 8) as usize;
    if len == 0 {
        return;
    }
    let mut acc = 0u8;
    if vram_16bit {
        let mut i = 0usize;
        while i < len {
            let b0 = bus.read8(is_arm9, src);
            src = src.wrapping_add(1);
            acc = acc.wrapping_add(b0);
            let lo = acc as u16;
            i += 1;
            let hi = if i < len {
                let b1 = bus.read8(is_arm9, src);
                src = src.wrapping_add(1);
                acc = acc.wrapping_add(b1);
                i += 1;
                acc as u16
            } else {
                0
            };
            bus.write16(is_arm9, dst, lo | (hi << 8));
            dst = dst.wrapping_add(2);
        }
    } else {
        for _ in 0..len {
            let delta = bus.read8(is_arm9, src);
            src = src.wrapping_add(1);
            acc = acc.wrapping_add(delta);
            bus.write8(is_arm9, dst, acc);
            dst = dst.wrapping_add(1);
        }
    }
}

fn diff_unfilter16(is_arm9: bool, bus: &mut Bus, mut src: u32, mut dst: u32) {
    let header = bus.read32(is_arm9, src);
    src = src.wrapping_add(4);
    let len_bytes = (header >> 8) as usize;
    let count = len_bytes / 2;
    let mut acc = 0u16;
    for _ in 0..count {
        let delta = bus.read16(is_arm9, src);
        src = src.wrapping_add(2);
        acc = acc.wrapping_add(delta);
        bus.write16(is_arm9, dst, acc);
        dst = dst.wrapping_add(2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sj_nds::NdsRom;

    fn dummy_bus() -> Bus {
        let mut raw = vec![0u8; 0x1000];
        // minimal header: arm9_size=0, arm7_size=0, ov9_size=0
        raw[0x28..0x2C].copy_from_slice(&0x0200_0000u32.to_le_bytes());
        raw[0x38..0x3C].copy_from_slice(&0x0238_0000u32.to_le_bytes());
        let rom = NdsRom::from_bytes(raw).unwrap();
        Bus::new(&rom, None)
    }

    #[test]
    fn test_cpu_fast_set_copies_words() {
        let mut bus = dummy_bus();
        let mut cpu = Cpu::new(true);
        let src = 0x0200_1000;
        let dst = 0x0200_2000;
        for i in 0..8u32 {
            bus.write32(true, src + i * 4, 0x1122_3300 + i);
        }
        cpu.r[0] = src;
        cpu.r[1] = dst;
        cpu.r[2] = 5; // rounded up to 8 words
        handle_swi(&mut cpu, &mut bus, 0x0C);
        for i in 0..8u32 {
            assert_eq!(bus.read32(true, dst + i * 4), 0x1122_3300 + i);
        }
    }

    #[test]
    fn test_vblank_intr_wait_discards_old_flag_and_halts() {
        let mut bus = dummy_bus();
        let mut cpu = Cpu::new(true);
        let flags_addr = cpu.dtcm_base.wrapping_add(0x3FF8);
        bus.write32(true, flags_addr, 0x0000_0001);
        handle_swi(&mut cpu, &mut bus, 0x05);
        assert!(cpu.halted);
        assert_eq!(cpu.intr_wait_mask, Some(1));
        assert_eq!(bus.read32(true, flags_addr), 0);
        assert_eq!(bus.ime9, 1);
    }

    #[test]
    fn test_diff_unfilter_8_and_16() {
        let mut bus = dummy_bus();
        let mut cpu = Cpu::new(true);
        // 8-bit diff: header = (4 << 8) | 0x81, deltas [10, 5, 250 (-6), 1] -> [10, 15, 9, 10]
        let src = 0x0200_1000;
        let dst = 0x0200_2000;
        bus.write32(true, src, (4u32 << 8) | 0x81);
        for (i, &b) in [10u8, 5, 250, 1].iter().enumerate() {
            bus.write8(true, src + 4 + i as u32, b);
        }
        cpu.r[0] = src;
        cpu.r[1] = dst;
        handle_swi(&mut cpu, &mut bus, 0x16);
        assert_eq!(
            [
                bus.read8(true, dst),
                bus.read8(true, dst + 1),
                bus.read8(true, dst + 2),
                bus.read8(true, dst + 3)
            ],
            [10, 15, 9, 10]
        );

        // 16-bit diff: header = (6 << 8) | 0x82, deltas [0x100, 0x20, 0xFFF0 (-16)] -> [0x100, 0x120, 0x110]
        let src16 = 0x0200_1100;
        let dst16 = 0x0200_2100;
        bus.write32(true, src16, (6u32 << 8) | 0x82);
        bus.write16(true, src16 + 4, 0x0100);
        bus.write16(true, src16 + 6, 0x0020);
        bus.write16(true, src16 + 8, 0xFFF0);
        cpu.r[0] = src16;
        cpu.r[1] = dst16;
        handle_swi(&mut cpu, &mut bus, 0x18);
        assert_eq!(bus.read16(true, dst16), 0x0100);
        assert_eq!(bus.read16(true, dst16 + 2), 0x0120);
        assert_eq!(bus.read16(true, dst16 + 4), 0x0110);
    }
}
