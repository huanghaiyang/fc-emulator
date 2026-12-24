//! PPU（2C02）逐点（dot）仿真：背景管线、Loopy 滚动、精灵、Sprite0 命中、溢出、VBlank/NMI。

use crate::cart::{Cart, MIRROR_FOUR, MIRROR_H, MIRROR_S0, MIRROR_S1, MIRROR_V};

pub const WIDTH: usize = 256;
pub const HEIGHT: usize = 240;

#[derive(Clone, Copy, Default)]
pub struct SpriteLine {
    pub x: u8,
    pub attr: u8,
    pub lo: u8,
    pub hi: u8,
    pub is_zero: bool,
}

#[derive(Clone)]
pub struct Ppu {
    // 寄存器
    pub ctrl: u8,
    pub mask: u8,
    pub status: u8,
    pub oam_addr: u8,
    pub v: u16,
    pub t: u16,
    pub fine_x: u8,
    pub w: bool,
    pub read_buffer: u8,
    pub io_db: u8,

    // 显存
    pub vram: Vec<u8>,
    pub palette: [u8; 32],
    pub oam: [u8; 256],

    // 时序
    pub scanline: i32, // 0..=239 可见, 240 post, 241..=260 vblank, 261 pre-render
    pub dot: u16,      // 0..=340
    pub frame: u64,
    pub odd_frame: bool,

    // 背景管线
    pub nt_latch: u8,
    pub at_latch: u8,
    pub bg_lo_latch: u8,
    pub bg_hi_latch: u8,
    pub bg_shift_lo: u16,
    pub bg_shift_hi: u16,
    pub bg_attr_lo: u16,
    pub bg_attr_hi: u16,

    // 当前扫描线的精灵（在上一行 dot 257 求值）
    pub sprites: [SpriteLine; 8],
    pub sprite_count: u8,

    // NMI 边沿检测
    pub nmi_output: bool,

    // 帧缓冲 ARGB(0x00RRGGBB)
    pub frame_buf: Vec<u32>,
    pub frame_ready: bool,

    // 调试计数
    pub frames_rendered: u64,
}

impl Ppu {
    pub fn new() -> Self {
        Ppu {
            ctrl: 0,
            mask: 0,
            status: 0,
            oam_addr: 0,
            v: 0,
            t: 0,
            fine_x: 0,
            w: false,
            read_buffer: 0,
            io_db: 0,
            vram: vec![0u8; 0x800],
            palette: [0u8; 32],
            oam: [0xFFu8; 256],
            scanline: 0,
            dot: 0,
            frame: 0,
            odd_frame: false,
            nt_latch: 0,
            at_latch: 0,
            bg_lo_latch: 0,
            bg_hi_latch: 0,
            bg_shift_lo: 0,
            bg_shift_hi: 0,
            bg_attr_lo: 0,
            bg_attr_hi: 0,
            sprites: [SpriteLine::default(); 8],
            sprite_count: 0,
            nmi_output: false,
            frame_buf: vec![0; WIDTH * HEIGHT],
            frame_ready: false,
            frames_rendered: 0,
        }
    }

    pub fn reset(&mut self) {
        self.ctrl = 0;
        self.mask = 0;
        self.status = 0;
        self.oam_addr = 0;
        self.v = 0;
        self.t = 0;
        self.fine_x = 0;
        self.w = false;
        self.read_buffer = 0;
        self.io_db = 0;
        self.scanline = 261;
        self.dot = 0;
        self.frame = 0;
        self.odd_frame = false;
        self.bg_shift_lo = 0;
        self.bg_shift_hi = 0;
        self.bg_attr_lo = 0;
        self.bg_attr_hi = 0;
        self.sprite_count = 0;
        self.nmi_output = false;
        self.frame_ready = false;
        self.frames_rendered = 0;
        self.vram.iter_mut().for_each(|b| *b = 0);
        self.palette = [0; 32];
        self.oam = [0xFF; 256];
    }

    pub fn ensure_vram_size(&mut self, cart: &Cart) {
        let want = if cart.mirroring == MIRROR_FOUR { 0x1000 } else { 0x800 };
        if self.vram.len() < want {
            self.vram.resize(want, 0);
        }
    }

