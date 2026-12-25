//! iNES 卡带解析与 Mapper 实现：NROM(0) / MMC1(1) / UxROM(2) / CNROM(3) / MMC3(4) / AxROM(7) / Action 53(28) / UNROM-512(30)。

pub const MIRROR_H: u8 = 0;
pub const MIRROR_V: u8 = 1;
pub const MIRROR_S0: u8 = 2;
pub const MIRROR_S1: u8 = 3;
pub const MIRROR_FOUR: u8 = 4;

#[derive(Clone, Default)]
pub struct Mmc3 {
    pub bank_select: u8,
    pub banks: [u8; 8],
    pub ram_protect: u8,
    pub irq_latch: u8,
    pub irq_counter: u8,
    pub irq_reload: bool,
    pub irq_enable: bool,
    pub irq_pending: bool,
    pub last_a12: bool,
}

pub struct Cart {
    pub rom: Vec<u8>, // PRG ROM
    pub chr: Vec<u8>, // CHR ROM 或 CHR RAM
    pub chr_ram: bool,
    pub prg_ram: Vec<u8>,
    pub mapper: u16,
    pub mirroring: u8,
    pub battery: bool,
    pub name: String,
    pub has_trainer: bool,

    // MMC1
    pub m1_shift: u8,
    pub m1_control: u8,
    pub m1_chr0: u8,
    pub m1_chr1: u8,
    pub m1_prg: u8,

    // UxROM / CNROM / AxROM
    pub bank: u8,
    pub chr_bank: u8,

    // MMC3
    pub m3: Mmc3,

    // Mapper 30 (UNROM-512) 简化支持
    pub m30_prg: u8,
    pub m30_chr: u8,

    // Mapper 28 (Action 53, 多合一双模卡带)
    /// $5000 寄存器选择：{D7, D0} → 0=$00 CHR 银行 / 1=$01 内层银行 / 2=$80 模式 / 3=$81 外层银行
    pub m28_sel: u8,
    /// $00：CHR RAM A14-A13
    pub m28_chr: u8,
    /// $01：内层 PRG 银行（低 4 位）
    pub m28_inner: u8,
    /// $80：SS(5:4) PRG 外层 bank 尺寸 / PP(3:2) 模式 / MM(1:0) 镜像
    pub m28_mode: u8,
    /// $81：外层 PRG 银行（低 6 位，对应 A20-A15）
    pub m28_outer: u8,
}

