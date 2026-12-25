//! PPU（2C02）逐点（dot）仿真：背景管线、Loopy 滚动、精灵、Sprite0 命中、溢出、VBlank/NMI、
//! PPU 开放总线（衰减寄存器）与 $2007 读缓冲。

use crate::cart::{Cart, MIRROR_FOUR, MIRROR_H, MIRROR_S0, MIRROR_S1, MIRROR_V};

pub const WIDTH: usize = 256;
pub const HEIGHT: usize = 240;

/// PPU 开放总线每一位的衰减时间（约 600ms，单位：PPU dot）
const OPEN_BUS_DECAY_DOTS: u64 = 3_221_591;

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
    /// 开放总线每一位最近一次被刷新为 1 的 dot 计数
    pub io_db_time: [u64; 8],
    /// 累计 PPU dot 计数（开放总线衰减计时）
    pub total_dots: u64,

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

    // 当前扫描线的精灵（上一行求值并在 dot 257 装载）
    pub sprites: [SpriteLine; 8],
    pub sprite_count: u8,

    // ---- 逐点精灵求值（secondary OAM / 溢出标志 / 硬件边界行为） ----
    /// 第二 OAM（求值阶段拷贝到此处，供下一行精灵装载）
    pub secondary_oam: [u8; 32],
    /// 求值写入第二 OAM 的地址（0..=32，超过 32 表示 8 个已满，进入溢出检查）
    pub sec_oam_addr: u16,
    /// 求值读地址：精灵索引 0..63
    pub eval_addr_h: u8,
    /// 求值读地址：精灵内字节偏移 0..3
    pub eval_addr_l: u8,
    /// 当前求值候选是否在本行范围内
    pub eval_in_range: bool,
    /// 本轮求值已结束（8 个已满并触发溢出后，或 OAM 回绕）
    pub eval_copy_done: bool,
    /// 本行第一个进入范围的精灵是否为 OAM 首个（决定 Sprite0 命中）
    pub eval_sprite0: bool,
    /// 溢出后用于让硬件“重新对齐”的计数器
    pub eval_bug_cnt: u8,
    /// 求值期间从 primary OAM 读出的字节
    pub oam_read_buf: u8,

    // NMI 边沿检测
    /// 边沿检测器上一次看到的 NMI 输出电平（VBL && NMI_EN）
    pub nmi_output: bool,
    /// 在 (241,1) 之前一个 dot 读了 $2002：抑制本次 VBL 置位
    pub vbl_suppress: bool,
    /// VBL 置位后延迟锁存 NMI 上升沿的倒计时（读 $2002 清除 VBL 或关闭 NMI 可取消）
    pub nmi_countdown: u8,
    /// 上一 dot 开始时的"渲染开启"状态（用于奇帧跳点判定，模拟 $2001 写在 dot 中途才生效）
    pub rendering_prev: bool,

    // 帧缓冲 ARGB(0x00RRGGBB)
    pub frame_buf: Vec<u32>,
    pub frame_ready: bool,

    // 调试计数
    pub frames_rendered: u64,
}

impl Ppu {
    /// 上电时的调色板内容（与 blargg NES PPU 测试记录的实测值一致：FCEUX 等模拟器同表）
    pub const POWER_UP_PALETTE: [u8; 32] = [
        0x09, 0x01, 0x00, 0x01, 0x00, 0x02, 0x02, 0x0D, 0x08, 0x10, 0x08, 0x24, 0x00, 0x00, 0x04, 0x2C,
        0x09, 0x01, 0x34, 0x03, 0x00, 0x04, 0x00, 0x14, 0x08, 0x3A, 0x00, 0x02, 0x00, 0x20, 0x2C, 0x08,
    ];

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
            io_db_time: [0; 8],
            total_dots: 0,
            vram: vec![0u8; 0x800],
            palette: Self::POWER_UP_PALETTE,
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
            secondary_oam: [0xFF; 32],
            sec_oam_addr: 0,
            eval_addr_h: 0,
            eval_addr_l: 0,
            eval_in_range: false,
            eval_copy_done: false,
            eval_sprite0: false,
            eval_bug_cnt: 0,
            oam_read_buf: 0xFF,
            nmi_output: false,
            vbl_suppress: false,
            nmi_countdown: 0,
            rendering_prev: false,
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
        self.io_db_time = [0; 8];
        self.total_dots = 0;
        self.scanline = 261;
        self.dot = 0;
        self.frame = 0;
        self.odd_frame = false;
        self.bg_shift_lo = 0;
        self.bg_shift_hi = 0;
        self.bg_attr_lo = 0;
        self.bg_attr_hi = 0;
        self.sprite_count = 0;
        self.secondary_oam = [0xFF; 32];
        self.sec_oam_addr = 0;
        self.eval_addr_h = 0;
        self.eval_addr_l = 0;
        self.eval_in_range = false;
        self.eval_copy_done = false;
        self.eval_sprite0 = false;
        self.eval_bug_cnt = 0;
        self.oam_read_buf = 0xFF;
        self.nmi_output = false;
        self.vbl_suppress = false;
        self.nmi_countdown = 0;
        self.rendering_prev = false;
        self.frame_ready = false;
        self.frames_rendered = 0;
        self.vram.iter_mut().for_each(|b| *b = 0);
        self.palette = Self::POWER_UP_PALETTE;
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

