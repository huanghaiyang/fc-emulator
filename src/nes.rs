//! NES 主机总线：CPU 内存映射、PPU/APU/卡带/手柄连接与整帧运行。
//!
//! 每个 CPU 周期（一次 `cpu_read`/`cpu_write`）都会推进 3 个 PPU dot 与
//! 1 个 APU CPU 周期；OAM DMA 与 DMC DMA 的停顿周期也按周期推进。

use crate::apu::Apu;
use crate::cart::Cart;
use crate::cpu::{Bus, Cpu};
use crate::ppu::Ppu;

#[derive(Clone, Copy, Default)]
pub struct Controller {
    pub buttons: u8,
    pub strobe: bool,
    pub shift: u8,
}

impl Controller {
    pub const A: u8 = 0x01;
    pub const B: u8 = 0x02;
    pub const SELECT: u8 = 0x04;
    pub const START: u8 = 0x08;
    pub const UP: u8 = 0x10;
    pub const DOWN: u8 = 0x20;
    pub const LEFT: u8 = 0x40;
    pub const RIGHT: u8 = 0x80;

    pub fn write(&mut self, val: u8) {
        self.strobe = val & 1 != 0;
        if self.strobe {
            self.shift = self.buttons;
        }
    }

    pub fn read(&mut self) -> u8 {
        let v = self.shift & 1;
        if self.strobe {
            self.shift = self.buttons;
        } else {
            self.shift = (self.shift >> 1) | 0x80;
        }
        v | 0x40
    }
}

pub struct NesBus {
    pub ram: [u8; 0x800],
    pub ppu: Ppu,
    pub apu: Apu,
    pub cart: Cart,
    pub ctrl: [Controller; 2],
    pub open_bus: u8,
    /// NMI 上升沿锁存（等待 CPU 在指令倒数第二周期轮询）
    pub nmi_pending: bool,
    /// 已完成的 CPU 周期计数（含 DMA 停顿周期）
    pub cycles: u64,
    /// 挂起的 OAM DMA 源页（写入 $4014 后立即执行）
    pub oam_dma_page: Option<u8>,
}

impl NesBus {
    pub fn new(cart: Cart, sample_rate: u32) -> Self {
        let mut ppu = Ppu::new();
        ppu.ensure_vram_size(&cart);
        NesBus {
            ram: [0u8; 0x800],
            ppu,
            apu: Apu::new(sample_rate),
            cart,
            ctrl: [Controller::default(); 2],
            open_bus: 0,
            nmi_pending: false,
            cycles: 0,
            oam_dma_page: None,
        }
    }

    /// 推进一个 CPU 周期：3 个 PPU dot + 1 个 APU CPU 周期
    #[inline]
    fn tick_cycle(&mut self) {
        for _ in 0..3 {
            if self.ppu.clock(&mut self.cart) {
                self.nmi_pending = true;
            }
        }
        self.apu.tick_cpu();
        self.cycles += 1;
    }

    /// 不做周期推进的纯总线读（供 DMA 使用）
    fn read_inner(&mut self, addr: u16) -> u8 {
        match addr {
            0x0000..=0x1FFF => {
                let v = self.ram[(addr & 0x7FF) as usize];
                self.open_bus = v;
                v
            }
            0x2000..=0x3FFF => {
                let v = match addr & 7 {
                    2 => self.ppu.read_status(),
                    4 => self.ppu.read_oam(),
                    7 => self.ppu.read_data(&mut self.cart),
                    // 只写/未实现读的 PPU 寄存器返回 PPU 开放总线
                    _ => self.ppu.open_bus_value(),
                };
                self.open_bus = v;
                v
            }
            0x4015 => {
                let v = self.apu.read_status();
                self.open_bus = (v & 0x1F) | (self.open_bus & 0xE0);
                v
            }
            0x4016 => {
                let v = self.ctrl[0].read();
                self.open_bus = (v & 0x1F) | (self.open_bus & 0xE0);
                v
            }
            0x4017 => {
                let v = self.ctrl[1].read();
                self.open_bus = (v & 0x1F) | (self.open_bus & 0xE0);
                v
            }
            0x4018..=0x401F => self.open_bus,
            0x4020..=0xFFFF => {
                let v = self.cart.cpu_read(addr);
                self.open_bus = v;
                v
            }
            _ => self.open_bus,
        }
    }