impl Cart {
    pub fn load(data: &[u8], name: &str) -> Result<Cart, String> {
        if data.len() < 16 || &data[0..4] != b"NES\x1a" {
            return Err("不是有效的 iNES ROM 文件".into());
        }
        let prg_banks = data[4] as usize;
        let chr_banks = data[5] as usize;
        let flags6 = data[6];
        let flags7 = data[7];
        let is_nes2 = (flags7 & 0x0C) == 0x08;
        let mut mapper: u16 = ((flags6 >> 4) & 0x0F) as u16 | ((flags7 & 0xF0) as u16);
        if is_nes2 {
            mapper |= ((data[8] & 0x0F) as u16) << 8;
        }
        let battery = flags6 & 0x02 != 0;
        let has_trainer = flags6 & 0x04 != 0;
        let four_screen = flags6 & 0x08 != 0;
        let mirroring = if four_screen {
            MIRROR_FOUR
        } else if flags6 & 0x01 != 0 {
            MIRROR_V
        } else {
            MIRROR_H
        };

        let mut offset = 16 + if has_trainer { 512 } else { 0 };
        let mut prg_size = prg_banks * 0x4000;
        let mut chr_size = chr_banks * 0x2000;
        // NES 2.0：byte9 高 4 位为 PRG ROM 大小 MSB（低 4 位为 PRG-RAM shift），
        // byte11 高 4 位为 CHR ROM 大小 MSB（低 4 位为 CHR-RAM shift）。
        let mut chr_ram_shift = 0usize;
        if is_nes2 {
            let prg_msb = (data[9] >> 4) as usize;
            if prg_msb == 0x0F {
                // 指数表示法
                let exp = (data[9] & 0x0F) as u32;
                let mult = (data[4] as u32) * 2 + 1;
                prg_size = ((1usize << exp) * mult as usize).max(0x4000);
            } else {
                prg_size = ((data[4] as usize) | (prg_msb << 8)) * 0x4000;
            }
            let chr_msb = (data[11] >> 4) as usize;
            chr_ram_shift = (data[11] & 0x0F) as usize;
            if chr_msb == 0x0F {
                let exp = (data[11] & 0x0F) as u32;
                let mult = (data[5] as u32) * 2 + 1;
                chr_size = ((1usize << exp) * mult as usize).max(0x2000);
            } else if chr_msb != 0 {
                chr_size = ((data[5] as usize) | (chr_msb << 8)) * 0x2000;
            }
        }
        if prg_size == 0 {
            prg_size = 0x4000;
        }
        let prg_end = (offset + prg_size).min(data.len());
        let rom = data[offset..prg_end].to_vec();
        offset = prg_end;
        let chr_ram = chr_size == 0;
        let chr = if chr_ram {
            // 大多数 CHR RAM 卡带为 8KB；Action 53 支持 32KB CHR RAM（CHR 银行 A14-A13）
            let mut ram = vec![0u8; if mapper == 28 { 0x8000 } else { 0x2000 }];
            // 部分 NES 2.0 会声明更大的 CHR RAM
            if is_nes2 && chr_ram_shift != 0 {
                let ram_size = (64usize << chr_ram_shift).min(0x20000);
                if ram_size > ram.len() {
                    ram.resize(ram_size, 0);
                }
            }
            ram
        } else {
            let chr_end = (offset + chr_size).min(data.len());
            let mut v = data[offset..chr_end].to_vec();
            if v.len() < 0x2000 {
                v.resize(0x2000, 0);
            }
            v
        };

        let mut prg_ram = vec![0u8; 0x2000];
        // 载入电池存档
        if battery {
            if let Ok(sav) = std::fs::read(format!("{}.sav", name)) {
                let n = sav.len().min(prg_ram.len());
                prg_ram[..n].copy_from_slice(&sav[..n]);
            }
        }

        let mut cart = Cart {
            rom,
            chr,
            chr_ram,
            prg_ram,
            mapper,
            mirroring,
            battery,
            name: name.to_string(),
            has_trainer,
            m1_shift: 0x10,
            m1_control: 0x0C,
            m1_chr0: 0,
            m1_chr1: 0,
            m1_prg: 0,
            bank: 0,
            chr_bank: 0,
            m3: Mmc3::default(),
            m30_prg: 0,
            m30_chr: 0,
            m28_sel: 0,
            m28_chr: 0,
            m28_inner: 0,
            m28_mode: 0,
            m28_outer: 0x3F,
        };
        cart.reset();
        Ok(cart)
    }

    pub fn reset(&mut self) {
        self.m1_shift = 0x10;
        self.m1_control = 0x0C;
        self.m1_chr0 = 0;
        self.m1_chr1 = 0;
        self.m1_prg = 0;
        self.bank = 0;
        self.chr_bank = 0;
        self.m3 = Mmc3::default();
        self.m30_prg = 0;
        self.m30_chr = 0;
        self.m28_sel = 0;
        self.m28_chr = 0;
        self.m28_inner = 0;
        self.m28_mode = 0;
        self.m28_outer = 0x3F;
        if self.mapper == 28 {
            self.m28_update_mirroring();
        }
    }

    /// Mapper 28：按模式寄存器 MM 位更新镜像（0/1=单屏低/高，2=垂直，3=水平）
    fn m28_update_mirroring(&mut self) {
        self.mirroring = match self.m28_mode & 3 {
            0 => MIRROR_S0,
            1 => MIRROR_S1,
            2 => MIRROR_V,
            _ => MIRROR_H,
        };
    }

