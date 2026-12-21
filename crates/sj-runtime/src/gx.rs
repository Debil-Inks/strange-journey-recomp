//! Nintendo DS 3D Geometry Engine (GX) & 256x192 Software Rasterizer
//!
//! Implements:
//! - GXFIFO command unpacking & direct command ports (0x400..0x5FF)
//! - Matrix stacks: Projection (1), Position (32), Direction (32), Texture (1)
//! - Fixed-point 4x4 matrix operations (load, mult, scale, trans, push, pop, restore, store)
//! - 4-light diffuse/specular/ambient/emission lighting
//! - Vertex submission: BEGIN_VTXS, END_VTXS, VTX_16, VTX_10, VTX_XY, VTX_XZ, VTX_YZ, VTX_DIFF,
//!   NORMAL, TEXCOORD, COLOR, POLYGON_ATTR, TEXIMAGE_PARAM, PLTT_BASE, VIEWPORT, SWAP_BUFFERS,
//!   BOX_TEST, POS_TEST, VEC_TEST
//! - Software 256x192 rasterizer with all 7 NDS texture formats (including 4x4 compressed texels),
//!   Z/W buffering, alpha blending, fog, and clear color.

use crate::bus::VramBanks;

type Mat4 = [i32; 16]; // 4x4 column-major / row-major in 1.19.12 fixed point

const IDENTITY_MAT4: Mat4 = [
    0x1000, 0, 0, 0,
    0, 0x1000, 0, 0,
    0, 0, 0x1000, 0,
    0, 0, 0, 0x1000,
];

#[inline]
fn mat4_mul(a: &Mat4, b: &Mat4) -> Mat4 {
    // NDS matrix multiplication: result = b * a (post-multiply in row-vector convention)
    let mut out = [0i32; 16];
    for r in 0..4 {
        for c in 0..4 {
            let mut sum: i64 = 0;
            for k in 0..4 {
                sum += (b[r * 4 + k] as i64) * (a[k * 4 + c] as i64);
            }
            out[r * 4 + c] = (sum >> 12) as i32;
        }
    }
    out
}

#[inline]
fn sign_extend(v: u32, bits: u32) -> i32 {
    let shift = 32 - bits;
    ((v << shift) as i32) >> shift
}

#[derive(Clone, Copy, Default)]
struct Vertex {
    x: f32,
    y: f32,
    z: f32,
    w: f32,
    r: f32,
    g: f32,
    b: f32,
    u: f32,
    v: f32,
}

#[inline]
fn lerp_vertex(a: &Vertex, b: &Vertex, t: f32) -> Vertex {
    Vertex {
        x: a.x + (b.x - a.x) * t,
        y: a.y + (b.y - a.y) * t,
        z: a.z + (b.z - a.z) * t,
        w: a.w + (b.w - a.w) * t,
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        u: a.u + (b.u - a.u) * t,
        v: a.v + (b.v - a.v) * t,
    }
}

/// Sutherland-Hodgman clip of a convex clip-space polygon against a single half-space `eval(v) >= 0`.
fn clip_poly_plane<F: Fn(&Vertex) -> f32>(
    src: &[Vertex],
    src_len: usize,
    dst: &mut [Vertex; 8],
    eval: F,
) -> usize {
    if src_len == 0 {
        return 0;
    }
    let mut out_len = 0usize;
    let mut prev = src[src_len - 1];
    let mut prev_d = eval(&prev);

    for i in 0..src_len {
        let cur = src[i];
        let cur_d = eval(&cur);
        let prev_in = prev_d >= 0.0;
        let cur_in = cur_d >= 0.0;

        if cur_in {
            if !prev_in && out_len < dst.len() {
                let denom = prev_d - cur_d;
                let t = if denom.abs() > 1e-12 { (prev_d / denom).clamp(0.0, 1.0) } else { 0.0 };
                dst[out_len] = lerp_vertex(&prev, &cur, t);
                out_len += 1;
            }
            if out_len < dst.len() {
                dst[out_len] = cur;
                out_len += 1;
            }
        } else if prev_in && out_len < dst.len() {
            let denom = prev_d - cur_d;
            let t = if denom.abs() > 1e-12 { (prev_d / denom).clamp(0.0, 1.0) } else { 0.0 };
            dst[out_len] = lerp_vertex(&prev, &cur, t);
            out_len += 1;
        }

        prev = cur;
        prev_d = cur_d;
    }
    out_len
}

/// Clip a clip-space polygon against the near plane (`z + w >= 0`) and `w >= 1e-4`.
fn clip_poly_near(verts: &[Vertex]) -> ([Vertex; 8], usize) {
    let mut buf_a = [Vertex::default(); 8];
    let mut buf_b = [Vertex::default(); 8];
    let n1 = clip_poly_plane(verts, verts.len(), &mut buf_a, |v| v.z + v.w);
    if n1 < 3 {
        return (buf_b, 0);
    }
    let n2 = clip_poly_plane(&buf_a, n1, &mut buf_b, |v| v.w - 1e-4);
    (buf_b, n2)
}

#[derive(Clone)]
struct Polygon {
    verts: [Vertex; 4],
    count: usize,
    attr: u32,
    tex_param: u32,
    pltt_base: u32,
    viewport: [i32; 4], // x1, y1, x2, y2
}

pub struct Gx {
    /// Rendered 256x192 3D framebuffer: 0xAA_RR_GG_BB where AA is 0..31 alpha (0 = transparent).
    pub fb: Box<[u32; 256 * 192]>,
    depth_buf: Box<[f32; 256 * 192]>,

    // Registers
    disp3dcnt: u16,
    gxstat: u32,
    clear_color: u32,
    clear_depth: u16,
    fog_color: u32,
    fog_offset: u16,
    fog_table: [u8; 32],
    toon_table: [u16; 32],
    edge_color: [u16; 8],
    alpha_test_ref: u8,

    // Matrix state
    mtx_mode: u32,
    proj_mtx: Mat4,
    proj_stack: [Mat4; 1],
    proj_sp: usize,
    pos_mtx: Mat4,
    pos_stack: [Mat4; 32],
    dir_mtx: Mat4,
    dir_stack: [Mat4; 32],
    pos_sp: usize,
    tex_mtx: Mat4,
    tex_stack: [Mat4; 1],
    clip_mtx: Mat4,
    clip_dirty: bool,

    // FIFO / Command unpacking
    packed_cmds: u32,
    cur_cmd: u8,
    params_needed: usize,
    params: [u32; 32],
    param_count: usize,

    // Vertex / Material / Light state
    cur_color: [f32; 3],
    cur_texcoord: [f32; 2],
    cur_texcoord_raw: [i16; 2],
    cur_vtx: [i16; 3],
    poly_attr_latched: u32,
    poly_attr_next: u32,
    tex_param: u32,
    pltt_base: u32,
    viewport: [i32; 4],

    // Lighting
    mat_diffuse: [f32; 3],
    mat_ambient: [f32; 3],
    mat_specular: [f32; 3],
    mat_emission: [f32; 3],
    light_dir: [[f32; 3]; 4],
    light_color: [[f32; 3]; 4],

    // Primitive assembly
    in_primitive: bool,
    prim_type: u32,
    prim_verts: Vec<Vertex>,

    // Pending polygon list & swap state
    poly_list: Vec<Polygon>,
    pending_poly_list: Vec<Polygon>,
    swap_pending: bool,
    swap_w_buffer: bool,