    #[inline]
    fn nt_index(cart: &Cart, addr: u16) -> usize {
        let table = ((addr >> 10) & 3) as usize;
        let mapped = match cart.mirroring {
            MIRROR_H => [0, 0, 1, 1][table],
            MIRROR_V => [0, 1, 0, 1][table],
            MIRROR_S0 => 0,
            MIRROR_S1 => 1,
            MIRROR_FOUR => table,
            _ => table & 1,
        };
        mapped * 0x400 + (addr as usize & 0x3FF)
    }

    #[inline]
    fn pal_index(addr: u16) -> usize {
        let mut i = (addr & 0x1F) as usize;
        if i & 0x13 == 0x10 {
            i &= !0x10;
        }
        i
    }

    pub fn ppu_read_mem(&mut self, cart: &mut Cart, addr: u16) -> u8 {
        let addr = addr & 0x3FFF;
        match addr {
            0x0000..=0x1FFF => cart.ppu_read(addr),
            0x2000..=0x3EFF => {
                let i = Self::nt_index(cart, addr) % self.vram.len();
                self.vram[i]
            }
            0x3F00..=0x3FFF => self.palette[Self::pal_index(addr)],
            _ => 0,
        }
    }

    pub fn ppu_write_mem(&mut self, cart: &mut Cart, addr: u16, val: u8) {
        let addr = addr & 0x3FFF;
        match addr {
            0x0000..=0x1FFF => cart.ppu_write(addr, val),
            0x2000..=0x3EFF => {
                let i = Self::nt_index(cart, addr) % self.vram.len();
                self.vram[i] = val;
            }
            0x3F00..=0x3FFF => {
                let i = Self::pal_index(addr);
                self.palette[i] = val & 0x3F;
            }
            _ => {}
        }
    }

    fn palette_color(&self, idx: usize) -> u32 {
        let mut i = idx & 0x1F;
        if i & 0x13 == 0x10 {
            i &= !0x10;
        }
        let mut c = self.palette[i] & 0x3F;
        if self.mask & 0x01 != 0 {
            c &= 0x30; // 灰度
        }
        let rgb = NES_PALETTE[c as usize];
        let mut r = ((rgb >> 16) & 0xFF) as u32;
        let mut g = ((rgb >> 8) & 0xFF) as u32;
        let mut b = (rgb & 0xFF) as u32;
        // 强调色（bits 5-7 = R/G/B）
        let em = (self.mask >> 5) & 7;
        if em != 0 {
            let f = |ch: u32, on: bool| -> u32 {
                if on {
                    (ch * 255 / 230).min(255)
                } else {
                    ch * 190 / 255
                }
            };
            r = f(r, em & 1 != 0);
            g = f(g, em & 2 != 0);
            b = f(b, em & 4 != 0);
        }
        (r << 16) | (g << 8) | b
    }

    pub fn poll_nmi_edge(&mut self) -> bool {
        let out = (self.status & 0x80 != 0) && (self.ctrl & 0x80 != 0);
        let edge = out && !self.nmi_output;
        self.nmi_output = out;
        edge
    }

    // ---------------- CPU 寄存器接口 ----------------
    pub fn write_ctrl(&mut self, val: u8) {
        let old = self.ctrl;
        self.ctrl = val;
        // 只有 nametable 位被写入 t
        self.t = (self.t & !0x0C00) | ((val as u16 & 0x03) << 10);
        let _ = old;
    }

    pub fn read_status(&mut self) -> u8 {
        let val = (self.status & 0xE0) | (self.io_db & 0x1F);
        self.status &= !0x80;
        self.w = false;
        self.io_db = val;
        val
    }

    pub fn read_oam(&mut self) -> u8 {
        let v = self.oam[self.oam_addr as usize];
        self.io_db = v;
        v
    }

    pub fn write_oam(&mut self, val: u8) {
        self.oam[self.oam_addr as usize] = val;
        self.oam_addr = self.oam_addr.wrapping_add(1);
    }

    pub fn write_scroll(&mut self, val: u8) {
        if !self.w {
            self.t = (self.t & !0x001F) | ((val as u16) >> 3);
            self.fine_x = val & 7;
            self.w = true;
        } else {
            self.t = (self.t & !0x73E0) | (((val as u16) & 0xF8) << 2) | (((val as u16) & 7) << 12);
            self.w = false;
        }
    }