    pub fn prg_banks_16k(&self) -> usize {
        (self.rom.len() / 0x4000).max(1)
    }
    pub fn chr_banks_1k(&self) -> usize {
        (self.chr.len() / 0x400).max(1)
    }

    // ---------------- CPU 侧 ----------------
    pub fn cpu_read(&mut self, addr: u16) -> u8 {
        match addr {
            0x6000..=0x7FFF => {
                let i = (addr - 0x6000) as usize % self.prg_ram.len();
                self.prg_ram[i]
            }
            0x8000..=0xFFFF => self.read_prg(addr),
            _ => 0,
        }
    }

    pub fn cpu_write(&mut self, addr: u16, val: u8) {
        match addr {
            0x5000..=0x5FFF => {
                // Mapper 28 (Action 53)：$5000 寄存器选择 {D7, D0}
                if self.mapper == 28 {
                    self.m28_sel = ((val & 0x80) >> 6) | (val & 0x01);
                }
            }
            0x6000..=0x7FFF => {
                let i = (addr - 0x6000) as usize % self.prg_ram.len();
                self.prg_ram[i] = val;
            }
            0x8000..=0xFFFF => self.write_reg(addr, val),
            _ => {}
        }
    }

    fn read_prg(&self, addr: u16) -> u8 {
        let rom = &self.rom;
        if rom.is_empty() {
            return 0;
        }
        let len = rom.len();
        let off = match self.mapper {
            0 => {
                if len <= 0x4000 {
                    (addr as usize - 0x8000) & 0x3FFF
                } else {
                    addr as usize - 0x8000
                }
            }
            1 => {
                let mode = (self.m1_control >> 2) & 3;
                let bank_cnt = self.prg_banks_16k();
                let (bank, a) = match mode {
                    0 | 1 => {
                        // 32KB 切换（忽略最低位）
                        let b = (self.m1_prg & 0xFE) as usize;
                        (b, addr as usize - 0x8000)
                    }
                    2 => {
                        if addr < 0xC000 {
                            (0, addr as usize - 0x8000)
                        } else {
                            (self.m1_prg as usize, addr as usize - 0xC000)
                        }
                    }
                    _ => {
                        if addr < 0xC000 {
                            (self.m1_prg as usize, addr as usize - 0x8000)
                        } else {
                            (bank_cnt - 1, addr as usize - 0xC000)
                        }
                    }
                };
                let bank = bank % bank_cnt;
                bank * 0x4000 + a
            }
            2 | 3 => {
                // UxROM / CNROM
                if addr < 0xC000 {
                    let cnt = self.prg_banks_16k();
                    (self.bank as usize % cnt) * 0x4000 + (addr as usize - 0x8000)
                } else {
                    (len - 0x4000) + (addr as usize - 0xC000)
                }
            }
            7 => {
                // AxROM: 32KB 可切换
                let cnt = (self.prg_banks_16k() / 2).max(1);
                let bank = (self.bank as usize) % cnt;
                bank * 0x8000 + (addr as usize - 0x8000)
            }
            4 => {
                let cnt = self.prg_banks_16k();
                let mode = (self.m3.bank_select >> 6) & 1;
                let reg6 = self.m3.banks[6] as usize % cnt;
                let reg7 = self.m3.banks[7] as usize % cnt;
                let bank = match addr {
                    0x8000..=0x9FFF => {
                        if mode == 0 {
                            reg6
                        } else {
                            reg7
                        }
                    }
                    0xA000..=0xBFFF => {
                        if mode == 0 {
                            reg7
                        } else {
                            reg6
                        }
                    }
                    0xC000..=0xDFFF => cnt.saturating_sub(2),
                    _ => cnt - 1,
                };
                bank * 0x4000 + (addr as usize & 0x3FFF)
            }
            30 => {
                // UNROM-512 简化：16KB 切片
                let cnt = self.prg_banks_16k();
                let bank = if addr < 0xC000 {
                    self.m30_prg as usize % cnt
                } else {
                    cnt - 1
                };
                bank * 0x4000 + (addr as usize & 0x3FFF)
            }
            28 => {
                // Action 53：按 $80 模式寄存器计算 16KB 银行号（参考 NESdev 官方 Verilog）
                let a14 = ((addr >> 14) & 1) as usize;
                let size = ((self.m28_mode >> 4) & 3) as usize; // 外层 bank 粒度：0=32K 1=64K 2=128K 3=256K
                let prg_mode = (self.m28_mode >> 2) & 3;
                let inner = (self.m28_inner & 0x0F) as usize;
                let outer = (self.m28_outer & 0x3F) as usize;
                let bank16 = if prg_mode < 2 {
                    // BNROM / AOROM 兼容：32KB 切换
                    ((outer >> size) << (size + 1)) | ((inner & ((1 << size) - 1)) << 1) | a14
                } else {
                    let switchable = if prg_mode == 2 { a14 == 1 } else { a14 == 0 };
                    if switchable {
                        // UNROM 兼容：16KB 切换
                        ((outer >> size) << (size + 1)) | (inner & ((1 << (size + 1)) - 1))
                    } else {
                        // 固定半区：按 32KB 外层 bank 取（外层位直通）
                        (outer << 1) | a14
                    }
                };
                let cnt = self.prg_banks_16k();
                (bank16 % cnt) * 0x4000 + (addr as usize & 0x3FFF)
            }
            _ => addr as usize - 0x8000,
        };
        rom[off % len]
    }