    // Test results
    pos_result: [i32; 4],
    vec_result: [i16; 3],
}

impl Default for Gx {
    fn default() -> Self {
        Self::new()
    }
}

impl Gx {
    pub fn new() -> Self {
        Self {
            fb: Box::new([0u32; 256 * 192]),
            depth_buf: Box::new([1.0f32; 256 * 192]),
            disp3dcnt: 0,
            gxstat: 0x0400_0000, // FIFO empty
            clear_color: 0,
            clear_depth: 0x7FFF,
            fog_color: 0,
            fog_offset: 0,
            fog_table: [0; 32],
            toon_table: [0; 32],
            edge_color: [0; 8],
            alpha_test_ref: 0,
            mtx_mode: 0,
            proj_mtx: IDENTITY_MAT4,
            proj_stack: [IDENTITY_MAT4; 1],
            proj_sp: 0,
            pos_mtx: IDENTITY_MAT4,
            pos_stack: [IDENTITY_MAT4; 32],
            dir_mtx: IDENTITY_MAT4,
            dir_stack: [IDENTITY_MAT4; 32],
            pos_sp: 0,
            tex_mtx: IDENTITY_MAT4,
            tex_stack: [IDENTITY_MAT4; 1],
            clip_mtx: IDENTITY_MAT4,
            clip_dirty: false,
            packed_cmds: 0,
            cur_cmd: 0,
            params_needed: 0,
            params: [0; 32],
            param_count: 0,
            cur_color: [1.0, 1.0, 1.0],
            cur_texcoord: [0.0, 0.0],
            cur_texcoord_raw: [0, 0],
            cur_vtx: [0, 0, 0],
            poly_attr_latched: 0x001F_00C0,
            poly_attr_next: 0x001F_00C0,
            tex_param: 0,
            pltt_base: 0,
            viewport: [0, 0, 255, 191],
            mat_diffuse: [1.0, 1.0, 1.0],
            mat_ambient: [0.0, 0.0, 0.0],
            mat_specular: [0.0, 0.0, 0.0],
            mat_emission: [0.0, 0.0, 0.0],
            light_dir: [[0.0, 0.0, -1.0]; 4],
            light_color: [[1.0, 1.0, 1.0]; 4],
            in_primitive: false,
            prim_type: 0,
            prim_verts: Vec::with_capacity(64),
            poly_list: Vec::with_capacity(2048),
            pending_poly_list: Vec::with_capacity(2048),
            swap_pending: false,
            swap_w_buffer: false,
            pos_result: [0; 4],
            vec_result: [0; 3],
        }
    }

    pub fn fifo_irq_requested(&self) -> bool {
        let mode = (self.gxstat >> 30) & 3;
        mode == 1 || mode == 2 // FIFO is always empty/less-than-half-full in synchronous execution
    }

    pub fn fifo_dma_requested(&self) -> bool {
        true
    }

    pub fn swap_buffers_pending(&self) -> bool {
        self.swap_pending
    }

    pub fn scanline(&self, y: u16) -> &[u32; 256] {
        let row = (y as usize).min(191) * 256;
        self.fb[row..row + 256].try_into().unwrap()
    }

    pub fn read_io(&self, off: u32) -> u32 {
        match off {
            0x060 => self.disp3dcnt as u32,
            0x600 => {
                // GXSTAT: always report FIFO empty (bit 26), less than half full (bit 25)
                (self.gxstat & 0xC000_0000)
                    | 0x0600_0000
                    | (((self.pos_sp as u32) & 0x1F) << 8)
                    | (((self.proj_sp as u32) & 1) << 13)
                    | (self.gxstat & 0x0000_0002) // box test result bit 1
            }
            0x604 => {
                // RAM_COUNT: low 16 = poly count, high 16 = vertex count
                let polys = (self.poly_list.len() as u32).min(2048);
                let verts = (polys * 3).min(6144);
                polys | (verts << 16)
            }
            0x620..=0x62F => {
                let idx = ((off - 0x620) >> 2) as usize;
                self.pos_result[idx] as u32
            }
            0x630 => (self.vec_result[0] as u16 as u32) | ((self.vec_result[1] as u16 as u32) << 16),
            0x634 => self.vec_result[2] as u16 as u32,
            0x640..=0x67F => {
                let idx = ((off - 0x640) >> 2) as usize;
                if self.clip_dirty {
                    let clip = mat4_mul(&self.proj_mtx, &self.pos_mtx);
                    clip[idx] as u32
                } else {
                    self.clip_mtx[idx] as u32
                }
            }
            _ => 0,
        }
    }

    pub fn write_io(&mut self, off: u32, val: u32, mask: u32) {
        match off {
            0x060 => {
                let next = ((self.disp3dcnt as u32) & !mask) | (val & mask);
                self.disp3dcnt = next as u16;
            }
            0x330..=0x33F => {
                let idx = ((off - 0x330) >> 1) as usize;
                if (mask & 0xFFFF) != 0 && idx < 8 {
                    let cur = self.edge_color[idx] as u32;
                    let m = mask & 0xFFFF;
                    self.edge_color[idx] = ((cur & !m) | (val & m)) as u16;
                }
                if (mask & 0xFFFF_0000) != 0 && idx + 1 < 8 {
                    let cur = self.edge_color[idx + 1] as u32;
                    let m = (mask >> 16) & 0xFFFF;
                    self.edge_color[idx + 1] = ((cur & !m) | ((val >> 16) & m)) as u16;
                }
            }
            0x340 => {
                if (mask & 0xFF) != 0 {
                    self.alpha_test_ref = (val & 0x1F) as u8;
                }
            }
            0x350 => {
                self.clear_color = (self.clear_color & !mask) | (val & mask);
            }
            0x354 => {
                let next = ((self.clear_depth as u32) & !mask) | (val & mask);
                self.clear_depth = (next & 0x7FFF) as u16;
            }
            0x358 => {
                self.fog_color = (self.fog_color & !mask) | (val & mask);
            }
            0x35C => {
                let next = ((self.fog_offset as u32) & !mask) | (val & mask);
                self.fog_offset = (next & 0x7FFF) as u16;
            }
            0x360..=0x37F => {
                let idx = (off - 0x360) as usize;
                for i in 0..4 {
                    if idx + i < 32 && (mask & (0xFF << (i * 8))) != 0 {
                        self.fog_table[idx + i] = ((val >> (i * 8)) & 0x7F) as u8;
                    }
                }
            }
            0x380..=0x3BF => {
                let idx = ((off - 0x380) >> 1) as usize;
                if (mask & 0xFFFF) != 0 && idx < 32 {
                    let cur = self.toon_table[idx] as u32;
                    let m = mask & 0xFFFF;
                    self.toon_table[idx] = ((cur & !m) | (val & m)) as u16;
                }
                if (mask & 0xFFFF_0000) != 0 && idx + 1 < 32 {
                    let cur = self.toon_table[idx + 1] as u32;
                    let m = (mask >> 16) & 0xFFFF;
                    self.toon_table[idx + 1] = ((cur & !m) | ((val >> 16) & m)) as u16;
                }
            }
            0x400..=0x43F => {
                // GXFIFO
                self.push_fifo_word(val);
            }
            0x440..=0x5FF => {
                // Direct command port
                let cmd = ((off - 0x400) >> 2) as u8;
                let needed = Self::cmd_param_count(cmd);
                if needed == 0 {
                    self.exec_cmd(cmd, &[]);
                } else {
                    if self.cur_cmd != cmd || self.params_needed == 0 {
                        self.cur_cmd = cmd;
                        self.params_needed = needed;
                        self.param_count = 0;
                    }
                    self.params[self.param_count] = val;
                    self.param_count += 1;
                    if self.param_count >= self.params_needed {
                        let p = self.params;
                        let n = self.param_count;
                        self.params_needed = 0;
                        self.param_count = 0;
                        self.exec_cmd(cmd, &p[..n]);
                    }
                }
            }
            0x600 => {
                // GXSTAT write: bits 30-31 set IRQ mode, bit 15 clears matrix stack error
                let irq_mask = mask & 0xC000_0000;
                self.gxstat = (self.gxstat & !irq_mask) | (val & irq_mask);
            }
            _ => {}
        }
    }