    pub fn write_addr(&mut self, val: u8) {
        if !self.w {
            self.t = (self.t & 0x00FF) | (((val as u16) & 0x3F) << 8);
            self.w = true;
        } else {
            self.t = (self.t & 0xFF00) | (val as u16);
            self.v = self.t;
            self.w = false;
        }
    }

    pub fn read_data(&mut self, cart: &mut Cart) -> u8 {
        let addr = self.v & 0x3FFF;
        let val = if addr >= 0x3F00 {
            // 调色板读取无缓冲延迟；读缓冲区被 "下方" nametable 数据填充
            let pal = (self.palette[Self::pal_index(addr)] & 0x3F) | (self.io_db & 0xC0);
            self.read_buffer = self.ppu_read_mem(cart, addr & 0x2FFF);
            pal
        } else {
            let v = self.read_buffer;
            self.read_buffer = self.ppu_read_mem(cart, addr);
            v
        };
        self.io_db = val;
        self.v = self.v.wrapping_add(if self.ctrl & 0x04 != 0 { 32 } else { 1 }) & 0x7FFF;
        val
    }

    pub fn write_data(&mut self, cart: &mut Cart, val: u8) {
        self.ppu_write_mem(cart, self.v & 0x3FFF, val);
        self.v = self.v.wrapping_add(if self.ctrl & 0x04 != 0 { 32 } else { 1 }) & 0x7FFF;
    }

    // ---------------- 滚动辅助 ----------------
    #[inline]
    fn inc_x(&mut self) {
        if self.v & 0x001F == 31 {
            self.v &= !0x001F;
            self.v ^= 0x0400;
        } else {
            self.v += 1;
        }
    }

    #[inline]
    fn inc_y(&mut self) {
        if self.v & 0x7000 != 0x7000 {
            self.v += 0x1000;
        } else {
            self.v &= !0x7000;
            let mut y = (self.v & 0x03E0) >> 5;
            if y == 29 {
                y = 0;
                self.v ^= 0x0800;
            } else if y == 31 {
                y = 0;
            } else {
                y += 1;
            }
            self.v = (self.v & !0x03E0) | (y << 5);
        }
    }

    #[inline]
    fn copy_x(&mut self) {
        self.v = (self.v & !0x041F) | (self.t & 0x041F);
    }

    #[inline]
    fn copy_y(&mut self) {
        self.v = (self.v & !0x7BE0) | (self.t & 0x7BE0);
    }

    #[inline]
    fn load_bg_shifters(&mut self) {
        self.bg_shift_lo = (self.bg_shift_lo & 0xFF00) | self.bg_lo_latch as u16;
        self.bg_shift_hi = (self.bg_shift_hi & 0xFF00) | self.bg_hi_latch as u16;
        self.bg_attr_lo = (self.bg_attr_lo & 0xFF00) | if self.at_latch & 1 != 0 { 0x00FF } else { 0 };
        self.bg_attr_hi = (self.bg_attr_hi & 0xFF00) | if self.at_latch & 2 != 0 { 0x00FF } else { 0 };
    }

    #[inline]
    fn shift_bg(&mut self) {
        self.bg_shift_lo <<= 1;
        self.bg_shift_hi <<= 1;
        self.bg_attr_lo <<= 1;
        self.bg_attr_hi <<= 1;
    }

    /// 求值下一扫描线的精灵（在当前扫描线 dot 257 调用）
    fn eval_sprites(&mut self, cart: &mut Cart) {
        let next_line = if self.scanline == 261 { 0 } else { self.scanline + 1 };
        self.sprite_count = 0;
        for s in self.sprites.iter_mut() {
            *s = SpriteLine::default();
        }
        if next_line >= 240 {
            return;
        }
        let height: i32 = if self.ctrl & 0x20 != 0 { 16 } else { 8 };
        let mut count = 0usize;
        for i in 0..64 {
            let y = self.oam[i * 4] as i32;
            let row = next_line - (y + 1);
            if row < 0 || row >= height {
                continue;
            }
            if count >= 8 {
                self.status |= 0x20; // sprite overflow
                break;
            }
            let tile = self.oam[i * 4 + 1];
            let attr = self.oam[i * 4 + 2];
            let x = self.oam[i * 4 + 3];
            let mut r = row as u16;
            if attr & 0x80 != 0 {
                r = height as u16 - 1 - r; // 垂直翻转
            }
            let addr = if height == 16 {
                let table = ((tile as u16) & 1) * 0x1000;
                let mut t = (tile & 0xFE) as u16;
                if r >= 8 {
                    t += 1;
                    r -= 8;
                }
                table | (t << 4) | r
            } else {
                let table = if self.ctrl & 0x08 != 0 { 0x1000 } else { 0x0000 };
                table | ((tile as u16) << 4) | r
            };
            let mut lo = cart.ppu_read(addr);
            let mut hi = cart.ppu_read(addr + 8);
            if attr & 0x40 != 0 {
                lo = lo.reverse_bits();
                hi = hi.reverse_bits();
            }
            self.sprites[count] = SpriteLine {
                x,
                attr,
                lo,
                hi,
                is_zero: i == 0,
            };
            count += 1;
        }
        self.sprite_count = count as u8;
    }