    fn write_reg(&mut self, addr: u16, val: u8) {
        match self.mapper {
            0 => {}
            1 => {
                // MMC1 串行写入
                if val & 0x80 != 0 {
                    self.m1_shift = 0x10;
                    self.m1_control |= 0x0C;
                } else {
                    let complete = self.m1_shift & 1 != 0;
                    self.m1_shift = (self.m1_shift >> 1) | ((val & 1) << 4);
                    if complete {
                        let v = self.m1_shift;
                        self.m1_shift = 0x10;
                        match addr {
                            0x8000..=0x9FFF => {
                                self.m1_control = v;
                                self.mirroring = match v & 3 {
                                    0 => MIRROR_S0,
                                    1 => MIRROR_S1,
                                    2 => MIRROR_V,
                                    _ => MIRROR_H,
                                };
                            }
                            0xA000..=0xBFFF => self.m1_chr0 = v,
                            0xC000..=0xDFFF => self.m1_chr1 = v,
                            _ => self.m1_prg = v & 0x1F,
                        }
                    }
                }
            }
            2 => {
                // UxROM（不掩码，读取时对 bank 数取模，兼容 512KB 大容量卡带）
                self.bank = val;
            }
            3 => {
                // CNROM
                self.chr_bank = val & 0x03;
            }
            7 => {
                // AxROM
                self.bank = val & 0x1F;
                self.mirroring = if val & 0x10 != 0 { MIRROR_S1 } else { MIRROR_S0 };
            }
            4 => {
                // MMC3
                match addr & 0xE001 {
                    0x8000 => self.m3.bank_select = val,
                    0x8001 => {
                        let r = (self.m3.bank_select & 7) as usize;
                        self.m3.banks[r] = val & 0x3F;
                    }
                    0xA000 => {
                        self.m3.ram_protect = val;
                        if val & 0x40 == 0 {
                            self.mirroring = if val & 1 != 0 { MIRROR_H } else { MIRROR_V };
                        }
                    }
                    0xA001 => self.m3.ram_protect = val,
                    0xC000 => self.m3.irq_latch = val,
                    0xC001 => {
                        self.m3.irq_counter = 0;
                        self.m3.irq_reload = true;
                    }
                    0xE000 => {
                        self.m3.irq_enable = false;
                        self.m3.irq_pending = false;
                    }
                    0xE001 => self.m3.irq_enable = true,
                    _ => {}
                }
            }
            30 => {
                // UNROM-512：带总线冲突（与 ROM 对应字节相与）
                let len = self.rom.len();
                if len == 0 {
                    return;
                }
                let idx = match addr {
                    0x8000..=0xBFFF => self.m30_prg as usize * 0x4000 + (addr as usize & 0x3FFF),
                    _ => len - 0x4000 + (addr as usize - 0xC000),
                };
                let val = val & self.rom[idx % len];
                self.m30_prg = val & 0x1F;
                self.m30_chr = (val >> 5) & 0x03;
                if val & 0x40 != 0 {
                    // 关掉 PRG RAM
                }
            }
            28 => {
                // Action 53：$5000-$5FFF 选寄存器，$8000-$FFFF 写值（无总线冲突）
                match self.m28_sel & 3 {
                    0 => {
                        self.m28_chr = val & 0x03;
                        // 单屏镜像模式下 D4 改写 mode 的 bit0
                        if self.m28_mode & 0x02 == 0 {
                            self.m28_mode = (self.m28_mode & !0x01) | ((val >> 4) & 1);
                        }
                    }
                    1 => {
                        self.m28_inner = val & 0x0F;
                        if self.m28_mode & 0x02 == 0 {
                            self.m28_mode = (self.m28_mode & !0x01) | ((val >> 4) & 1);
                        }
                    }
                    2 => self.m28_mode = val & 0x3F,
                    _ => self.m28_outer = val & 0x3F,
                }
                self.m28_update_mirroring();
            }
            _ => {}
        }
    }