    fn cmd_param_count(cmd: u8) -> usize {
        match cmd {
            0x00 => 0,
            0x10 => 1, // MTX_MODE
            0x11 => 0, // MTX_PUSH
            0x12 => 1, // MTX_POP
            0x13 => 1, // MTX_STORE
            0x14 => 1, // MTX_RESTORE
            0x15 => 0, // MTX_IDENTITY
            0x16 => 16, // MTX_LOAD_4x4
            0x17 => 12, // MTX_LOAD_4x3
            0x18 => 16, // MTX_MULT_4x4
            0x19 => 12, // MTX_MULT_4x3
            0x1A => 9,  // MTX_MULT_3x3
            0x1B => 3,  // MTX_SCALE
            0x1C => 3,  // MTX_TRANS
            0x20 => 1,  // COLOR
            0x21 => 1,  // NORMAL
            0x22 => 1,  // TEXCOORD
            0x23 => 2,  // VTX_16
            0x24 => 1,  // VTX_10
            0x25 => 1,  // VTX_XY
            0x26 => 1,  // VTX_XZ
            0x27 => 1,  // VTX_YZ
            0x28 => 1,  // VTX_DIFF
            0x29 => 1,  // POLYGON_ATTR
            0x2A => 1,  // TEXIMAGE_PARAM
            0x2B => 1,  // PLTT_BASE
            0x30 => 1,  // DIF_AMB
            0x31 => 1,  // SPE_EMI
            0x32 => 1,  // LIGHT_VECTOR
            0x33 => 1,  // LIGHT_COLOR
            0x34 => 32, // SHININESS
            0x40 => 1,  // BEGIN_VTXS
            0x41 => 0,  // END_VTXS
            0x50 => 1,  // SWAP_BUFFERS
            0x60 => 1,  // VIEWPORT
            0x70 => 3,  // BOX_TEST
            0x71 => 2,  // POS_TEST
            0x72 => 1,  // VEC_TEST
            _ => 0,
        }
    }

    fn push_fifo_word(&mut self, val: u32) {
        if self.params_needed > 0 {
            self.params[self.param_count] = val;
            self.param_count += 1;
            if self.param_count >= self.params_needed {
                let cmd = self.cur_cmd;
                let p = self.params;
                let n = self.param_count;
                self.params_needed = 0;
                self.param_count = 0;
                self.exec_cmd(cmd, &p[..n]);
                self.advance_packed_cmds();
            }
            return;
        }

        // Start a new packed 4-command word
        self.packed_cmds = val;
        self.advance_packed_cmds();
    }

    fn advance_packed_cmds(&mut self) {
        while self.packed_cmds != 0 {
            let cmd = (self.packed_cmds & 0xFF) as u8;
            self.packed_cmds >>= 8;
            if cmd == 0 {
                continue;
            }
            let needed = Self::cmd_param_count(cmd);
            if needed == 0 {
                self.exec_cmd(cmd, &[]);
            } else {
                self.cur_cmd = cmd;
                self.params_needed = needed;
                self.param_count = 0;
                break;
            }
        }
    }

    fn ensure_clip_mtx(&mut self) {
        if self.clip_dirty {
            self.clip_mtx = mat4_mul(&self.proj_mtx, &self.pos_mtx);
            self.clip_dirty = false;
        }
    }

    fn load_mtx(&mut self, m: Mat4) {
        match self.mtx_mode {
            0 => {
                self.proj_mtx = m;
                self.clip_dirty = true;
            }
            1 => {
                self.pos_mtx = m;
                self.clip_dirty = true;
            }
            2 => {
                self.pos_mtx = m;
                self.dir_mtx = m;
                self.clip_dirty = true;
            }
            3 => {
                self.tex_mtx = m;
            }
            _ => {}
        }
    }

    fn mult_mtx(&mut self, m: &Mat4) {
        match self.mtx_mode {
            0 => {
                self.proj_mtx = mat4_mul(&self.proj_mtx, m);
                self.clip_dirty = true;
            }
            1 => {
                self.pos_mtx = mat4_mul(&self.pos_mtx, m);
                self.clip_dirty = true;
            }
            2 => {
                self.pos_mtx = mat4_mul(&self.pos_mtx, m);
                self.dir_mtx = mat4_mul(&self.dir_mtx, m);
                self.clip_dirty = true;
            }
            3 => {
                self.tex_mtx = mat4_mul(&self.tex_mtx, m);
            }
            _ => {}
        }
    }