    // ---------------- 开放总线（衰减寄存器） ----------------
    /// 读出开放总线当前值（先按衰减时间把超时的 1 位衰减为 0）
    pub fn open_bus_value(&mut self) -> u8 {
        let now = self.total_dots;
        for i in 0..8 {
            let bit = 1u8 << i;
            if self.io_db & bit != 0 && now.saturating_sub(self.io_db_time[i]) > OPEN_BUS_DECAY_DOTS {
                self.io_db &= !bit;
            }
        }
        self.io_db
    }

    /// 以给定值刷新掩码内的开放总线位
    pub fn refresh_open_bus(&mut self, mask: u8, value: u8) {
        let now = self.total_dots;
        for i in 0..8 {
            let bit = 1u8 << i;
            if mask & bit != 0 {
                if value & bit != 0 {
                    self.io_db |= bit;
                    self.io_db_time[i] = now;
                } else {
                    self.io_db &= !bit;
                }
            }
        }
    }

    /// 写任意 PPU 寄存器：整个开放总线被刷新为写入值
    pub fn write_open_bus(&mut self, val: u8) {
        self.refresh_open_bus(0xFF, val);
    }

    #[inline]
    fn update_nmi_line(&mut self) -> bool {
        let out = (self.status & 0x80 != 0) && (self.ctrl & 0x80 != 0);
        let edge = out && !self.nmi_output;
        self.nmi_output = out;
        edge
    }

    // ---------------- CPU 寄存器接口 ----------------
    /// 写 $2000；返回是否立即出现了 NMI 上升沿（VBL 已置位时使能 NMI）
    pub fn write_ctrl(&mut self, val: u8) -> bool {
        self.ctrl = val;
        // 只有 nametable 位被写入 t
        self.t = (self.t & !0x0C00) | ((val as u16 & 0x03) << 10);
        self.write_open_bus(val);
        let new_en = val & 0x80 != 0;
        // 与本 dot 的预渲染行 VBL 清除竞争：清除先于写入生效（同一点上使能 NMI 不会产生边沿）
        if self.scanline == 261 && self.dot == 1 {
            self.status &= !0xE0;
            self.vbl_suppress = false;
            self.nmi_countdown = 0;
            self.update_nmi_line();
        }
        if self.nmi_countdown > 0 {
            // VBL 置位后的上升沿尚在延迟锁存中，由倒计时负责
            if !new_en {
                self.nmi_countdown = 0;
                self.nmi_output = false;
            }
            return false;
        }
        self.update_nmi_line()
    }

    pub fn read_status(&mut self) -> u8 {
        let low = self.open_bus_value() & 0x1F;
        let val = (self.status & 0xE0) | low;
        // 与 VBL 置位竞争：在 (241,1) 执行前读取 → 抑制本次置位
        if self.scanline == 241 && self.dot == 1 {
            self.vbl_suppress = true;
        }
        self.status &= !0x80;
        self.w = false;
        // 低 5 位来自开放总线（不刷新其衰减保持时间）；高 3 位为 PPU 定义值，刷新对应位
        self.refresh_open_bus(0xE0, val);
        self.nmi_countdown = 0;
        self.nmi_output = false;
        val
    }

