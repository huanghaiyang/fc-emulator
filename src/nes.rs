//! NES 主机总线：CPU 内存映射、PPU/APU/卡带/手柄连接与整帧运行。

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
    pub dma_stall: u32,
    pub nmi_pending: bool,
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
            dma_stall: 0,
            nmi_pending: false,
        }
    }

    fn dma_read(&mut self, addr: u16) -> u8 {
        match addr {
            0x0000..=0x1FFF => self.ram[(addr & 0x7FF) as usize],
            0x4020..=0xFFFF => self.cart.cpu_read(addr),
            _ => 0,
        }
    }

    fn dmc_read(&mut self, addr: u16) -> u8 {
        match addr {
            0x0000..=0x1FFF => self.ram[(addr & 0x7FF) as usize],
            0x4020..=0xFFFF => self.cart.cpu_read(addr),
            _ => 0,
        }
    }

    fn poll_ppu_nmi(&mut self) {
        if self.ppu.poll_nmi_edge() {
            self.nmi_pending = true;
        }
    }
}

impl Bus for NesBus {
    fn cpu_read(&mut self, addr: u16) -> u8 {
        let val = match addr {
            0x0000..=0x1FFF => self.ram[(addr & 0x7FF) as usize],
            0x2000..=0x3FFF => {
                let v = match addr & 7 {
                    2 => {
                        let v = self.ppu.read_status();
                        self.poll_ppu_nmi();
                        v
                    }
                    4 => self.ppu.read_oam(),
                    7 => self.ppu.read_data(&mut self.cart),
                    _ => self.open_bus,
                };
                self.open_bus = v;
                return v;
            }
            0x4015 => {
                let v = self.apu.read_status();
                self.open_bus = v;
                return v;
            }
            0x4016 => {
                let v = self.ctrl[0].read();
                return v;
            }
            0x4017 => {
                let v = self.ctrl[1].read();
                return v;
            }
            0x4018..=0x401F => return self.open_bus,
            0x4020..=0xFFFF => self.cart.cpu_read(addr),
            _ => self.open_bus,
        };
        self.open_bus = val;
        val
    }

    fn cpu_write(&mut self, addr: u16, val: u8) {
        self.open_bus = val;
        match addr {
            0x0000..=0x1FFF => self.ram[(addr & 0x7FF) as usize] = val,
            0x2000..=0x3FFF => match addr & 7 {
                0 => {
                    self.ppu.write_ctrl(val);
                    self.poll_ppu_nmi();
                }
                1 => self.ppu.mask = val,
                3 => self.ppu.oam_addr = val,
                4 => self.ppu.write_oam(val),
                5 => self.ppu.write_scroll(val),
                6 => self.ppu.write_addr(val),
                7 => self.ppu.write_data(&mut self.cart, val),
                _ => {}
            },
            0x4014 => {
                // OAM DMA：从 CPU 页 $XX00-$XXFF 拷贝 256 字节到 OAM
                let base = (val as u16) << 8;
                let start = self.ppu.oam_addr;
                for i in 0..256u16 {
                    let b = self.dma_read(base | i);
                    self.ppu.oam[((start as u16 + i) & 0xFF) as usize] = b;
                }
                // 513 或 514 个 CPU 周期（奇偶对齐）
                self.dma_stall += 513;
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
}

pub struct Nes {
    pub cpu: Cpu,
    pub bus: NesBus,
    /// 当前累计执行的 CPU 周期
    pub total_cycles: u64,
    /// 在指令最后一个周期才到来的 NMI 边沿（6502 已在倒数第二周期采样过中断，需延迟一条指令响应）
    pub delayed_nmi: bool,
}

impl Nes {
    pub fn new(cart: Cart, sample_rate: u32) -> Self {
        let bus = NesBus::new(cart, sample_rate);
        let mut nes = Nes {
            cpu: Cpu::new(),
            bus,
            total_cycles: 0,
            delayed_nmi: false,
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
        self.bus.dma_stall = 0;
        self.bus.nmi_pending = false;
        self.delayed_nmi = false;
        let mut cpu = std::mem::take(&mut self.cpu);
        cpu.reset(&mut self.bus);
        self.cpu = cpu;
        self.bus.ctrl[0].shift = 0;
        self.bus.ctrl[1].shift = 0;
        self.bus.ctrl[0].strobe = false;
        self.bus.ctrl[1].strobe = false;
        self.total_cycles = 0;
    }

    /// 推进总线上的 PPU / APU / IRQ，共 `cycles` 个 CPU 周期。
    /// 返回 (是否在非末周期出现 NMI 边沿, 是否在末周期出现 NMI 边沿)。
    pub fn tick_bus(&mut self, cycles: u32) -> (bool, bool) {
        let Nes { cpu, bus, .. } = self;
        let mut early = false;
        let mut late = false;
        for i in 0..cycles {
            for _ in 0..3 {
                if bus.ppu.clock(&mut bus.cart) {
                    if i + 1 < cycles {
                        early = true;
                    } else {
                        late = true;
                    }
                }
            }
            bus.apu.tick_cpu();
            if let Some(addr) = bus.apu.take_dmc_request() {
                let b = bus.dmc_read(addr);
                bus.apu.fill_dmc(b);
            }
        }
        cpu.irq_line = bus.apu.irq_line() || bus.cart.irq_line();
        (early, late)
    }

    /// 执行一条 CPU 指令（含 OAM DMA 停顿）。返回消耗的 CPU 周期数。
    pub fn step(&mut self) -> u32 {
        let c = self.cpu.step(&mut self.bus);
        let dma = self.bus.dma_stall;
        self.bus.dma_stall = 0;
        let total = c + dma;
        let (mut early, late) = self.tick_bus(total);
        // 延迟一拍：上一条指令末周期到来的 NMI 边沿在本条指令执行后才能响应
        let carry_over = self.delayed_nmi;
        self.delayed_nmi = late;
        // 指令执行过程中由 poll_ppu_nmi 置位的边沿（如写 $2000）视为本指令内的早边沿
        if self.bus.nmi_pending {
            self.bus.nmi_pending = false;
            early = true;
        }
        if early || carry_over {
            self.cpu.nmi_pending = true;
        }
        self.total_cycles += total as u64;
        total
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