    #[inline]
    fn render_pixel(&mut self, cart: &mut Cart) {
        let x = (self.dot - 1) as usize;
        let y = self.scanline as usize;
        let bg_enabled = self.mask & 0x08 != 0;
        let sp_enabled = self.mask & 0x10 != 0;

        if !bg_enabled && !sp_enabled {
            let idx = if self.v & 0x3F00 == 0x3F00 {
                (self.v & 0x1F) as usize
            } else {
                0
            };
            self.frame_buf[y * WIDTH + x] = self.palette_color(idx);
            return;
        }

        let left8_bg = self.mask & 0x02 != 0;
        let left8_sp = self.mask & 0x04 != 0;

        let mut bg_pixel = 0u8;
        let mut bg_pal = 0u8;
        if bg_enabled && (x >= 8 || left8_bg) {
            let bit = 0x8000u16 >> self.fine_x;
            let lo = (self.bg_shift_lo & bit) != 0;
            let hi = (self.bg_shift_hi & bit) != 0;
            bg_pixel = lo as u8 | ((hi as u8) << 1);
            let pl = (self.bg_attr_lo & bit) != 0;
            let ph = (self.bg_attr_hi & bit) != 0;
            bg_pal = pl as u8 | ((ph as u8) << 1);
        }

        let mut sp_pixel = 0u8;
        let mut sp_pal = 0u8;
        let mut sp_priority = false;
        let mut sp_zero = false;
        if sp_enabled && (x >= 8 || left8_sp) {
            for i in 0..self.sprite_count as usize {
                let s = self.sprites[i];
                let sx = s.x as usize;
                if x >= sx && x < sx + 8 {
                    let dx = x - sx;
                    let bit = 7 - dx;
                    let lo = (s.lo >> bit) & 1;
                    let hi = (s.hi >> bit) & 1;
                    let px = lo | (hi << 1);
                    if px != 0 {
                        sp_pixel = px;
                        sp_pal = s.attr & 3;
                        sp_priority = s.attr & 0x20 != 0;
                        sp_zero = s.is_zero;
                        break;
                    }
                }
            }
        }

        // Sprite 0 命中
        if bg_enabled && sp_enabled && bg_pixel != 0 && sp_pixel != 0 && sp_zero && x != 255 {
            if x >= 8 || (left8_bg && left8_sp) {
                self.status |= 0x40;
            }
        }

        let palette_idx = if bg_pixel == 0 && sp_pixel == 0 {
            0usize
        } else if bg_pixel == 0 {
            0x10 + (sp_pal as usize) * 4 + sp_pixel as usize
        } else if sp_pixel == 0 {
            (bg_pal as usize) * 4 + bg_pixel as usize
        } else if sp_priority {
            (bg_pal as usize) * 4 + bg_pixel as usize
        } else {
            0x10 + (sp_pal as usize) * 4 + sp_pixel as usize
        };
        // 抑制未使用告警
        let _ = cart;
        self.frame_buf[y * WIDTH + x] = self.palette_color(palette_idx);
    }