    pub fn irq_line(&self) -> bool {
        self.mapper == 4 && self.m3.irq_pending
    }

    // ---------------- PPU 侧 ----------------
    /// PPU 读取 $0000-$1FFF（CHR），同时用于 MMC3 的 A12 扫描线计数。
    pub fn ppu_read(&mut self, addr: u16) -> u8 {
        let addr = addr & 0x1FFF;
        if self.mapper == 4 {
            let a12 = addr & 0x1000 != 0;
            if a12 && !self.m3.last_a12 {
                // 上升沿
                if self.m3.irq_counter == 0 || self.m3.irq_reload {
                    self.m3.irq_counter = self.m3.irq_latch;
                    self.m3.irq_reload = false;
                } else {
                    self.m3.irq_counter = self.m3.irq_counter.wrapping_sub(1);
                }
                if self.m3.irq_counter == 0 && self.m3.irq_enable {
                    self.m3.irq_pending = true;
                }
            }
            self.m3.last_a12 = a12;
        }
        let off = match self.mapper {
            0 => addr as usize,
            1 => {
                let chr_mode = (self.m1_control >> 4) & 1;
                let cnt = self.chr_banks_1k();
                if chr_mode == 0 {
                    // 8KB 切换：忽略低 3 位
                    let bank = (self.m1_chr0 & 0x1E) as usize / 2; // 4KB 单位? 视为 8KB
                    let _ = bank;
                    let base = ((self.m1_chr0 & 0x1E) as usize) * 0x400;
                    base + addr as usize
                } else {
                    if addr < 0x1000 {
                        (self.m1_chr0 as usize % cnt) * 0x1000 + addr as usize
                    } else {
                        (self.m1_chr1 as usize % cnt) * 0x1000 + (addr as usize - 0x1000)
                    }
                }
            }
            3 => (self.chr_bank as usize) * 0x2000 + addr as usize,
            4 => {
                let cnt = self.chr_banks_1k();
                let mode = (self.m3.bank_select >> 7) & 1;
                let slot = (addr >> 10) as usize; // 0..7
                let b = &self.m3.banks;
                let bank1k = if mode == 0 {
                    match slot {
                        0 => (b[0] & 0xFE) as usize,
                        1 => (b[0] | 1) as usize,
                        2 => (b[1] & 0xFE) as usize,
                        3 => (b[1] | 1) as usize,
                        s => b[2 + (s - 4)] as usize,
                    }
                } else {
                    match slot {
                        0 => b[2] as usize,
                        1 => b[3] as usize,
                        2 => b[4] as usize,
                        3 => b[5] as usize,
                        4 => (b[0] & 0xFE) as usize,
                        5 => (b[0] | 1) as usize,
                        6 => (b[1] & 0xFE) as usize,
                        _ => (b[1] | 1) as usize,
                    }
                };
                bank1k % cnt * 0x400 + (addr as usize & 0x3FF)
            }
            30 => {
                // UNROM-512: CHR RAM 以 8KB 为单位分 bank
                let chr_len = self.chr.len();
                let banks8k = (chr_len / 0x2000).max(1);
                let base = ((self.m30_chr as usize) % banks8k) * 0x2000;
                (base + addr as usize) % chr_len
            }
            28 => {
                // Action 53：CHR RAM A14-A13 由 $00 寄存器选择（8KB 分 bank）
                let chr_len = self.chr.len();
                let banks8k = (chr_len / 0x2000).max(1);
                ((self.m28_chr as usize % banks8k) * 0x2000 + addr as usize) % chr_len
            }
            _ => addr as usize,
        };
        let len = self.chr.len();
        if len == 0 {
            0
        } else {
            self.chr[off % len]
        }
    }