    pub fn read_oam(&mut self) -> u8 {
        let mut v = self.oam[self.oam_addr as usize];
        // 精灵属性字节的第 2-4 位未实现，恒读为 0
        if self.oam_addr & 3 == 2 {
            v &= !0x1C;
        }
        self.refresh_open_bus(0xFF, v);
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
        let val;
        if addr >= 0x3F00 {
            // 调色板读取无缓冲延迟；高 2 位来自开放总线
            let bus = self.open_bus_value();
            let mut pal = self.palette[Self::pal_index(addr)];
            if self.mask & 0x01 != 0 {
                pal &= 0x30;
            } else {
                pal &= 0x3F;
            }
            val = pal | (bus & 0xC0);
            // 读缓冲区被 "下方" nametable 数据（addr - $1000）填充
            self.read_buffer = self.ppu_read_mem(cart, (addr - 0x1000) & 0x3FFF);
            self.refresh_open_bus(0x3F, val);
        } else {
            val = self.read_buffer;
            self.read_buffer = self.ppu_read_mem(cart, addr);
            self.refresh_open_bus(0xFF, val);
        }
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

    /// 精灵求值开始（dot 65，把 OAMADDR 当作第一个候选的 Y 字节）
    fn sprite_eval_start(&mut self) {
        self.eval_sprite0 = false;
        self.eval_in_range = false;
        self.sec_oam_addr = 0;
        self.eval_bug_cnt = 0;
        self.eval_copy_done = false;
        self.eval_addr_h = (self.oam_addr >> 2) & 0x3F;
        self.eval_addr_l = self.oam_addr & 3;
    }

    /// 逐点推进精灵求值（仅可见行且渲染开启时调用，dot 1..=256）：
    /// 1..64 清理第二 OAM（每 2 dot 写 1 字节 0xFF），65..256 奇 dot 读 primary OAM、
    /// 偶 dot 做范围判断 / 拷贝 / 溢出检查（含硬件的错位 Y 字节 bug）。
    fn sprite_eval_dot(&mut self, dot: u16) {
        if dot <= 64 {
            self.secondary_oam[((dot - 1) >> 1) as usize] = 0xFF;
            self.oam_read_buf = 0xFF;
            return;
        }
        if dot & 1 == 1 {
            if dot == 65 {
                self.sprite_eval_start();
            }
            self.oam_read_buf = self.oam[self.oam_addr as usize];
        } else {
            if dot == 256 {
                self.sprite_count = (((self.sec_oam_addr + 3) >> 2) as u8).min(8);
            }
            self.sprite_eval_step(dot);
            self.oam_addr = (self.eval_addr_h << 2) | (self.eval_addr_l & 3);
        }
    }

    fn sprite_eval_step(&mut self, dot: u16) {
        let sl = self.scanline;
        let height: i32 = if self.ctrl & 0x20 != 0 { 16 } else { 8 };
        let buf = self.oam_read_buf;
        let in_range = sl >= buf as i32 && sl < buf as i32 + height;

        if self.eval_copy_done {
            // 求值已结束：仅按硬件继续递增地址（若第二 OAM 溢出则奇 dot 读到的是第二 OAM）
            if self.sec_oam_addr >= 32 {
                self.oam_read_buf = self.secondary_oam[(self.sec_oam_addr as usize) & 0x1F];
            }
            self.eval_addr_h = (self.eval_addr_h + 1) & 0x3F;
            return;
        }

        if !self.eval_in_range && in_range {
            self.eval_in_range = true;
        }

        if self.sec_oam_addr < 32 {
            // 拷贝候选字节到第二 OAM
            self.secondary_oam[self.sec_oam_addr as usize] = buf;
            if self.eval_in_range {
                if dot == 66 {
                    // 第一个拷贝进来的 Y 在范围内 → 该精灵计为 sprite 0
                    self.eval_sprite0 = true;
                }
                self.eval_addr_l += 1;
                self.sec_oam_addr += 1;
                if self.eval_addr_l >= 4 {
                    self.eval_addr_h = (self.eval_addr_h + 1) & 0x3F;
                    self.eval_addr_l = 0;
                    if self.eval_addr_h == 0 {
                        self.eval_copy_done = true;
                    }
                }
                if self.sec_oam_addr & 3 == 0 {
                    // 4 字节拷贝完成
                    self.eval_in_range = false;
                    if self.eval_addr_l != 0 && !in_range {
                        // 求值起点未对齐时的重新对齐（若最后读到的字节恰好“在范围内”则不重对齐）
                        self.eval_addr_l = 0;
                    }
                }
            } else {
                // 不在本行：跳过整个精灵
                self.eval_addr_h = (self.eval_addr_h + 1) & 0x3F;
                self.eval_addr_l = 0;
                if self.eval_addr_h == 0 {
                    self.eval_copy_done = true;
                }
            }
        } else if self.eval_in_range {
            // 已有 8 个精灵且该候选在范围内 → 置 sprite overflow
            self.status |= 0x20;
            self.eval_addr_l = self.eval_addr_l.wrapping_add(1);
            if self.eval_addr_l == 4 {
                self.eval_addr_h = (self.eval_addr_h + 1) & 0x3F;
                self.eval_addr_l = 0;
            }
            if self.eval_bug_cnt == 0 {
                self.eval_bug_cnt = 3;
            } else {
                self.eval_bug_cnt -= 1;
                if self.eval_bug_cnt == 0 {
                    self.eval_copy_done = true;
                    self.eval_addr_l = 0;
                }
            }
        } else {
            // 不在本行：触发硬件 sprite 求值 bug —— 高、低地址同时递增，
            // 于是下一个候选会把上一个精灵的非 Y 字节当作 Y 判断（错位）
            self.eval_addr_h = (self.eval_addr_h + 1) & 0x3F;
            self.eval_addr_l = (self.eval_addr_l + 1) & 3;
            if self.eval_addr_h == 0 {
                self.eval_copy_done = true;
            }
        }
    }

    /// 在 dot 257 根据第二 OAM 为下一扫描线装载精灵图样数据
    fn load_sprites_for_next_line(&mut self, cart: &mut Cart) {
        let sl = self.scanline;
        let height: i32 = if self.ctrl & 0x20 != 0 { 16 } else { 8 };
        for i in 0..8 {
            self.sprites[i] = SpriteLine::default();
        }
        let cnt = (self.sprite_count as usize).min(8);
        for i in 0..cnt {
            let sy = self.secondary_oam[i * 4] as i32;
            if sy >= 240 {
                continue; // Y >= 240：不在屏幕内
            }
            let row = sl - sy; // 下一行在该精灵内的行号（Y 字节记录的是顶部上一行）
            if row < 0 || row >= height {
                continue;
            }
            let tile = self.secondary_oam[i * 4 + 1];
            let attr = self.secondary_oam[i * 4 + 2];
            let x = self.secondary_oam[i * 4 + 3];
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
            self.sprites[i] = SpriteLine {
                x,
                attr,
                lo,
                hi,
                is_zero: i == 0 && self.eval_sprite0,
            };
        }
    }

    #[inline]
    fn render_pixel(&mut self) {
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
        self.frame_buf[y * WIDTH + x] = self.palette_color(palette_idx);
    }

    /// 推进一个 PPU 点周期；返回是否产生 NMI 上升沿。
    pub fn clock(&mut self, cart: &mut Cart) -> bool {
        self.total_dots += 1;
        let rendering = self.mask & 0x18 != 0;
        let mut nmi_edge = false;

        // 上一 dot 开始时的渲染开关：$2001 的写在 CPU 周期中途（dot 内）才生效，
        // 因此奇帧跳点判定（预渲染行 dot 339）看到的是"写之前"的渲染状态
        let rendering_for_skip = self.rendering_prev;
        self.rendering_prev = rendering;

        let sl = self.scanline;
        let dot = self.dot;

        // ---- 状态标志事件 ----
        if sl == 261 && dot == 1 {
            // 预渲染行 dot 1：清除 VBlank / Sprite0 / Overflow
            self.status &= !0xE0;
            self.vbl_suppress = false;
            self.nmi_countdown = 0;
            self.update_nmi_line();
        }
        if sl == 241 && dot == 1 {
            if self.vbl_suppress {
                // 与读 $2002 竞争：本次 VBL 置位被抑制
                self.vbl_suppress = false;
            } else {
                self.status |= 0x80;
                if self.ctrl & 0x80 != 0 {
                    // 上升沿延迟到 dot 3 末（B4 边界）锁存：同一 dot 边界上先执行 CPU 写（可取消），再锁存边沿
                    self.nmi_countdown = 3;
                }
            }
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
                // 精灵求值已结束：OAMADDR 归零，并根据第二 OAM 装载下一行的精灵
                self.oam_addr = 0;
                self.load_sprites_for_next_line(cart);
            }
            if sl == 261 && (280..305).contains(&dot) {
                self.copy_y();
            }
            if dot == 338 || dot == 340 {
                let a = 0x2000 | (self.v & 0x0FFF);
                self.nt_latch = self.ppu_read_mem(cart, a);
            }
        }

        // 逐点精灵求值（仅可见扫描线；预渲染行不清理第二 OAM 也不求值）
        if rendering && (0..240).contains(&sl) && (1..=256).contains(&dot) {
            self.sprite_eval_dot(dot);
        }

        // 像素输出
        if (0..240).contains(&sl) && (1..=256).contains(&dot) {
            self.render_pixel();
        }

        // 帧结束
        if sl == 241 && dot == 1 {
            self.frame_ready = true;
            self.frames_rendered += 1;
            self.frame += 1;
        }

        // 推进时序
        self.dot += 1;
        if self.scanline == 261 && self.dot == 340 && self.odd_frame && rendering_for_skip {
            // 奇帧且渲染开启：跳过预渲染行 dot 340，直接进入 (0,0)
            // 渲染开关取 dot 339 开始且本周期写入生效之前的值（写周期中途才生效）
            self.dot = 0;
            self.scanline = 0;
            self.odd_frame = false;
        } else if self.dot > 340 {
            self.dot = 0;
            self.scanline += 1;
            if self.scanline > 261 {
                self.scanline = 0;
                self.odd_frame = !self.odd_frame;
            }
        }

        // NMI 上升沿延迟锁存
        if self.nmi_countdown > 0 {
            self.nmi_countdown -= 1;
            if self.nmi_countdown == 0 && self.update_nmi_line() {
                nmi_edge = true;
            }
        }

        nmi_edge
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