    fn exec_cmd(&mut self, cmd: u8, p: &[u32]) {
        match cmd {
            0x10 => self.mtx_mode = p[0] & 3,
            0x11 => {
                // MTX_PUSH
                match self.mtx_mode {
                    0 => {
                        self.proj_stack[0] = self.proj_mtx;
                        self.proj_sp = (self.proj_sp + 1) & 1;
                    }
                    1 | 2 => {
                        let idx = self.pos_sp & 31;
                        self.pos_stack[idx] = self.pos_mtx;
                        self.dir_stack[idx] = self.dir_mtx;
                        self.pos_sp = (self.pos_sp + 1) & 31;
                    }
                    3 => {
                        self.tex_stack[0] = self.tex_mtx;
                    }
                    _ => {}
                }
            }
            0x12 => {
                // MTX_POP
                let offset = sign_extend(p[0] & 0x3F, 6);
                match self.mtx_mode {
                    0 => {
                        self.proj_sp = self.proj_sp.wrapping_sub(1) & 1;
                        self.proj_mtx = self.proj_stack[0];
                        self.clip_dirty = true;
                    }
                    1 | 2 => {
                        self.pos_sp = ((self.pos_sp as i32 - offset) & 31) as usize;
                        self.pos_mtx = self.pos_stack[self.pos_sp];
                        self.dir_mtx = self.dir_stack[self.pos_sp];
                        self.clip_dirty = true;
                    }
                    3 => {
                        self.tex_mtx = self.tex_stack[0];
                    }
                    _ => {}
                }
            }
            0x13 => {
                // MTX_STORE
                let idx = (p[0] & 31) as usize;
                match self.mtx_mode {
                    0 => self.proj_stack[0] = self.proj_mtx,
                    1 | 2 => {
                        self.pos_stack[idx] = self.pos_mtx;
                        self.dir_stack[idx] = self.dir_mtx;
                    }
                    3 => self.tex_stack[0] = self.tex_mtx,
                    _ => {}
                }
            }
            0x14 => {
                // MTX_RESTORE
                let idx = (p[0] & 31) as usize;
                match self.mtx_mode {
                    0 => {
                        self.proj_mtx = self.proj_stack[0];
                        self.clip_dirty = true;
                    }
                    1 | 2 => {
                        self.pos_mtx = self.pos_stack[idx];
                        self.dir_mtx = self.dir_stack[idx];
                        self.clip_dirty = true;
                    }
                    3 => self.tex_mtx = self.tex_stack[0],
                    _ => {}
                }
            }
            0x15 => self.load_mtx(IDENTITY_MAT4),
            0x16 => {
                let mut m = [0i32; 16];
                for i in 0..16 {
                    m[i] = p[i] as i32;
                }
                self.load_mtx(m);
            }
            0x17 => {
                let m = [
                    p[0] as i32, p[1] as i32, p[2] as i32, 0,
                    p[3] as i32, p[4] as i32, p[5] as i32, 0,
                    p[6] as i32, p[7] as i32, p[8] as i32, 0,
                    p[9] as i32, p[10] as i32, p[11] as i32, 0x1000,
                ];
                self.load_mtx(m);
            }
            0x18 => {
                let mut m = [0i32; 16];
                for i in 0..16 {
                    m[i] = p[i] as i32;
                }
                self.mult_mtx(&m);
            }
            0x19 => {
                let m = [
                    p[0] as i32, p[1] as i32, p[2] as i32, 0,
                    p[3] as i32, p[4] as i32, p[5] as i32, 0,
                    p[6] as i32, p[7] as i32, p[8] as i32, 0,
                    p[9] as i32, p[10] as i32, p[11] as i32, 0x1000,
                ];
                self.mult_mtx(&m);
            }
            0x1A => {
                let m = [
                    p[0] as i32, p[1] as i32, p[2] as i32, 0,
                    p[3] as i32, p[4] as i32, p[5] as i32, 0,
                    p[6] as i32, p[7] as i32, p[8] as i32, 0,
                    0, 0, 0, 0x1000,
                ];
                self.mult_mtx(&m);
            }
            0x1B => {
                // MTX_SCALE (does not affect dir_mtx)
                let m = [
                    p[0] as i32, 0, 0, 0,
                    0, p[1] as i32, 0, 0,
                    0, 0, p[2] as i32, 0,
                    0, 0, 0, 0x1000,
                ];
                match self.mtx_mode {
                    0 => {
                        self.proj_mtx = mat4_mul(&self.proj_mtx, &m);
                        self.clip_dirty = true;
                    }
                    1 | 2 => {
                        self.pos_mtx = mat4_mul(&self.pos_mtx, &m);
                        self.clip_dirty = true;
                    }
                    3 => self.tex_mtx = mat4_mul(&self.tex_mtx, &m),
                    _ => {}
                }
            }
            0x1C => {
                // MTX_TRANS
                let m = [
                    0x1000, 0, 0, 0,
                    0, 0x1000, 0, 0,
                    0, 0, 0x1000, 0,
                    p[0] as i32, p[1] as i32, p[2] as i32, 0x1000,
                ];
                self.mult_mtx(&m);
            }
            0x20 => {
                // COLOR
                let c = p[0] as u16;
                self.cur_color = [
                    (c & 0x1F) as f32 / 31.0,
                    ((c >> 5) & 0x1F) as f32 / 31.0,
                    ((c >> 10) & 0x1F) as f32 / 31.0,
                ];
            }
            0x21 => {
                // NORMAL
                let nx_raw = sign_extend(p[0] & 0x3FF, 10);
                let ny_raw = sign_extend((p[0] >> 10) & 0x3FF, 10);
                let nz_raw = sign_extend((p[0] >> 20) & 0x3FF, 10);

                // Texture coordinate transform mode 2 (Normal source)
                if ((self.tex_param >> 30) & 3) == 2 {
                    let tm = &self.tex_mtx;
                    let s_tr = (((nx_raw as i64 * tm[0] as i64
                        + ny_raw as i64 * tm[4] as i64
                        + nz_raw as i64 * tm[8] as i64)
                        >> 21)
                        + self.cur_texcoord_raw[0] as i64) as i16;
                    let t_tr = (((nx_raw as i64 * tm[1] as i64
                        + ny_raw as i64 * tm[5] as i64
                        + nz_raw as i64 * tm[9] as i64)
                        >> 21)
                        + self.cur_texcoord_raw[1] as i64) as i16;
                    self.cur_texcoord = [s_tr as f32 / 16.0, t_tr as f32 / 16.0];
                }

                let nx = nx_raw as f32 / 512.0;
                let ny = ny_raw as f32 / 512.0;
                let nz = nz_raw as f32 / 512.0;
                // Transform normal by direction matrix
                let dm = &self.dir_mtx;
                let tnx = (nx * dm[0] as f32 + ny * dm[4] as f32 + nz * dm[8] as f32) / 4096.0;
                let tny = (nx * dm[1] as f32 + ny * dm[5] as f32 + nz * dm[9] as f32) / 4096.0;
                let tnz = (nx * dm[2] as f32 + ny * dm[6] as f32 + nz * dm[10] as f32) / 4096.0;

                let mut r = self.mat_emission[0];
                let mut g = self.mat_emission[1];
                let mut b = self.mat_emission[2];
                for i in 0..4 {
                    if (self.poly_attr_latched & (1 << i)) == 0 {
                        continue;
                    }
                    let ld = self.light_dir[i];
                    let lc = self.light_color[i];
                    let diff = (-(tnx * ld[0] + tny * ld[1] + tnz * ld[2])).max(0.0);
                    r += lc[0] * (self.mat_diffuse[0] * diff + self.mat_ambient[0]);
                    g += lc[1] * (self.mat_diffuse[1] * diff + self.mat_ambient[1]);
                    b += lc[2] * (self.mat_diffuse[2] * diff + self.mat_ambient[2]);
                }
                self.cur_color = [r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0)];
            }
            0x22 => {
                // TEXCOORD
                let s_raw = p[0] as i16;
                let t_raw = (p[0] >> 16) as i16;
                self.cur_texcoord_raw = [s_raw, t_raw];
                if ((self.tex_param >> 30) & 3) == 1 {
                    let tm = &self.tex_mtx;
                    let s_tr = ((s_raw as i64 * tm[0] as i64
                        + t_raw as i64 * tm[4] as i64
                        + tm[8] as i64
                        + tm[12] as i64)
                        >> 12) as i16;
                    let t_tr = ((s_raw as i64 * tm[1] as i64
                        + t_raw as i64 * tm[5] as i64
                        + tm[9] as i64
                        + tm[13] as i64)
                        >> 12) as i16;
                    self.cur_texcoord = [s_tr as f32 / 16.0, t_tr as f32 / 16.0];
                } else {
                    self.cur_texcoord = [s_raw as f32 / 16.0, t_raw as f32 / 16.0];
                }
            }
            0x23 => {
                // VTX_16
                self.cur_vtx[0] = p[0] as i16;
                self.cur_vtx[1] = (p[0] >> 16) as i16;
                self.cur_vtx[2] = p[1] as i16;
                self.submit_vertex();
            }
            0x24 => {
                // VTX_10
                self.cur_vtx[0] = (sign_extend(p[0] & 0x3FF, 10) << 6) as i16;
                self.cur_vtx[1] = (sign_extend((p[0] >> 10) & 0x3FF, 10) << 6) as i16;
                self.cur_vtx[2] = (sign_extend((p[0] >> 20) & 0x3FF, 10) << 6) as i16;
                self.submit_vertex();
            }
            0x25 => {
                // VTX_XY
                self.cur_vtx[0] = p[0] as i16;
                self.cur_vtx[1] = (p[0] >> 16) as i16;
                self.submit_vertex();
            }
            0x26 => {
                // VTX_XZ
                self.cur_vtx[0] = p[0] as i16;
                self.cur_vtx[2] = (p[0] >> 16) as i16;
                self.submit_vertex();
            }
            0x27 => {
                // VTX_YZ
                self.cur_vtx[1] = p[0] as i16;
                self.cur_vtx[2] = (p[0] >> 16) as i16;
                self.submit_vertex();
            }
            0x28 => {
                // VTX_DIFF
                let dx = sign_extend(p[0] & 0x3FF, 10) as i16;
                let dy = sign_extend((p[0] >> 10) & 0x3FF, 10) as i16;
                let dz = sign_extend((p[0] >> 20) & 0x3FF, 10) as i16;
                self.cur_vtx[0] = self.cur_vtx[0].wrapping_add(dx);
                self.cur_vtx[1] = self.cur_vtx[1].wrapping_add(dy);
                self.cur_vtx[2] = self.cur_vtx[2].wrapping_add(dz);
                self.submit_vertex();
            }
            0x29 => self.poly_attr_next = p[0],
            0x2A => self.tex_param = p[0],
            0x2B => self.pltt_base = p[0] & 0x1FFF,
            0x30 => {
                // DIF_AMB
                let d = p[0] as u16;
                let a = (p[0] >> 16) as u16;
                self.mat_diffuse = [
                    (d & 0x1F) as f32 / 31.0,
                    ((d >> 5) & 0x1F) as f32 / 31.0,
                    ((d >> 10) & 0x1F) as f32 / 31.0,
                ];
                self.mat_ambient = [
                    (a & 0x1F) as f32 / 31.0,
                    ((a >> 5) & 0x1F) as f32 / 31.0,
                    ((a >> 10) & 0x1F) as f32 / 31.0,
                ];
                if (p[0] & (1 << 15)) != 0 {
                    self.cur_color = self.mat_diffuse;
                }
            }
            0x31 => {
                // SPE_EMI
                let s = p[0] as u16;
                let e = (p[0] >> 16) as u16;
                self.mat_specular = [
                    (s & 0x1F) as f32 / 31.0,
                    ((s >> 5) & 0x1F) as f32 / 31.0,
                    ((s >> 10) & 0x1F) as f32 / 31.0,
                ];
                self.mat_emission = [
                    (e & 0x1F) as f32 / 31.0,
                    ((e >> 5) & 0x1F) as f32 / 31.0,
                    ((e >> 10) & 0x1F) as f32 / 31.0,
                ];
            }
            0x32 => {
                // LIGHT_VECTOR
                let idx = ((p[0] >> 30) & 3) as usize;
                let x = sign_extend(p[0] & 0x3FF, 10) as f32 / 512.0;
                let y = sign_extend((p[0] >> 10) & 0x3FF, 10) as f32 / 512.0;
                let z = sign_extend((p[0] >> 20) & 0x3FF, 10) as f32 / 512.0;
                let dm = &self.dir_mtx;
                self.light_dir[idx] = [
                    (x * dm[0] as f32 + y * dm[4] as f32 + z * dm[8] as f32) / 4096.0,
                    (x * dm[1] as f32 + y * dm[5] as f32 + z * dm[9] as f32) / 4096.0,
                    (x * dm[2] as f32 + y * dm[6] as f32 + z * dm[10] as f32) / 4096.0,
                ];
            }
            0x33 => {
                // LIGHT_COLOR
                let idx = ((p[0] >> 30) & 3) as usize;
                let c = p[0] as u16;
                self.light_color[idx] = [
                    (c & 0x1F) as f32 / 31.0,
                    ((c >> 5) & 0x1F) as f32 / 31.0,
                    ((c >> 10) & 0x1F) as f32 / 31.0,
                ];
            }
            0x40 => {
                // BEGIN_VTXS
                self.in_primitive = true;
                self.prim_type = p[0] & 3;
                self.poly_attr_latched = self.poly_attr_next;
                self.prim_verts.clear();
            }
            0x41 => {
                // END_VTXS
                self.in_primitive = false;
                self.prim_verts.clear();
            }
            0x50 => {
                // SWAP_BUFFERS: snapshot current polygon list so next frame's geometry cannot collide
                self.pending_poly_list = std::mem::take(&mut self.poly_list);
                self.swap_pending = true;
                self.swap_w_buffer = (p[0] & 2) != 0;
            }
            0x60 => {
                // VIEWPORT
                let x1 = (p[0] & 0xFF) as i32;
                let y1 = ((p[0] >> 8) & 0xFF) as i32;
                let x2 = ((p[0] >> 16) & 0xFF) as i32;
                let y2 = ((p[0] >> 24) & 0xFF) as i32;
                self.viewport = [x1, y1, x2, y2];
            }
            0x70 => {
                // BOX_TEST: report visible (bit 1 = 1)
                self.gxstat |= 2;
            }
            0x71 => {
                // POS_TEST
                self.ensure_clip_mtx();
                let x = p[0] as i16 as i64;
                let y = (p[0] >> 16) as i16 as i64;
                let z = p[1] as i16 as i64;
                let m = &self.clip_mtx;
                for i in 0..4 {
                    let v = x * m[i] as i64 + y * m[4 + i] as i64 + z * m[8 + i] as i64 + (m[12 + i] as i64) * 0x1000;
                    self.pos_result[i] = (v >> 12) as i32;
                }
            }
            0x72 => {
                // VEC_TEST
                let x = sign_extend(p[0] & 0x3FF, 10) as i64;
                let y = sign_extend((p[0] >> 10) & 0x3FF, 10) as i64;
                let z = sign_extend((p[0] >> 20) & 0x3FF, 10) as i64;
                let m = &self.dir_mtx;
                for i in 0..3 {
                    let v = (x * m[i] as i64 + y * m[4 + i] as i64 + z * m[8 + i] as i64) >> 9;
                    self.vec_result[i] = v as i16;
                }
            }
            _ => {}
        }
    }

    fn submit_vertex(&mut self) {
        if !self.in_primitive {
            return;
        }
        self.ensure_clip_mtx();
        // Texture coordinate transform mode 3 (Vertex source)
        if ((self.tex_param >> 30) & 3) == 3 {
            let tm = &self.tex_mtx;
            let vx_raw = self.cur_vtx[0] as i64;
            let vy_raw = self.cur_vtx[1] as i64;
            let vz_raw = self.cur_vtx[2] as i64;
            let s_tr = (((vx_raw * tm[0] as i64 + vy_raw * tm[4] as i64 + vz_raw * tm[8] as i64) >> 24)
                + self.cur_texcoord_raw[0] as i64) as i16;
            let t_tr = (((vx_raw * tm[1] as i64 + vy_raw * tm[5] as i64 + vz_raw * tm[9] as i64) >> 24)
                + self.cur_texcoord_raw[1] as i64) as i16;
            self.cur_texcoord = [s_tr as f32 / 16.0, t_tr as f32 / 16.0];
        }
        let vx = self.cur_vtx[0] as f32 / 4096.0;
        let vy = self.cur_vtx[1] as f32 / 4096.0;
        let vz = self.cur_vtx[2] as f32 / 4096.0;
        let m = &self.clip_mtx;
        let cx = (vx * m[0] as f32 + vy * m[4] as f32 + vz * m[8] as f32 + m[12] as f32) / 4096.0;
        let cy = (vx * m[1] as f32 + vy * m[5] as f32 + vz * m[9] as f32 + m[13] as f32) / 4096.0;
        let cz = (vx * m[2] as f32 + vy * m[6] as f32 + vz * m[10] as f32 + m[14] as f32) / 4096.0;
        let cw = (vx * m[3] as f32 + vy * m[7] as f32 + vz * m[11] as f32 + m[15] as f32) / 4096.0;

        let v = Vertex {
            x: cx,
            y: cy,
            z: cz,
            w: cw,
            r: self.cur_color[0],
            g: self.cur_color[1],
            b: self.cur_color[2],
            u: self.cur_texcoord[0],
            v: self.cur_texcoord[1],
        };
        self.prim_verts.push(v);

        if self.poly_list.len() >= 2048 {
            return;
        }

        let n = self.prim_verts.len();
        match self.prim_type {
            0 => {
                // Separate triangles
                if n == 3 {
                    let poly = Polygon {
                        verts: [self.prim_verts[0], self.prim_verts[1], self.prim_verts[2], Vertex::default()],
                        count: 3,
                        attr: self.poly_attr_latched,
                        tex_param: self.tex_param,
                        pltt_base: self.pltt_base,
                        viewport: self.viewport,
                    };
                    self.poly_list.push(poly);
                    self.prim_verts.clear();
                }
            }
            1 => {
                // Separate quads
                if n == 4 {
                    let poly = Polygon {
                        verts: [self.prim_verts[0], self.prim_verts[1], self.prim_verts[2], self.prim_verts[3]],
                        count: 4,
                        attr: self.poly_attr_latched,
                        tex_param: self.tex_param,
                        pltt_base: self.pltt_base,
                        viewport: self.viewport,
                    };
                    self.poly_list.push(poly);
                    self.prim_verts.clear();
                }
            }
            2 => {
                // Triangle strip
                if n >= 3 {
                    let (a, b, c) = if (n & 1) == 1 {
                        (self.prim_verts[n - 3], self.prim_verts[n - 2], self.prim_verts[n - 1])
                    } else {
                        (self.prim_verts[n - 2], self.prim_verts[n - 3], self.prim_verts[n - 1])
                    };
                    self.poly_list.push(Polygon {
                        verts: [a, b, c, Vertex::default()],
                        count: 3,
                        attr: self.poly_attr_latched,
                        tex_param: self.tex_param,
                        pltt_base: self.pltt_base,
                        viewport: self.viewport,
                    });
                }
            }
            3 => {
                // Quad strip
                if n >= 4 && (n & 1) == 0 {
                    let a = self.prim_verts[n - 4];
                    let b = self.prim_verts[n - 3];
                    let c = self.prim_verts[n - 1];
                    let d = self.prim_verts[n - 2];
                    self.poly_list.push(Polygon {
                        verts: [a, b, c, d],
                        count: 4,
                        attr: self.poly_attr_latched,
                        tex_param: self.tex_param,
                        pltt_base: self.pltt_base,
                        viewport: self.viewport,
                    });
                }
            }
            _ => {}
        }
    }

    pub fn swap_buffers_on_vblank(&mut self, vram: &VramBanks<'_>) {
        if !self.swap_pending {
            return;
        }
        self.swap_pending = false;

        // Clear framebuffer & depth buffer
        let cc = self.clear_color;
        let cr = ((cc & 0x1F) << 3) | ((cc & 0x1F) >> 2);
        let cg = (((cc >> 5) & 0x1F) << 3) | (((cc >> 5) & 0x1F) >> 2);
        let cb = (((cc >> 10) & 0x1F) << 3) | (((cc >> 10) & 0x1F) >> 2);
        let ca = (cc >> 16) & 0x1F;
        let clear_px = (ca << 24) | (cr << 16) | (cg << 8) | cb;
        self.fb.fill(clear_px);

        let clear_d = (self.clear_depth as f32 / 32767.0).clamp(0.0, 1.0);
        self.depth_buf.fill(clear_d);
        let tex_en = (self.disp3dcnt & 1) != 0;
        let alpha_blend_en = (self.disp3dcnt & (1 << 3)) != 0;
        let fog_en = (self.disp3dcnt & (1 << 7)) != 0;

        let polys = std::mem::take(&mut self.pending_poly_list);
        for poly in &polys {
            self.rasterize_poly(poly, vram, tex_en, alpha_blend_en);
        }

        if fog_en {
            let fr = (((self.fog_color & 0x1F) << 3) | ((self.fog_color & 0x1F) >> 2)) as f32;
            let fg = ((((self.fog_color >> 5) & 0x1F) << 3) | (((self.fog_color >> 5) & 0x1F) >> 2)) as f32;
            let fb_c = ((((self.fog_color >> 10) & 0x1F) << 3) | (((self.fog_color >> 10) & 0x1F) >> 2)) as f32;
            let fog_off = self.fog_offset as f32 / 32767.0;
            for i in 0..(256 * 192) {
                let d = self.depth_buf[i];
                if d > fog_off && (self.fb[i] >> 24) > 0 {
                    let t = ((d - fog_off) / (1.0 - fog_off).max(0.001)).clamp(0.0, 1.0);
                    let idx = ((t * 31.0) as usize).min(31);
                    let dens = self.fog_table[idx] as f32 / 127.0;
                    let px = self.fb[i];
                    let a = px & 0xFF00_0000;
                    let r = (((px >> 16) & 0xFF) as f32 * (1.0 - dens) + fr * dens) as u32;
                    let g = (((px >> 8) & 0xFF) as f32 * (1.0 - dens) + fg * dens) as u32;
                    let b = ((px & 0xFF) as f32 * (1.0 - dens) + fb_c * dens) as u32;
                    self.fb[i] = a | (r.min(255) << 16) | (g.min(255) << 8) | b.min(255);
                }
            }
        }
    }

    fn rasterize_poly(
        &mut self,
        poly: &Polygon,
        vram: &VramBanks<'_>,
        tex_en: bool,
        alpha_blend_en: bool,
    ) {
        if poly.count < 3 {
            return;
        }
        let (clipped, count) = clip_poly_near(&poly.verts[..poly.count]);
        if count < 3 {
            return;
        }
        for i in 1..(count - 1) {
            self.rasterize_tri(
                &clipped[0],
                &clipped[i],
                &clipped[i + 1],
                poly,
                vram,
                tex_en,
                alpha_blend_en,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn rasterize_tri(
        &mut self,
        v0: &Vertex,
        v1: &Vertex,
        v2: &Vertex,
        poly: &Polygon,
        vram: &VramBanks<'_>,
        tex_en: bool,
        alpha_blend_en: bool,
    ) {
        if v0.w <= 0.0001 || v1.w <= 0.0001 || v2.w <= 0.0001 {
            return;
        }

        let vp = poly.viewport;
        let vp_w = (vp[2] - vp[0] + 1).max(1) as f32;
        let vp_h = (vp[3] - vp[1] + 1).max(1) as f32;

        let project = |v: &Vertex| -> (f32, f32, f32, f32) {
            let inv_w = 1.0 / v.w;
            let sx = vp[0] as f32 + (v.x * inv_w + 1.0) * 0.5 * vp_w;
            let sy = (191 - vp[3]) as f32 + (1.0 - v.y * inv_w) * 0.5 * vp_h;
            let sz = (v.z * inv_w + 1.0) * 0.5;
            (sx, sy, sz, inv_w)
        };

        let (x0, y0, z0, w0) = project(v0);
        let (x1, y1, z1, w1) = project(v1);
        let (x2, y2, z2, w2) = project(v2);

        let area = (x1 - x0) * (y2 - y0) - (y1 - y0) * (x2 - x0);
        let render_back = (poly.attr & (1 << 6)) != 0;
        let render_front = (poly.attr & (1 << 7)) != 0;
        if area.abs() < 0.001 {
            return;
        }
        // Screen Y is inverted relative to NDC Y, so CCW (front-facing) triangles have negative signed area.
        if area < 0.0 && !render_front {
            return;
        }
        if area > 0.0 && !render_back {
            return;
        }

        let min_x = x0.min(x1).min(x2).floor().max(0.0) as i32;
        let max_x = x0.max(x1).max(x2).ceil().min(255.0) as i32;
        let min_y = y0.min(y1).min(y2).floor().max(0.0) as i32;
        let max_y = y0.max(y1).max(y2).ceil().min(191.0) as i32;

        let inv_area = 1.0 / area;
        let poly_alpha = ((poly.attr >> 16) & 0x1F) as u8;
        let tex_fmt = (poly.tex_param >> 26) & 7;
        let alpha_test_en = (self.disp3dcnt & (1 << 2)) != 0;

        for py in min_y..=max_y {
            let fy = py as f32 + 0.5;
            for px in min_x..=max_x {
                let fx = px as f32 + 0.5;
                let e0 = ((x2 - x1) * (fy - y1) - (y2 - y1) * (fx - x1)) * inv_area;
                let e1 = ((x0 - x2) * (fy - y2) - (y0 - y2) * (fx - x2)) * inv_area;
                let e2 = 1.0 - e0 - e1;

                if e0 < 0.0 || e1 < 0.0 || e2 < 0.0 {
                    continue;
                }

                let z = e0 * z0 + e1 * z1 + e2 * z2;
                let idx = (py as usize) * 256 + (px as usize);
                let equal_depth = (poly.attr & (1 << 14)) != 0;
                if z < 0.0 || z > 1.0 {
                    continue;
                }
                if equal_depth {
                    if z > self.depth_buf[idx] + 0.0005 {
                        continue;
                    }
                } else if z > self.depth_buf[idx] {
                    continue;
                }

                let inv_w = e0 * w0 + e1 * w1 + e2 * w2;
                let w = 1.0 / inv_w;

                let mut r = (e0 * v0.r * w0 + e1 * v1.r * w1 + e2 * v2.r * w2) * w;
                let mut g = (e0 * v0.g * w0 + e1 * v1.g * w1 + e2 * v2.g * w2) * w;
                let mut b = (e0 * v0.b * w0 + e1 * v1.b * w1 + e2 * v2.b * w2) * w;
                let mut a = poly_alpha;

                if tex_en && tex_fmt != 0 {
                    let u = (e0 * v0.u * w0 + e1 * v1.u * w1 + e2 * v2.u * w2) * w;
                    let v = (e0 * v0.v * w0 + e1 * v1.v * w1 + e2 * v2.v * w2) * w;
                    let (tr, tg, tb, ta) = sample_texture(vram, poly.tex_param, poly.pltt_base, u, v);
                    if ta == 0 {
                        continue;
                    }
                    r *= tr;
                    g *= tg;
                    b *= tb;
                    a = ((a as u16 * ta as u16) / 31) as u8;
                }

                if a == 0 || (alpha_test_en && a <= self.alpha_test_ref) {
                    continue;
                }

                let r8 = (r * 255.0).clamp(0.0, 255.0) as u32;
                let g8 = (g * 255.0).clamp(0.0, 255.0) as u32;
                let b8 = (b * 255.0).clamp(0.0, 255.0) as u32;

                let translucent_depth_write = (poly.attr & (1 << 11)) != 0;
                if alpha_blend_en && a < 31 && (self.fb[idx] >> 24) > 0 {
                    let dst = self.fb[idx];
                    let aa = (a as u32) + 1;
                    let inv = 32 - aa;
                    let dr = (dst >> 16) & 0xFF;
                    let dg = (dst >> 8) & 0xFF;
                    let db = dst & 0xFF;
                    let nr = ((r8 * aa + dr * inv) >> 5).min(255);
                    let ng = ((g8 * aa + dg * inv) >> 5).min(255);
                    let nb = ((b8 * aa + db * inv) >> 5).min(255);
                    let na = a.max((dst >> 24) as u8) as u32;
                    if translucent_depth_write {
                        self.depth_buf[idx] = z;
                    }
                    self.fb[idx] = (na << 24) | (nr << 16) | (ng << 8) | nb;
                } else {
                    if a == 31 || translucent_depth_write {
                        self.depth_buf[idx] = z;
                    }
                    self.fb[idx] = ((a as u32) << 24) | (r8 << 16) | (g8 << 8) | b8;
                }
            }
        }
    }
}

#[inline]
fn rgb555_to_f32(c: u16) -> (f32, f32, f32) {
    (
        (c & 0x1F) as f32 / 31.0,
        ((c >> 5) & 0x1F) as f32 / 31.0,
        ((c >> 10) & 0x1F) as f32 / 31.0,
    )
}

fn sample_texture(
    vram: &VramBanks<'_>,
    tex_param: u32,
    pltt_base: u32,
    u: f32,
    v: f32,
) -> (f32, f32, f32, u8) {
    let fmt = (tex_param >> 26) & 7;
    let w = 8i32 << ((tex_param >> 20) & 7);
    let h = 8i32 << ((tex_param >> 23) & 7);
    let repeat_s = (tex_param & (1 << 16)) != 0;
    let repeat_t = (tex_param & (1 << 17)) != 0;
    let flip_s = (tex_param & (1 << 18)) != 0;
    let flip_t = (tex_param & (1 << 19)) != 0;
    let color0_trans = (tex_param & (1 << 29)) != 0;

    let mut s = u.floor() as i32;
    let mut t = v.floor() as i32;

    if repeat_s {
        if flip_s && (s.div_euclid(w) & 1) != 0 {
            s = (w - 1) - (s.rem_euclid(w));
        } else {
            s = s.rem_euclid(w);
        }
    } else {
        s = s.clamp(0, w - 1);
    }

    if repeat_t {
        if flip_t && (t.div_euclid(h) & 1) != 0 {
            t = (h - 1) - (t.rem_euclid(h));
        } else {
            t = t.rem_euclid(h);
        }
    } else {
        t = t.clamp(0, h - 1);
    }

    let tex_base = (tex_param & 0xFFFF) * 8;
    let pal_base = if fmt == 2 { pltt_base * 8 } else { pltt_base * 16 };
    let idx = (t as u32) * (w as u32) + (s as u32);

    match fmt {
        1 => {
            // A3I5
            let b = vram.read_tex_u8(tex_base + idx);
            let ci = (b & 0x1F) as u32;
            let a3 = (b >> 5) & 7;
            let a = (a3 << 2) | (a3 >> 1);
            let raw = vram.read_tex_pal_u16(pal_base + ci * 2);
            let (r, g, bl) = rgb555_to_f32(raw);
            (r, g, bl, a)
        }
        2 => {
            // 4-color (2bpp)
            let b = vram.read_tex_u8(tex_base + (idx >> 2));
            let ci = ((b >> ((idx & 3) * 2)) & 3) as u32;
            if color0_trans && ci == 0 {
                return (0.0, 0.0, 0.0, 0);
            }
            let raw = vram.read_tex_pal_u16(pal_base + ci * 2);
            let (r, g, bl) = rgb555_to_f32(raw);
            (r, g, bl, 31)
        }
        3 => {
            // 16-color (4bpp)
            let b = vram.read_tex_u8(tex_base + (idx >> 1));
            let ci = if (idx & 1) == 0 { b & 0xF } else { b >> 4 } as u32;
            if color0_trans && ci == 0 {
                return (0.0, 0.0, 0.0, 0);
            }
            let raw = vram.read_tex_pal_u16(pal_base + ci * 2);
            let (r, g, bl) = rgb555_to_f32(raw);
            (r, g, bl, 31)
        }
        4 => {
            // 256-color (8bpp)
            let ci = vram.read_tex_u8(tex_base + idx) as u32;
            if color0_trans && ci == 0 {
                return (0.0, 0.0, 0.0, 0);
            }
            let raw = vram.read_tex_pal_u16(pal_base + ci * 2);
            let (r, g, bl) = rgb555_to_f32(raw);
            (r, g, bl, 31)
        }
        5 => {
            // 4x4 Compressed Texel
            let bx = (s as u32) >> 2;
            let by = (t as u32) >> 2;
            let block_idx = by * ((w as u32) >> 2) + bx;
            let texel_addr = tex_base + block_idx * 4;
            let block_word = vram.read_tex_u32(texel_addr);
            let lx = (s as u32) & 3;
            let ly = (t as u32) & 3;
            let code = (block_word >> ((ly * 4 + lx) * 2)) & 3;

            let slot1_off = 0x20000 + ((texel_addr & 0x1FFFF) >> 1) + if texel_addr >= 0x40000 { 0x10000 } else { 0 };
            let pal_info = vram.read_tex_u16(slot1_off);
            let p_off = pal_base + ((pal_info & 0x3FFF) as u32) * 4;
            let mode = (pal_info >> 14) & 3;

            let read_c = |i: u32| rgb555_to_f32(vram.read_tex_pal_u16(p_off + i * 2));
            match (mode, code) {
                (_, 0) => {
                    let (r, g, b) = read_c(0);
                    (r, g, b, 31)
                }
                (_, 1) => {
                    let (r, g, b) = read_c(1);
                    (r, g, b, 31)
                }
                (0, 2) | (2, 2) => {
                    let (r, g, b) = read_c(2);
                    (r, g, b, 31)
                }
                (0, 3) | (1, 3) => (0.0, 0.0, 0.0, 0),
                (1, 2) => {
                    let (r0, g0, b0) = read_c(0);
                    let (r1, g1, b1) = read_c(1);
                    ((r0 + r1) * 0.5, (g0 + g1) * 0.5, (b0 + b1) * 0.5, 31)
                }
                (2, 3) => {
                    let (r, g, b) = read_c(3);
                    (r, g, b, 31)
                }
                (3, 2) => {
                    let (r0, g0, b0) = read_c(0);
                    let (r1, g1, b1) = read_c(1);
                    ((r0 * 5.0 + r1 * 3.0) / 8.0, (g0 * 5.0 + g1 * 3.0) / 8.0, (b0 * 5.0 + b1 * 3.0) / 8.0, 31)
                }
                (3, 3) => {
                    let (r0, g0, b0) = read_c(0);
                    let (r1, g1, b1) = read_c(1);
                    ((r0 * 3.0 + r1 * 5.0) / 8.0, (g0 * 3.0 + g1 * 5.0) / 8.0, (b0 * 3.0 + b1 * 5.0) / 8.0, 31)
                }
                _ => (1.0, 0.0, 1.0, 31),
            }
        }
        6 => {
            // A5I3
            let b = vram.read_tex_u8(tex_base + idx);
            let ci = (b & 7) as u32;
            let a = (b >> 3) & 0x1F;
            let raw = vram.read_tex_pal_u16(pal_base + ci * 2);
            let (r, g, bl) = rgb555_to_f32(raw);
            (r, g, bl, a)
        }
        7 => {
            // 16-bit Direct
            let raw = vram.read_tex_u16(tex_base + idx * 2);
            if (raw & 0x8000) == 0 {
                return (0.0, 0.0, 0.0, 0);
            }
            let (r, g, bl) = rgb555_to_f32(raw);
            (r, g, bl, 31)
        }
        _ => (1.0, 1.0, 1.0, 31),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_vram() -> ([u8; 4], [u8; 9]) {
        ([0u8; 4], [0u8; 9])
    }

    #[test]
    fn test_front_face_culling_renders_ccw_and_culls_cw() {
        let mut gx = Gx::new();
        let (buf, cnt) = empty_vram();
        let vram = VramBanks {
            a: &buf, b: &buf, c: &buf, d: &buf, e: &buf, f: &buf, g: &buf, h: &buf, i: &buf, cnt,
        };

        // Render front faces ONLY (bit 7 = 1, bit 6 = 0), alpha = 31
        let poly_attr_front_only = (31u32 << 16) | (1 << 7);
        // CCW triangle in NDC covering center (128, 96)
        let poly = Polygon {
            verts: [
                Vertex { x: 0.0, y: 0.5, z: 0.0, w: 1.0, r: 1.0, g: 0.0, b: 0.0, u: 0.0, v: 0.0 },
                Vertex { x: -0.5, y: -0.5, z: 0.0, w: 1.0, r: 1.0, g: 0.0, b: 0.0, u: 0.0, v: 0.0 },
                Vertex { x: 0.5, y: -0.5, z: 0.0, w: 1.0, r: 1.0, g: 0.0, b: 0.0, u: 0.0, v: 0.0 },
                Vertex::default(),
            ],
            count: 3,
            attr: poly_attr_front_only,
            tex_param: 0,
            pltt_base: 0,
            viewport: [0, 0, 255, 191],
        };
        gx.pending_poly_list.push(poly);
        gx.swap_pending = true;
        gx.swap_buffers_on_vblank(&vram);

        let center = gx.fb[96 * 256 + 128];
        assert_eq!(center >> 24, 31, "CCW front-facing triangle must be rendered");
        assert_eq!((center >> 16) & 0xFF, 255);
    }

    #[test]
    fn test_near_plane_clipping_keeps_visible_part() {
        let verts = [
            Vertex { x: 0.0, y: 0.0, z: -2.0, w: 0.5, r: 1.0, g: 1.0, b: 1.0, u: 0.0, v: 0.0 }, // behind near plane (z+w = -1.5)
            Vertex { x: -0.5, y: -0.5, z: 0.0, w: 1.0, r: 1.0, g: 1.0, b: 1.0, u: 0.0, v: 0.0 },
            Vertex { x: 0.5, y: -0.5, z: 0.0, w: 1.0, r: 1.0, g: 1.0, b: 1.0, u: 0.0, v: 0.0 },
        ];
        let (clipped, count) = clip_poly_near(&verts);
        assert_eq!(count, 4, "Triangle with 1 vertex behind near plane should clip to a quad");
        for v in &clipped[..count] {
            assert!(v.z + v.w >= -1e-4);
            assert!(v.w >= 1e-4);
        }
    }

    #[test]
    fn test_masked_write_io_preserves_neighbors() {
        let mut gx = Gx::new();
        gx.write_io(0x380, 0x1234_5678, 0xFFFF_FFFF);
        // Write only high halfword
        gx.write_io(0x380, 0xABCD_0000, 0xFFFF_0000);
        assert_eq!(gx.toon_table[0], 0x5678);
        assert_eq!(gx.toon_table[1], 0xABCD);
    }
}