    pub fn ppu_write(&mut self, addr: u16, val: u8) {
        if !self.chr_ram {
            return;
        }
        let addr = addr & 0x1FFF;
        let len = self.chr.len();
        let off = match self.mapper {
            1 => {
                let chr_mode = (self.m1_control >> 4) & 1;
                let cnt = self.chr_banks_1k();
                if chr_mode == 0 {
                    ((self.m1_chr0 & 0x1E) as usize) * 0x400 + addr as usize
                } else if addr < 0x1000 {
                    (self.m1_chr0 as usize % cnt) * 0x1000 + addr as usize
                } else {
                    (self.m1_chr1 as usize % cnt) * 0x1000 + (addr as usize - 0x1000)
                }
            }
            4 => {
                let cnt = self.chr_banks_1k();
                let mode = (self.m3.bank_select >> 7) & 1;
                let slot = (addr >> 10) as usize;
                let b = &self.m3.banks;
                let bank1k = if mode == 0 {
                    match slot {
                        0 => (b[0] & 0xFE) as usize,
                        1 => (b[0] | 1) as usize,
                        2 => (b[1] & 0xFE) as usize,
                        3 => (b[1] | 1) as usize,
                        s => b[2 + (s - 4)] as usize,
                    }
                } else {
                    match slot {
                        0 => b[2] as usize,
                        1 => b[3] as usize,
                        2 => b[4] as usize,
                        3 => b[5] as usize,
                        4 => (b[0] & 0xFE) as usize,
                        5 => (b[0] | 1) as usize,
                        6 => (b[1] & 0xFE) as usize,
                        _ => (b[1] | 1) as usize,
                    }
                };
                bank1k % cnt * 0x400 + (addr as usize & 0x3FF)
            }
            30 => {
                let banks8k = (len / 0x2000).max(1);
                ((self.m30_chr as usize) % banks8k) * 0x2000 + addr as usize
            }
            28 => {
                let banks8k = (len / 0x2000).max(1);
                ((self.m28_chr as usize % banks8k) * 0x2000 + addr as usize) % len
            }
            _ => addr as usize,
        };
        self.chr[off % len] = val;
    }

    pub fn save_battery(&self) {
        if self.battery {
            let _ = std::fs::write(format!("{}.sav", self.name), &self.prg_ram);
        }
    }

    pub fn mapper_name(&self) -> &'static str {
        match self.mapper {
            0 => "NROM",
            1 => "MMC1",
            2 => "UxROM",
            3 => "CNROM",
            4 => "MMC3",
            7 => "AxROM",
            28 => "Action 53",
            30 => "UNROM-512",
            _ => "未知",
        }
    }
}