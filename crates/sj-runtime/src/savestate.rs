//! Binary save-state serializer/deserializer with integrity checksum (zero external dependencies).

use std::collections::VecDeque;

use crate::bus::Bus;
use crate::cpu::Cpu;
use crate::dma::DmaController;
use crate::gx::{Gx, Polygon, Vertex};
use crate::ipc::Ipc;
use crate::math::MathUnit;
use crate::ppu::{Ppu, PpuEngine};
use crate::rtc::Rtc;
use crate::scheduler::Emulator;
use crate::spi::SpiBus;
use crate::spu::{Channel, Spu};
use crate::timer::Timers;

const MAGIC: &[u8; 4] = b"SJST";
const FORMAT_VERSION: u32 = 1;

fn fnv1a_64(data: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in data {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

struct Writer {
    buf: Vec<u8>,
}

impl Writer {
    fn new() -> Self {
        Self {
            buf: Vec::with_capacity(6 * 1024 * 1024),
        }
    }
    fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }
    fn bool(&mut self, v: bool) {
        self.u8(if v { 1 } else { 0 });
    }
    fn u16(&mut self, v: u16) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    fn i16(&mut self, v: i16) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    fn i32(&mut self, v: i32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    fn f32(&mut self, v: f32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    fn bytes(&mut self, s: &[u8]) {
        self.u32(s.len() as u32);
        self.buf.extend_from_slice(s);
    }
    fn opt_u32(&mut self, v: Option<u32>) {
        match v {
            Some(x) => {
                self.u8(1);
                self.u32(x);
            }
            None => self.u8(0),
        }
    }
    fn u32_slice(&mut self, s: &[u32]) {
        self.u32(s.len() as u32);
        for &v in s {
            self.u32(v);
        }
    }
    fn i32_slice(&mut self, s: &[i32]) {
        for &v in s {
            self.i32(v);
        }
    }
    fn f32_slice(&mut self, s: &[f32]) {
        for &v in s {
            self.f32(v);
        }
    }
    fn vertex(&mut self, v: &Vertex) {
        self.f32(v.x);
        self.f32(v.y);
        self.f32(v.z);
        self.f32(v.w);
        self.f32(v.r);
        self.f32(v.g);
        self.f32(v.b);
        self.f32(v.u);
        self.f32(v.v);
    }
    fn polygon(&mut self, p: &Polygon) {
        for v in &p.verts {
            self.vertex(v);
        }
        self.u32(p.count as u32);
        self.u32(p.attr);
        self.u32(p.tex_param);
        self.u32(p.pltt_base);
        self.i32_slice(&p.viewport);
    }
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| "Save state offset overflow".to_string())?;
        if end > self.data.len() {
            return Err("Unexpected EOF reading save state".to_string());
        }
        let s = &self.data[self.pos..end];
        self.pos = end;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn bool(&mut self) -> Result<bool, String> {
        Ok(self.u8()? != 0)
    }
    fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn i16(&mut self) -> Result<i16, String> {
        Ok(i16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn i32(&mut self) -> Result<i32, String> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn f32(&mut self) -> Result<f32, String> {
        Ok(f32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn opt_u32(&mut self) -> Result<Option<u32>, String> {
        if self.u8()? != 0 {
            Ok(Some(self.u32()?))
        } else {
            Ok(None)
        }
    }
    fn read_bytes_into(&mut self, dst: &mut [u8]) -> Result<(), String> {
        let len = self.u32()? as usize;
        if len != dst.len() {
            return Err(format!(
                "Save state buffer length mismatch: expected {}, got {}",
                dst.len(),
                len
            ));
        }
        dst.copy_from_slice(self.take(len)?);
        Ok(())
    }
    fn u32_vec(&mut self, max_len: usize) -> Result<Vec<u32>, String> {
        let len = self.u32()? as usize;
        if len > max_len {
            return Err(format!("Save state vector too large: {}", len));
        }
        let mut out = Vec::with_capacity(len);
        for _ in 0..len {
            out.push(self.u32()?);
        }
        Ok(out)
    }
    fn vertex(&mut self) -> Result<Vertex, String> {
        Ok(Vertex {
            x: self.f32()?,
            y: self.f32()?,
            z: self.f32()?,
            w: self.f32()?,
            r: self.f32()?,
            g: self.f32()?,
            b: self.f32()?,
            u: self.f32()?,
            v: self.f32()?,
        })
    }
    fn polygon(&mut self) -> Result<Polygon, String> {
        let verts = [
            self.vertex()?,
            self.vertex()?,
            self.vertex()?,
            self.vertex()?,
        ];
        let count = (self.u32()? as usize).min(4);
        let attr = self.u32()?;
        let tex_param = self.u32()?;
        let pltt_base = self.u32()?;
        let viewport = [self.i32()?, self.i32()?, self.i32()?, self.i32()?];
        Ok(Polygon {
            verts,
            count,
            attr,
            tex_param,
            pltt_base,
            viewport,
        })
    }
}

fn write_cpu(w: &mut Writer, cpu: &Cpu) {
    for &r in &cpu.r {
        w.u32(r);
    }
    w.u32(cpu.cpsr);
    w.i32(cpu.cycles);
    w.bool(cpu.halted);
    w.opt_u32(cpu.intr_wait_mask);
    for &r in &cpu.r_usr {
        w.u32(r);
    }
    for &r in &cpu.r_fiq {
        w.u32(r);
    }
    for &r in &cpu.r_irq {
        w.u32(r);
    }
    for &r in &cpu.r_svc {
        w.u32(r);
    }
    for &r in &cpu.r_abt {
        w.u32(r);
    }
    for &r in &cpu.r_und {
        w.u32(r);
    }
    w.u32(cpu.spsr_fiq);
    w.u32(cpu.spsr_irq);
    w.u32(cpu.spsr_svc);
    w.u32(cpu.spsr_abt);
    w.u32(cpu.spsr_und);
    w.u32(cpu.cp15_control);
    w.u32(cpu.dtcm_base);
    w.u32(cpu.dtcm_size);
    w.u32(cpu.itcm_size);
    w.bool(cpu.dtcm_enabled);
    w.bool(cpu.itcm_enabled);
    w.bool(cpu.high_vectors);
}

fn read_cpu(r: &mut Reader<'_>, cpu: &mut Cpu) -> Result<(), String> {
    for reg in &mut cpu.r {
        *reg = r.u32()?;
    }
    cpu.cpsr = r.u32()?;
    cpu.cycles = r.i32()?;
    cpu.halted = r.bool()?;
    cpu.intr_wait_mask = r.opt_u32()?;
    for reg in &mut cpu.r_usr {
        *reg = r.u32()?;
    }
    for reg in &mut cpu.r_fiq {
        *reg = r.u32()?;
    }
    for reg in &mut cpu.r_irq {
        *reg = r.u32()?;
    }
    for reg in &mut cpu.r_svc {
        *reg = r.u32()?;
    }
    for reg in &mut cpu.r_abt {
        *reg = r.u32()?;
    }
    for reg in &mut cpu.r_und {
        *reg = r.u32()?;
    }
    cpu.spsr_fiq = r.u32()?;
    cpu.spsr_irq = r.u32()?;
    cpu.spsr_svc = r.u32()?;
    cpu.spsr_abt = r.u32()?;
    cpu.spsr_und = r.u32()?;
    cpu.cp15_control = r.u32()?;
    cpu.dtcm_base = r.u32()?;
    cpu.dtcm_size = r.u32()?;
    cpu.itcm_size = r.u32()?;
    cpu.dtcm_enabled = r.bool()?;
    cpu.itcm_enabled = r.bool()?;
    cpu.high_vectors = r.bool()?;
    cpu.trace = [0; 32];
    cpu.trace_idx = 0;
    Ok(())
}

fn write_ipc(w: &mut Writer, ipc: &Ipc) {
    w.u8(ipc.sync9_out);
    w.u8(ipc.sync7_out);
    w.bool(ipc.sync9_irq_en);
    w.bool(ipc.sync7_irq_en);
    let q9: Vec<u32> = ipc.fifo_9to7.iter().copied().collect();
    let q7: Vec<u32> = ipc.fifo_7to9.iter().copied().collect();
    w.u32_slice(&q9);
    w.u32_slice(&q7);
    w.u32(ipc.last_read_9);
    w.u32(ipc.last_read_7);
    w.bool(ipc.cnt9_send_irq_en);
    w.bool(ipc.cnt9_recv_irq_en);
    w.bool(ipc.cnt9_err);
    w.bool(ipc.cnt9_enable);
    w.bool(ipc.cnt7_send_irq_en);
    w.bool(ipc.cnt7_recv_irq_en);
    w.bool(ipc.cnt7_err);
    w.bool(ipc.cnt7_enable);
}

fn read_ipc(r: &mut Reader<'_>, ipc: &mut Ipc) -> Result<(), String> {
    ipc.sync9_out = r.u8()?;
    ipc.sync7_out = r.u8()?;
    ipc.sync9_irq_en = r.bool()?;
    ipc.sync7_irq_en = r.bool()?;
    ipc.fifo_9to7 = VecDeque::from(r.u32_vec(64)?);
    ipc.fifo_7to9 = VecDeque::from(r.u32_vec(64)?);
    ipc.last_read_9 = r.u32()?;
    ipc.last_read_7 = r.u32()?;
    ipc.cnt9_send_irq_en = r.bool()?;
    ipc.cnt9_recv_irq_en = r.bool()?;
    ipc.cnt9_err = r.bool()?;
    ipc.cnt9_enable = r.bool()?;
    ipc.cnt7_send_irq_en = r.bool()?;
    ipc.cnt7_recv_irq_en = r.bool()?;
    ipc.cnt7_err = r.bool()?;
    ipc.cnt7_enable = r.bool()?;
    Ok(())
}

fn write_dma(w: &mut Writer, dma: &DmaController) {
    for ch in &dma.ch {
        w.u32(ch.sad);
        w.u32(ch.dad);
        w.u32(ch.cnt);
        w.u32(ch.internal_sad);
        w.u32(ch.internal_dad);
        w.u32(ch.internal_len);
    }
    for &f in &dma.fill {
        w.u32(f);
    }
}

fn read_dma(r: &mut Reader<'_>, dma: &mut DmaController) -> Result<(), String> {
    for ch in &mut dma.ch {
        ch.sad = r.u32()?;
        ch.dad = r.u32()?;
        ch.cnt = r.u32()?;
        ch.internal_sad = r.u32()?;
        ch.internal_dad = r.u32()?;
        ch.internal_len = r.u32()?;
    }
    for f in &mut dma.fill {
        *f = r.u32()?;
    }
    Ok(())
}

fn write_timers(w: &mut Writer, t: &Timers) {
    for ch in &t.ch {
        w.u16(ch.reload);
        w.u16(ch.counter);
        w.u16(ch.cnt);
        w.u32(ch.prescaler_acc);
    }
}

fn read_timers(r: &mut Reader<'_>, t: &mut Timers) -> Result<(), String> {
    for ch in &mut t.ch {
        ch.reload = r.u16()?;
        ch.counter = r.u16()?;
        ch.cnt = r.u16()?;
        ch.prescaler_acc = r.u32()?;
    }
    Ok(())
}

fn write_math(w: &mut Writer, m: &MathUnit) {
    w.u16(m.divcnt);
    w.u64(m.div_numer);
    w.u64(m.div_denom);
    w.u64(m.div_result);
    w.u64(m.div_rem);
    w.u16(m.sqrtcnt);
    w.u64(m.sqrt_param);
    w.u32(m.sqrt_result);
}

fn read_math(r: &mut Reader<'_>, m: &mut MathUnit) -> Result<(), String> {
    m.divcnt = r.u16()?;
    m.div_numer = r.u64()?;
    m.div_denom = r.u64()?;
    m.div_result = r.u64()?;
    m.div_rem = r.u64()?;
    m.sqrtcnt = r.u16()?;
    m.sqrt_param = r.u64()?;
    m.sqrt_result = r.u32()?;
    Ok(())
}

fn write_spi(w: &mut Writer, s: &SpiBus) {
    w.u16(s.spicnt);
    w.u8(s.spidata);
    w.u8(s.fw_cmd);
    w.u32(s.fw_pos);
    w.u32(s.fw_addr);
    w.bytes(&s.pmic_regs);
    w.u32(s.pmic_reg as u32);
    w.u32(s.pmic_pos);
    w.bool(s.pmic_read);
    w.u16(s.touch_x);
    w.u16(s.touch_y);
    w.bool(s.touch_down);
    w.u16(s.tsc_val);
    w.u8(s.tsc_byte);
}

fn read_spi(r: &mut Reader<'_>, s: &mut SpiBus) -> Result<(), String> {
    s.spicnt = r.u16()?;
    s.spidata = r.u8()?;
    s.fw_cmd = r.u8()?;
    s.fw_pos = r.u32()?;
    s.fw_addr = r.u32()?;
    r.read_bytes_into(&mut s.pmic_regs)?;
    s.pmic_reg = (r.u32()? as usize).min(7);
    s.pmic_pos = r.u32()?;
    s.pmic_read = r.bool()?;
    s.touch_x = r.u16()?;
    s.touch_y = r.u16()?;
    s.touch_down = r.bool()?;
    s.tsc_val = r.u16()?;
    s.tsc_byte = r.u8()?;
    Ok(())
}

fn write_rtc(w: &mut Writer, rtc: &Rtc) {
    w.u8(rtc.reg);
    w.bool(rtc.cs);
    w.bool(rtc.sck);
    w.bool(rtc.sio);
    w.u8(rtc.bit_count);
    w.u8(rtc.cur_byte);
    w.u8(rtc.cmd);
    w.bool(rtc.cmd_received);
    w.bytes(&rtc.data_buf);
    w.u32(rtc.data_idx as u32);
    w.u32(rtc.data_len as u32);
    w.bool(rtc.reading);
    w.u8(rtc.status1);
    w.u8(rtc.status2);
}

fn read_rtc(r: &mut Reader<'_>, rtc: &mut Rtc) -> Result<(), String> {
    rtc.reg = r.u8()?;
    rtc.cs = r.bool()?;
    rtc.sck = r.bool()?;
    rtc.sio = r.bool()?;
    rtc.bit_count = r.u8()?;
    rtc.cur_byte = r.u8()?;
    rtc.cmd = r.u8()?;
    rtc.cmd_received = r.bool()?;
    r.read_bytes_into(&mut rtc.data_buf)?;
    rtc.data_idx = (r.u32()? as usize).min(7);
    rtc.data_len = (r.u32()? as usize).min(7);
    rtc.reading = r.bool()?;
    rtc.status1 = r.u8()?;
    rtc.status2 = r.u8()?;
    Ok(())
}

fn write_ppu_engine(w: &mut Writer, e: &PpuEngine) {
    w.u32(e.dispcnt);
    for &v in &e.bgcnt {
        w.u16(v);
    }
    for &v in &e.bghofs {
        w.u16(v);
    }
    for &v in &e.bgvofs {
        w.u16(v);
    }
    for &v in &e.bgpa {
        w.i16(v);
    }
    for &v in &e.bgpb {
        w.i16(v);
    }
    for &v in &e.bgpc {
        w.i16(v);
    }
    for &v in &e.bgpd {
        w.i16(v);
    }
    w.i32_slice(&e.bgx);
    w.i32_slice(&e.bgy);
    w.i32_slice(&e.bgx_ref);
    w.i32_slice(&e.bgy_ref);
    w.u16(e.win0h);
    w.u16(e.win1h);
    w.u16(e.win0v);
    w.u16(e.win1v);
    w.u16(e.winin);
    w.u16(e.winout);
    w.u16(e.mosaic);
    w.u16(e.bldcnt);
    w.u16(e.bldalpha);
    w.u16(e.bldy);
    w.u16(e.master_bright);
}

fn read_ppu_engine(r: &mut Reader<'_>, e: &mut PpuEngine) -> Result<(), String> {
    e.dispcnt = r.u32()?;
    for v in &mut e.bgcnt {
        *v = r.u16()?;
    }
    for v in &mut e.bghofs {
        *v = r.u16()?;
    }
    for v in &mut e.bgvofs {
        *v = r.u16()?;
    }
    for v in &mut e.bgpa {
        *v = r.i16()?;
    }
    for v in &mut e.bgpb {
        *v = r.i16()?;
    }
    for v in &mut e.bgpc {
        *v = r.i16()?;
    }
    for v in &mut e.bgpd {
        *v = r.i16()?;
    }
    for v in &mut e.bgx {
        *v = r.i32()?;
    }
    for v in &mut e.bgy {
        *v = r.i32()?;
    }
    for v in &mut e.bgx_ref {
        *v = r.i32()?;
    }
    for v in &mut e.bgy_ref {
        *v = r.i32()?;
    }
    e.win0h = r.u16()?;
    e.win1h = r.u16()?;
    e.win0v = r.u16()?;
    e.win1v = r.u16()?;
    e.winin = r.u16()?;
    e.winout = r.u16()?;
    e.mosaic = r.u16()?;
    e.bldcnt = r.u16()?;
    e.bldalpha = r.u16()?;
    e.bldy = r.u16()?;
    e.master_bright = r.u16()?;
    Ok(())
}

fn write_ppu(w: &mut Writer, ppu: &Ppu) {
    write_ppu_engine(w, &ppu.engines[0]);
    write_ppu_engine(w, &ppu.engines[1]);
    w.u16(ppu.powcnt1);
    w.u32(ppu.dispcapcnt);
    w.bool(ppu.presented_top_is_a);
    w.u32_slice(&ppu.presented_top[..]);
    w.u32_slice(&ppu.presented_bottom[..]);
}

fn read_ppu(r: &mut Reader<'_>, ppu: &mut Ppu) -> Result<(), String> {
    read_ppu_engine(r, &mut ppu.engines[0])?;
    read_ppu_engine(r, &mut ppu.engines[1])?;
    ppu.powcnt1 = r.u16()?;
    ppu.dispcapcnt = r.u32()?;
    ppu.presented_top_is_a = r.bool()?;
    let top = r.u32_vec(256 * 192)?;
    let bot = r.u32_vec(256 * 192)?;
    if top.len() == ppu.presented_top.len() {
        ppu.presented_top.copy_from_slice(&top);
    }
    if bot.len() == ppu.presented_bottom.len() {
        ppu.presented_bottom.copy_from_slice(&bot);
    }
    ppu.presented_bg0_3d_meta.fill(0);
    Ok(())
}

fn write_gx(w: &mut Writer, gx: &Gx) {
    w.u16(gx.disp3dcnt);
    w.u32(gx.gxstat);
    w.u32(gx.clear_color);
    w.u16(gx.clear_depth);
    w.u32(gx.fog_color);
    w.u16(gx.fog_offset);
    w.bytes(&gx.fog_table);
    for &t in &gx.toon_table {
        w.u16(t);
    }
    for &e in &gx.edge_color {
        w.u16(e);
    }
    w.u8(gx.alpha_test_ref);
    w.bytes(&gx.shininess_table);
    w.bool(gx.shininess_enable);

    w.u32(gx.mtx_mode);
    w.i32_slice(&gx.proj_mtx);
    w.i32_slice(&gx.proj_stack[0]);
    w.u32(gx.proj_sp as u32);
    w.i32_slice(&gx.pos_mtx);
    for m in &gx.pos_stack {
        w.i32_slice(m);
    }
    w.i32_slice(&gx.dir_mtx);
    for m in &gx.dir_stack {
        w.i32_slice(m);
    }
    w.u32(gx.pos_sp as u32);
    w.i32_slice(&gx.tex_mtx);
    w.i32_slice(&gx.tex_stack[0]);
    w.i32_slice(&gx.clip_mtx);
    w.bool(gx.clip_dirty);

    w.u32(gx.packed_cmds);
    w.u8(gx.cur_cmd);
    w.u32(gx.params_needed as u32);
    for &p in &gx.params {
        w.u32(p);
    }
    w.u32(gx.param_count as u32);

    w.f32_slice(&gx.cur_color);
    w.f32_slice(&gx.cur_texcoord);
    w.i16(gx.cur_texcoord_raw[0]);
    w.i16(gx.cur_texcoord_raw[1]);
    for &v in &gx.cur_vtx {
        w.i16(v);
    }
    w.u32(gx.poly_attr_latched);
    w.u32(gx.poly_attr_next);
    w.u32(gx.tex_param);
    w.u32(gx.pltt_base);
    w.i32_slice(&gx.viewport);

    w.f32_slice(&gx.mat_diffuse);
    w.f32_slice(&gx.mat_ambient);
    w.f32_slice(&gx.mat_specular);
    w.f32_slice(&gx.mat_emission);
    for l in &gx.light_dir {
        w.f32_slice(l);
    }
    for l in &gx.light_color {
        w.f32_slice(l);
    }

    w.bool(gx.in_primitive);
    w.u32(gx.prim_type);
    w.u32(gx.prim_verts.len() as u32);
    for v in &gx.prim_verts {
        w.vertex(v);
    }
    w.u32(gx.poly_list.len() as u32);
    for p in &gx.poly_list {
        w.polygon(p);
    }
    w.u32(gx.pending_poly_list.len() as u32);
    for p in &gx.pending_poly_list {
        w.polygon(p);
    }
    w.bool(gx.swap_pending);
    w.bool(gx.swap_manual_sort);
    w.bool(gx.swap_w_buffer);
    w.i32_slice(&gx.pos_result);
    for &v in &gx.vec_result {
        w.i16(v);
    }
    w.u32_slice(&gx.fb[..]);
}

fn read_gx(r: &mut Reader<'_>, gx: &mut Gx) -> Result<(), String> {
    gx.disp3dcnt = r.u16()?;
    gx.gxstat = r.u32()?;
    gx.clear_color = r.u32()?;
    gx.clear_depth = r.u16()?;
    gx.fog_color = r.u32()?;
    gx.fog_offset = r.u16()?;
    r.read_bytes_into(&mut gx.fog_table)?;
    for t in &mut gx.toon_table {
        *t = r.u16()?;
    }
    for e in &mut gx.edge_color {
        *e = r.u16()?;
    }
    gx.alpha_test_ref = r.u8()?;
    r.read_bytes_into(&mut gx.shininess_table)?;
    gx.shininess_enable = r.bool()?;

    gx.mtx_mode = r.u32()?;
    for v in &mut gx.proj_mtx {
        *v = r.i32()?;
    }
    for v in &mut gx.proj_stack[0] {
        *v = r.i32()?;
    }
    gx.proj_sp = (r.u32()? as usize) & 1;
    for v in &mut gx.pos_mtx {
        *v = r.i32()?;
    }
    for m in &mut gx.pos_stack {
        for v in m {
            *v = r.i32()?;
        }
    }
    for v in &mut gx.dir_mtx {
        *v = r.i32()?;
    }
    for m in &mut gx.dir_stack {
        for v in m {
            *v = r.i32()?;
        }
    }
    gx.pos_sp = (r.u32()? as usize) & 31;
    for v in &mut gx.tex_mtx {
        *v = r.i32()?;
    }
    for v in &mut gx.tex_stack[0] {
        *v = r.i32()?;
    }
    for v in &mut gx.clip_mtx {
        *v = r.i32()?;
    }
    gx.clip_dirty = r.bool()?;

    gx.packed_cmds = r.u32()?;
    gx.cur_cmd = r.u8()?;
    gx.params_needed = (r.u32()? as usize).min(32);
    for p in &mut gx.params {
        *p = r.u32()?;
    }
    gx.param_count = (r.u32()? as usize).min(32);

    for v in &mut gx.cur_color {
        *v = r.f32()?;
    }
    for v in &mut gx.cur_texcoord {
        *v = r.f32()?;
    }
    gx.cur_texcoord_raw[0] = r.i16()?;
    gx.cur_texcoord_raw[1] = r.i16()?;
    for v in &mut gx.cur_vtx {
        *v = r.i16()?;
    }
    gx.poly_attr_latched = r.u32()?;
    gx.poly_attr_next = r.u32()?;
    gx.tex_param = r.u32()?;
    gx.pltt_base = r.u32()?;
    for v in &mut gx.viewport {
        *v = r.i32()?;
    }

    for v in &mut gx.mat_diffuse {
        *v = r.f32()?;
    }
    for v in &mut gx.mat_ambient {
        *v = r.f32()?;
    }
    for v in &mut gx.mat_specular {
        *v = r.f32()?;
    }
    for v in &mut gx.mat_emission {
        *v = r.f32()?;
    }
    for l in &mut gx.light_dir {
        for v in l {
            *v = r.f32()?;
        }
    }
    for l in &mut gx.light_color {
        for v in l {
            *v = r.f32()?;
        }
    }

    gx.in_primitive = r.bool()?;
    gx.prim_type = r.u32()?;
    let pv_len = r.u32()? as usize;
    if pv_len > 8192 {
        return Err("Save state prim_verts too large".to_string());
    }
    gx.prim_verts.clear();
    gx.prim_verts.reserve(pv_len);
    for _ in 0..pv_len {
        gx.prim_verts.push(r.vertex()?);
    }

    let pl_len = r.u32()? as usize;
    if pl_len > 4096 {
        return Err("Save state poly_list too large".to_string());
    }
    gx.poly_list.clear();
    gx.poly_list.reserve(pl_len);
    for _ in 0..pl_len {
        gx.poly_list.push(r.polygon()?);
    }

    let ppl_len = r.u32()? as usize;
    if ppl_len > 4096 {
        return Err("Save state pending_poly_list too large".to_string());
    }
    gx.pending_poly_list.clear();
    gx.pending_poly_list.reserve(ppl_len);
    for _ in 0..ppl_len {
        gx.pending_poly_list.push(r.polygon()?);
    }

    gx.swap_pending = r.bool()?;
    gx.swap_manual_sort = r.bool()?;
    gx.swap_w_buffer = r.bool()?;
    for v in &mut gx.pos_result {
        *v = r.i32()?;
    }
    for v in &mut gx.vec_result {
        *v = r.i16()?;
    }
    let fb = r.u32_vec(256 * 192)?;
    if fb.len() == gx.fb.len() {
        gx.fb.copy_from_slice(&fb);
    }
    Ok(())
}

fn write_spu_ch(w: &mut Writer, ch: &Channel) {
    w.u32(ch.cnt);
    w.u32(ch.sad);
    w.u16(ch.tmr);
    w.u16(ch.pnt);
    w.u32(ch.len);
    w.bool(ch.active);
    w.u32(ch.timer_acc);
    w.u32(ch.pos_bytes);
    w.u8(ch.adpcm_nibble);
    w.i32(ch.adpcm_val);
    w.i32(ch.adpcm_idx);
    w.i32(ch.adpcm_loop_val);
    w.i32(ch.adpcm_loop_idx);
    w.bool(ch.adpcm_header_read);
    w.u8(ch.psg_phase);
    w.u16(ch.lfsr);
    w.i16(ch.prev_sample);
    w.i16(ch.current_sample);
}

fn read_spu_ch(r: &mut Reader<'_>, ch: &mut Channel) -> Result<(), String> {
    ch.cnt = r.u32()?;
    ch.sad = r.u32()?;
    ch.tmr = r.u16()?;
    ch.pnt = r.u16()?;
    ch.len = r.u32()?;
    ch.active = r.bool()?;
    ch.timer_acc = r.u32()?;
    ch.pos_bytes = r.u32()?;
    ch.adpcm_nibble = r.u8()?;
    ch.adpcm_val = r.i32()?;
    ch.adpcm_idx = r.i32()?.clamp(0, 88);
    ch.adpcm_loop_val = r.i32()?;
    ch.adpcm_loop_idx = r.i32()?.clamp(0, 88);
    ch.adpcm_header_read = r.bool()?;
    ch.psg_phase = r.u8()?;
    ch.lfsr = r.u16()?;
    ch.prev_sample = r.i16()?;
    ch.current_sample = r.i16()?;
    Ok(())
}

fn write_spu(w: &mut Writer, spu: &Spu) {
    for ch in &spu.channels {
        write_spu_ch(w, ch);
    }
    w.u16(spu.soundcnt);
    w.u16(spu.soundbias);
    w.u8(spu.sndcap0cnt);
    w.u8(spu.sndcap1cnt);
    w.u32(spu.sndcap0dad);
    w.u16(spu.sndcap0len);
    w.u32(spu.sndcap1dad);
    w.u16(spu.sndcap1len);
}

fn read_spu(r: &mut Reader<'_>, spu: &mut Spu) -> Result<(), String> {
    for ch in &mut spu.channels {
        read_spu_ch(r, ch)?;
    }
    spu.soundcnt = r.u16()?;
    spu.soundbias = r.u16()?;
    spu.sndcap0cnt = r.u8()?;
    spu.sndcap1cnt = r.u8()?;
    spu.sndcap0dad = r.u32()?;
    spu.sndcap0len = r.u16()?;
    spu.sndcap1dad = r.u32()?;
    spu.sndcap1len = r.u16()?;
    Ok(())
}

fn write_bus(w: &mut Writer, bus: &Bus) {
    w.bytes(&bus.main_ram);
    w.bytes(&bus.itcm);
    w.bytes(&bus.dtcm);
    w.bytes(&bus.shared_wram);
    w.bytes(&bus.arm7_wram);
    w.bytes(&bus.palette[..]);
    w.bytes(&bus.oam[..]);

    w.bytes(&bus.vram_a);
    w.bytes(&bus.vram_b);
    w.bytes(&bus.vram_c);
    w.bytes(&bus.vram_d);
    w.bytes(&bus.vram_e);
    w.bytes(&bus.vram_f);
    w.bytes(&bus.vram_g);
    w.bytes(&bus.vram_h);
    w.bytes(&bus.vram_i);
    w.bytes(&bus.vramcnt);
    w.u8(bus.wramcnt);

    w.bool(bus.dtcm_enabled);
    w.bool(bus.itcm_enabled);
    w.u32(bus.dtcm_base);
    w.u32(bus.dtcm_size);
    w.u32(bus.itcm_size);

    w.u32(bus.ime9);
    w.u32(bus.ie9);
    w.u32(bus.if9);
    w.u32(bus.ime7);
    w.u32(bus.ie7);
    w.u32(bus.if7);

    w.u16(bus.dispstat9);
    w.u16(bus.dispstat7);
    w.u16(bus.vcount);
    w.u16(bus.keyinput);
    w.u16(bus.keycnt);
    w.u16(bus.extkeyin);
    w.u16(bus.powcnt1);
    w.u16(bus.powcnt2);
    w.u16(bus.exmemcnt);
    w.u8(bus.postflg9);
    w.u8(bus.postflg7);
    w.opt_u32(bus.active_ov9);

    write_ipc(w, &bus.ipc);
    write_dma(w, &bus.dma9);
    write_dma(w, &bus.dma7);
    write_timers(w, &bus.timer9);
    write_timers(w, &bus.timer7);
    write_math(w, &bus.math);

    // Gamecard volatile state + save_data
    w.bytes(&bus.card.save_data);
    w.u16(bus.card.auxspicnt);
    w.u8(bus.card.auxspidata);
    w.u32(bus.card.romctrl);
    w.bytes(&bus.card.cmd);
    w.u32_slice(&bus.card.data_buf);
    w.u32(bus.card.data_pos as u32);
    w.bool(bus.card.transfer_active);
    w.bool(bus.card.transfer_irq_pending);
    w.u8(bus.card.spi_cmd);
    w.u32(bus.card.spi_pos);
    w.u32(bus.card.spi_addr);
    w.bool(bus.card.spi_write_enable);

    write_spi(w, &bus.spi);
    write_rtc(w, &bus.rtc);
    write_ppu(w, &bus.ppu);
    write_gx(w, &bus.gx);
    write_spu(w, &bus.spu);
}

fn read_bus(r: &mut Reader<'_>, bus: &mut Bus) -> Result<(), String> {
    r.read_bytes_into(&mut bus.main_ram)?;
    r.read_bytes_into(&mut bus.itcm)?;
    r.read_bytes_into(&mut bus.dtcm)?;
    r.read_bytes_into(&mut bus.shared_wram)?;
    r.read_bytes_into(&mut bus.arm7_wram)?;
    r.read_bytes_into(&mut bus.palette[..])?;
    r.read_bytes_into(&mut bus.oam[..])?;

    r.read_bytes_into(&mut bus.vram_a)?;
    r.read_bytes_into(&mut bus.vram_b)?;
    r.read_bytes_into(&mut bus.vram_c)?;
    r.read_bytes_into(&mut bus.vram_d)?;
    r.read_bytes_into(&mut bus.vram_e)?;
    r.read_bytes_into(&mut bus.vram_f)?;
    r.read_bytes_into(&mut bus.vram_g)?;
    r.read_bytes_into(&mut bus.vram_h)?;
    r.read_bytes_into(&mut bus.vram_i)?;
    r.read_bytes_into(&mut bus.vramcnt)?;
    bus.wramcnt = r.u8()?;

    bus.dtcm_enabled = r.bool()?;
    bus.itcm_enabled = r.bool()?;
    bus.dtcm_base = r.u32()?;
    bus.dtcm_size = r.u32()?;
    bus.itcm_size = r.u32()?;

    bus.ime9 = r.u32()?;
    bus.ie9 = r.u32()?;
    bus.if9 = r.u32()?;
    bus.ime7 = r.u32()?;
    bus.ie7 = r.u32()?;
    bus.if7 = r.u32()?;

    bus.dispstat9 = r.u16()?;
    bus.dispstat7 = r.u16()?;
    bus.vcount = r.u16()?;
    bus.keyinput = r.u16()?;
    bus.keycnt = r.u16()?;
    bus.extkeyin = r.u16()?;
    bus.powcnt1 = r.u16()?;
    bus.powcnt2 = r.u16()?;
    bus.exmemcnt = r.u16()?;
    bus.postflg9 = r.u8()?;
    bus.postflg7 = r.u8()?;
    bus.active_ov9 = r.opt_u32()?;

    read_ipc(r, &mut bus.ipc)?;
    read_dma(r, &mut bus.dma9)?;
    read_dma(r, &mut bus.dma7)?;
    read_timers(r, &mut bus.timer9)?;
    read_timers(r, &mut bus.timer7)?;
    read_math(r, &mut bus.math)?;

    r.read_bytes_into(&mut bus.card.save_data)?;
    bus.card.save_dirty = true;
    bus.card.auxspicnt = r.u16()?;
    bus.card.auxspidata = r.u8()?;
    bus.card.romctrl = r.u32()?;
    r.read_bytes_into(&mut bus.card.cmd)?;
    bus.card.data_buf = r.u32_vec(16384)?;
    bus.card.data_pos = (r.u32()? as usize).min(bus.card.data_buf.len());
    bus.card.transfer_active = r.bool()?;
    bus.card.transfer_irq_pending = r.bool()?;
    bus.card.spi_cmd = r.u8()?;
    bus.card.spi_pos = r.u32()?;
    bus.card.spi_addr = r.u32()?;
    bus.card.spi_write_enable = r.bool()?;

    read_spi(r, &mut bus.spi)?;
    read_rtc(r, &mut bus.rtc)?;
    read_ppu(r, &mut bus.ppu)?;
    read_gx(r, &mut bus.gx)?;
    read_spu(r, &mut bus.spu)?;
    Ok(())
}

pub fn serialize(emu: &Emulator) -> Vec<u8> {
    let mut w = Writer::new();
    w.buf.extend_from_slice(MAGIC);
    w.u32(FORMAT_VERSION);
    w.u64(emu.frame_count);
    w.u64(emu.arm9_irqs);
    w.u64(emu.arm7_irqs);
    write_cpu(&mut w, &emu.arm9);
    write_cpu(&mut w, &emu.arm7);
    write_bus(&mut w, &emu.bus);
    let checksum = fnv1a_64(&w.buf);
    w.u64(checksum);
    w.buf
}

pub fn deserialize(emu: &mut Emulator, data: &[u8]) -> Result<(), String> {
    if data.len() < 16 {
        return Err("Save state file too small".to_string());
    }
    let payload_len = data.len() - 8;
    let stored_sum = u64::from_le_bytes(data[payload_len..].try_into().unwrap());
    let calc_sum = fnv1a_64(&data[..payload_len]);
    if stored_sum != calc_sum {
        return Err("Save state checksum mismatch (corrupted file)".to_string());
    }

    let mut r = Reader::new(&data[..payload_len]);
    let magic = r.take(4)?;
    if magic != MAGIC {
        return Err("Invalid save state magic header".to_string());
    }
    let version = r.u32()?;
    if version != FORMAT_VERSION {
        return Err(format!(
            "Unsupported save state version {} (expected {})",
            version, FORMAT_VERSION
        ));
    }

    let frame_count = r.u64()?;
    let arm9_irqs = r.u64()?;
    let arm7_irqs = r.u64()?;
    read_cpu(&mut r, &mut emu.arm9)?;
    read_cpu(&mut r, &mut emu.arm7)?;
    read_bus(&mut r, &mut emu.bus)?;
    emu.frame_count = frame_count;
    emu.arm9_irqs = arm9_irqs;
    emu.arm7_irqs = arm7_irqs;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cpu::RecompFn;
    use sj_nds::NdsRom;

    fn dummy_disp9(_: u32, _: Option<u32>) -> Option<RecompFn> {
        None
    }
    fn dummy_disp7(_: u32) -> Option<RecompFn> {
        None
    }

    #[test]
    fn test_savestate_roundtrip_and_checksum() {
        let mut raw = vec![0u8; 0x1000];
        raw[0x28..0x2C].copy_from_slice(&0x0200_0000u32.to_le_bytes());
        raw[0x38..0x3C].copy_from_slice(&0x0238_0000u32.to_le_bytes());
        let rom = NdsRom::from_bytes(raw).unwrap();
        let mut emu = Emulator::from_rom(&rom, None, dummy_disp9, dummy_disp7);

        emu.frame_count = 1234;
        emu.arm9.r[0] = 0xDEAD_BEEF;
        emu.bus.write32(true, 0x0200_0400, 0xCAFE_BABE);
        emu.bus.keycnt = 0xC003;

        let blob = serialize(&emu);

        // Mutate state then restore
        emu.frame_count = 0;
        emu.arm9.r[0] = 0;
        emu.bus.write32(true, 0x0200_0400, 0);
        emu.bus.keycnt = 0;

        deserialize(&mut emu, &blob).expect("Save state should load cleanly");
        assert_eq!(emu.frame_count, 1234);
        assert_eq!(emu.arm9.r[0], 0xDEAD_BEEF);
        assert_eq!(emu.bus.read32(true, 0x0200_0400), 0xCAFE_BABE);
        assert_eq!(emu.bus.keycnt, 0xC003);

        // Corrupt a byte and verify rejection
        let mut bad = blob.clone();
        bad[10] ^= 0xFF;
        assert!(deserialize(&mut emu, &bad).is_err());
    }
}