    /// 推进一个 PPU 点周期；返回是否出现 NMI 上升沿。
    pub fn clock(&mut self, cart: &mut Cart) -> bool {
        let rendering = self.mask & 0x18 != 0;
        let mut sl = self.scanline;
        let mut dot = self.dot;

        // 奇数帧预渲染行跳过 dot 0
        if sl == 261 && dot == 0 && self.odd_frame && rendering {
            dot = 1;
            self.dot = 1;
        }

        if sl == 261 && dot == 1 {
            self.status &= !0xE0; // 清除 VBlank / Sprite0 / Overflow
        }
        if sl == 241 && dot == 1 {
            self.status |= 0x80; // 进入 VBlank
        }

        let visible_or_pre = (0..240).contains(&sl) || sl == 261;

        if visible_or_pre && rendering {
            // 背景取指与移位
            if (2..258).contains(&dot) || (321..338).contains(&dot) {
                self.shift_bg();
                match (dot - 1) & 7 {
                    0 => {
                        self.load_bg_shifters();
                        let a = 0x2000 | (self.v & 0x0FFF);
                        self.nt_latch = self.ppu_read_mem(cart, a);
                    }
                    2 => {
                        let a = 0x23C0
                            | (self.v & 0x0C00)
                            | ((self.v >> 4) & 0x38)
                            | ((self.v >> 2) & 0x07);
                        let at = self.ppu_read_mem(cart, a);
                        let shift = ((self.v >> 4) & 4) | (self.v & 2);
                        self.at_latch = (at >> shift) & 3;
                    }
                    4 => {
                        let fy = (self.v >> 12) & 7;
                        let base = if self.ctrl & 0x10 != 0 { 0x1000 } else { 0x0000 };
                        let a = base | ((self.nt_latch as u16) << 4) | fy;
                        self.bg_lo_latch = self.ppu_read_mem(cart, a);
                    }
                    6 => {
                        let fy = (self.v >> 12) & 7;
                        let base = if self.ctrl & 0x10 != 0 { 0x1000 } else { 0x0000 };
                        let a = base | ((self.nt_latch as u16) << 4) | fy;
                        self.bg_hi_latch = self.ppu_read_mem(cart, a + 8);
                    }
                    7 => self.inc_x(),
                    _ => {}
                }
            }

            if dot == 256 {
                self.inc_y();
            }
            if dot == 257 {
                self.load_bg_shifters();
                self.copy_x();
                // 为下一扫描线求值精灵并装载
                self.eval_sprites(cart);
            }
            if sl == 261 && (280..305).contains(&dot) {
                self.copy_y();
            }
            if dot == 338 || dot == 340 {
                let a = 0x2000 | (self.v & 0x0FFF);
                self.nt_latch = self.ppu_read_mem(cart, a);
            }
        }

        // 像素输出
        if (0..240).contains(&sl) && (1..=256).contains(&dot) {
            self.render_pixel(cart);
        }

        // 帧结束
        if sl == 241 && dot == 1 {
            self.frame_ready = true;
            self.frames_rendered += 1;
            self.frame += 1;
        }

        // 推进时序
        self.dot += 1;
        if self.dot > 340 {
            self.dot = 0;
            self.scanline += 1;
            if self.scanline > 261 {
                self.scanline = 0;
                self.odd_frame = !self.odd_frame;
            }
            sl = self.scanline;
            let _ = sl;
        }

        self.poll_nmi_edge()
    }
}

/// 经典 NTSC 2C02 调色板（0x00RRGGBB）
pub const NES_PALETTE: [u32; 64] = [
    0x7C7C7C, 0x0000FC, 0x0000BC, 0x4428BC, 0x940084, 0xA80020, 0xA81000, 0x881400, 0x503000, 0x007800,
    0x006800, 0x005800, 0x004058, 0x000000, 0x000000, 0x000000, 0xBCBCBC, 0x0078F8, 0x0058F8, 0x6844FC,
    0xD800CC, 0xE40058, 0xF83800, 0xE45C10, 0xAC7C00, 0x00B800, 0x00A800, 0x00A844, 0x008888, 0x000000,
    0x000000, 0x000000, 0xF8F8F8, 0x3CBCFC, 0x6888FC, 0x9878F8, 0xF878F8, 0xF85898, 0xF87858, 0xFCA044,
    0xF8B800, 0xB8F818, 0x58D854, 0x58F898, 0x00E8D8, 0x787878, 0x000000, 0x000000, 0xFCFCFC, 0xA4E4FC,
    0xB8B8F8, 0xD8B8F8, 0xF8B8F8, 0xF8A4C0, 0xF0D0B0, 0xFCE0A8, 0xF8D878, 0xD8F878, 0xB8F8B8, 0xB8F8D8,
    0x00FCFC, 0xF8D8F8, 0x000000, 0x000000,
];