    /// 不做周期推进的纯总线写（供 DMA 使用）
    fn write_inner(&mut self, addr: u16, val: u8) {
        self.open_bus = val;
        match addr {
            0x0000..=0x1FFF => self.ram[(addr & 0x7FF) as usize] = val,
            0x2000..=0x3FFF => {
                // 写任意 PPU 寄存器都会刷新 PPU 开放总线（衰减寄存器）
                self.ppu.write_open_bus(val);
                match addr & 7 {
                    0 => {
                        if self.ppu.write_ctrl(val) {
                            self.nmi_pending = true;
                        }
                    }
                    1 => self.ppu.mask = val,
                    3 => self.ppu.oam_addr = val,
                    4 => self.ppu.write_oam(val),
                    5 => self.ppu.write_scroll(val),
                    6 => self.ppu.write_addr(val),
                    7 => self.ppu.write_data(&mut self.cart, val),
                    _ => {}
                }
            }
            0x4014 => {
                self.oam_dma_page = Some(val);
            }
            0x4016 => {
                self.ctrl[0].write(val);
                self.ctrl[1].write(val);
            }
            0x4000..=0x4013 | 0x4015 | 0x4017 => self.apu.write(addr, val),
            0x4020..=0xFFFF => self.cart.cpu_write(addr, val),
            _ => {}
        }
    }

    /// OAM DMA：写 $4014 后立即占用 513/514 个 CPU 周期完成 256 字节拷贝
    fn run_oam_dma(&mut self, page: u8) {
        let odd = self.cycles & 1 == 1;
        let halt = if odd { 2usize } else { 1usize };
        let total = 512 + halt;
        let _ = total;
        for _ in 0..halt {
            self.tick_cycle();
        }
        let base = (page as u16) << 8;
        for i in 0..256u16 {
            let b = self.read_inner(base | i); // get 周期
            self.tick_cycle();
            let a = self.ppu.oam_addr;
            self.ppu.oam[a as usize] = b; // put 周期：等价于写 $2004
            self.ppu.oam_addr = a.wrapping_add(1);
            self.ppu.io_db = b;
            self.tick_cycle();
        }
    }

    /// DMC DMA：在 CPU 读周期前插入若干停顿周期并取一个样本字节
    fn run_dmc_dma(&mut self, addr: u16) {
        // 4 个周期：2 个对齐/停顿周期 + 1 个取数字节 + 1 个恢复周期
        self.tick_cycle();
        self.tick_cycle();
        let b = self.read_inner(addr);
        self.apu.fill_dmc(b);
        self.tick_cycle();
    }
}

impl Bus for NesBus {
    fn cpu_read(&mut self, addr: u16) -> u8 {
        if let Some(dma_addr) = self.apu.take_dmc_request() {
            self.run_dmc_dma(dma_addr);
        }
        let val = self.read_inner(addr);
        self.tick_cycle();
        val
    }

    fn cpu_write(&mut self, addr: u16, val: u8) {
        self.write_inner(addr, val);
        self.tick_cycle();
        if let Some(page) = self.oam_dma_page.take() {
            self.run_oam_dma(page);
        }
    }

    fn irq_level(&self) -> bool {
        self.apu.irq_line() || self.cart.irq_line()
    }

    fn take_nmi_edge(&mut self) -> bool {
        let v = self.nmi_pending;
        self.nmi_pending = false;
        v
    }
}

pub struct Nes {
    pub cpu: Cpu,
    pub bus: NesBus,
    /// 当前累计执行的 CPU 周期（含 DMA 停顿周期）
    pub total_cycles: u64,
}

impl Nes {
    pub fn new(cart: Cart, sample_rate: u32) -> Self {
        let bus = NesBus::new(cart, sample_rate);
        let mut nes = Nes {
            cpu: Cpu::new(),
            bus,
            total_cycles: 0,
        };
        nes.reset();
        nes
    }

    pub fn reset(&mut self) {
        self.bus.ram.fill(0);
        self.bus.ppu.ensure_vram_size(&self.bus.cart);
        self.bus.ppu.reset();
        self.bus.apu.reset();
        self.bus.cart.reset();
        self.bus.open_bus = 0;
        self.bus.nmi_pending = false;
        self.bus.oam_dma_page = None;
        self.bus.cycles = 0;
        let mut cpu = std::mem::take(&mut self.cpu);
        cpu.reset(&mut self.bus);
        self.cpu = cpu;
        self.bus.ctrl[0].shift = 0;
        self.bus.ctrl[1].shift = 0;
        self.bus.ctrl[0].strobe = false;
        self.bus.ctrl[1].strobe = false;
        self.total_cycles = self.bus.cycles;
    }

    /// 执行一条 CPU 指令（或一次中断序列，含 DMA 停顿）。返回消耗的 CPU 周期数。
    pub fn step(&mut self) -> u32 {
        let start = self.bus.cycles;
        self.cpu.step(&mut self.bus);
        let d = (self.bus.cycles - start) as u32;
        self.total_cycles = self.bus.cycles;
        d
    }

    /// 跑到 PPU 帧就绪（扫描线 241 dot 1）。返回本帧消耗的 CPU 周期数。
    pub fn run_frame(&mut self) -> u32 {
        self.bus.ppu.frame_ready = false;
        let mut total = 0u32;
        let mut guard = 0u64;
        while !self.bus.ppu.frame_ready {
            total += self.step();
            guard += 1;
            if guard > 1_000_000 {
                // 保护：极端情况下避免死循环
                break;
            }
        }
        total
    }
}