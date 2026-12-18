/// Nintendo NitroSDK BLZ (Backwards LZ77 / `MIi_UncompressBackward`) decompressor.
pub fn decompress_blz(data: &[u8]) -> Result<Vec<u8>, String> {
    let len = data.len();
    if len < 8 {
        return Err(format!("BLZ buffer too short: {} bytes", len));
    }

    let top_and_bottom = u32::from_le_bytes(data[len - 8..len - 4].try_into().unwrap());
    let extra_size = u32::from_le_bytes(data[len - 4..len].try_into().unwrap()) as usize;

    if top_and_bottom == 0 {
        return Ok(data.to_vec());
    }

    let header_len = ((top_and_bottom >> 24) & 0xFF) as usize;
    let comp_size = (top_and_bottom & 0x00FF_FFFF) as usize;

    if header_len < 8 || header_len > len || comp_size > len || comp_size < header_len {
        return Err(format!(
            "Invalid BLZ footer: len=0x{:X}, header_len=0x{:X}, comp_size=0x{:X}, extra=0x{:X}",
            len, header_len, comp_size, extra_size
        ));
    }

    let out_len = len
        .checked_add(extra_size)
        .ok_or_else(|| "BLZ output size overflow".to_string())?;
    let mut out = vec![0u8; out_len];
    out[..len].copy_from_slice(data);

    let stop_pos = len - comp_size;
    let mut read_pos = len - header_len;
    let mut write_pos = out_len;

    while read_pos > stop_pos {
        read_pos -= 1;
        let flags = data[read_pos];
        for bit in 0..8 {
            if read_pos <= stop_pos {
                break;
            }
            if (flags & (0x80 >> bit)) != 0 {
                if read_pos < 2 {
                    return Err("BLZ unexpected EOF reading match".to_string());
                }
                read_pos -= 2;
                let b1 = data[read_pos + 1] as usize;
                let b0 = data[read_pos] as usize;
                let copy_len = ((b1 >> 4) & 0x0F) + 3;
                let disp = (((b1 & 0x0F) << 8) | b0) + 3;
                for _ in 0..copy_len {
                    if write_pos == 0 || write_pos + disp - 1 >= out_len {
                        return Err(format!(
                            "BLZ out-of-bounds match: write_pos=0x{:X}, disp=0x{:X}, out_len=0x{:X}",
                            write_pos, disp, out_len
                        ));
                    }
                    write_pos -= 1;
                    out[write_pos] = out[write_pos + disp];
                }
            } else {
                if write_pos == 0 {
                    return Err("BLZ write underflow on raw byte".to_string());
                }
                read_pos -= 1;
                write_pos -= 1;
                out[write_pos] = data[read_pos];
            }
        }
    }

    Ok(out)
}
