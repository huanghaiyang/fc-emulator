//! 6502 (Ricoh 2A03) CPU 核心。
//!
//! 指令级仿真：每条指令按正确的总线访问顺序执行，并返回精确的时钟周期数
//! （含页跨越、分支、RMW 等额外周期），覆盖全部官方指令和常用非官方指令。

pub const FLAG_C: u8 = 0x01;
pub const FLAG_Z: u8 = 0x02;
pub const FLAG_I: u8 = 0x04;
pub const FLAG_D: u8 = 0x08;
pub const FLAG_B: u8 = 0x10;
pub const FLAG_U: u8 = 0x20;
pub const FLAG_V: u8 = 0x40;
pub const FLAG_N: u8 = 0x80;

pub trait Bus {
    fn cpu_read(&mut self, addr: u16) -> u8;
    fn cpu_write(&mut self, addr: u16, val: u8);
}

#[derive(Clone)]
pub struct Cpu {
    pub a: u8,
    pub x: u8,
    pub y: u8,
    pub sp: u8,
    pub pc: u16,
    pub p: u8,
    /// 累计执行的 CPU 周期数（调试/测试用）
    pub cycles: u64,
    /// NMI 边沿锁存（由 PPU 在 NMI 输出上升沿时置位）
    pub nmi_pending: bool,
    /// IRQ 电平（APU / Mapper 拉低 IRQ 时为 true）
    pub irq_line: bool,
    /// 统计：已响应的 NMI / IRQ 次数（调试用）
    pub nmi_count: u64,
    pub irq_count: u64,
}

impl Default for Cpu {
    fn default() -> Self {
        Self::new()
    }
}

impl Cpu {
    pub fn new() -> Self {
        Cpu {
            a: 0,
            x: 0,
            y: 0,
            sp: 0xFD,
            pc: 0,
            p: 0x24,
            cycles: 0,
            nmi_pending: false,
            irq_line: false,
            nmi_count: 0,
            irq_count: 0,
        }
    }

    pub fn reset<B: Bus>(&mut self, bus: &mut B) {
        self.a = 0;
        self.x = 0;
        self.y = 0;
        self.sp = 0xFD;
        self.p = 0x24;
        self.nmi_pending = false;
        self.irq_line = false;
        self.pc = self.read16(bus, 0xFFFC);
        self.cycles = 7;
    }

    #[inline]
    fn read_pc<B: Bus>(&mut self, bus: &mut B) -> u8 {
        let v = bus.cpu_read(self.pc);
        self.pc = self.pc.wrapping_add(1);
        v
    }

    #[inline]
    fn read16<B: Bus>(&mut self, bus: &mut B, addr: u16) -> u16 {
        let lo = bus.cpu_read(addr) as u16;
        let hi = bus.cpu_read(addr.wrapping_add(1)) as u16;
        lo | (hi << 8)
    }

    /// 模拟一次空读（DMA / 中断序列中的额外周期）
    #[inline]
    fn idle<B: Bus>(&mut self, bus: &mut B) {
        bus.cpu_read(self.pc);
    }

    #[inline]
    fn push<B: Bus>(&mut self, bus: &mut B, v: u8) {
        bus.cpu_write(0x0100 | self.sp as u16, v);
        self.sp = self.sp.wrapping_sub(1);
    }

    #[inline]
    fn pop<B: Bus>(&mut self, bus: &mut B) -> u8 {
        self.sp = self.sp.wrapping_add(1);
        bus.cpu_read(0x0100 | self.sp as u16)
    }

    #[inline]
    fn push16<B: Bus>(&mut self, bus: &mut B, v: u16) {
        self.push(bus, (v >> 8) as u8);
        self.push(bus, v as u8);
    }

    #[inline]
    fn pop16<B: Bus>(&mut self, bus: &mut B) -> u16 {
        let lo = self.pop(bus) as u16;
        let hi = self.pop(bus) as u16;
        lo | (hi << 8)
    }

    // ---------- 寻址 ----------
    #[inline]
    fn addr_zp<B: Bus>(&mut self, bus: &mut B) -> u16 {
        self.read_pc(bus) as u16
    }
    #[inline]
    fn addr_zpx<B: Bus>(&mut self, bus: &mut B) -> u16 {
        self.read_pc(bus).wrapping_add(self.x) as u16
    }
    #[inline]
    fn addr_zpy<B: Bus>(&mut self, bus: &mut B) -> u16 {
        self.read_pc(bus).wrapping_add(self.y) as u16
    }
    #[inline]
    fn addr_abs<B: Bus>(&mut self, bus: &mut B) -> u16 {
        let lo = self.read_pc(bus) as u16;
        let hi = self.read_pc(bus) as u16;
        lo | (hi << 8)
    }
    #[inline]
    fn addr_absx<B: Bus>(&mut self, bus: &mut B) -> (u16, bool) {
        let base = self.addr_abs(bus);
        let a = base.wrapping_add(self.x as u16);
        (a, (base & 0xFF00) != (a & 0xFF00))
    }
    #[inline]
    fn addr_absy<B: Bus>(&mut self, bus: &mut B) -> (u16, bool) {
        let base = self.addr_abs(bus);
        let a = base.wrapping_add(self.y as u16);
        (a, (base & 0xFF00) != (a & 0xFF00))
    }
    #[inline]
    fn addr_izx<B: Bus>(&mut self, bus: &mut B) -> u16 {
        let zp = self.read_pc(bus).wrapping_add(self.x);
        let lo = bus.cpu_read(zp as u16) as u16;
        let hi = bus.cpu_read(zp.wrapping_add(1) as u16) as u16;
        lo | (hi << 8)
    }
    #[inline]
    fn addr_izy<B: Bus>(&mut self, bus: &mut B) -> (u16, bool) {
        let zp = self.read_pc(bus);
        let lo = bus.cpu_read(zp as u16) as u16;
        let hi = bus.cpu_read(zp.wrapping_add(1) as u16) as u16;
        let base = lo | (hi << 8);
        let a = base.wrapping_add(self.y as u16);
        (a, (base & 0xFF00) != (a & 0xFF00))
    }

    // ---------- ALU ----------
    #[inline]
    fn set_nz(&mut self, v: u8) {
        self.p = (self.p & !(FLAG_N | FLAG_Z)) | (v & 0x80) | if v == 0 { FLAG_Z } else { 0 };
    }
    #[inline]
    fn set_flag(&mut self, flag: u8, on: bool) {
        if on {
            self.p |= flag;
        } else {
            self.p &= !flag;
        }
    }
    #[inline]
    fn adc(&mut self, v: u8) {
        let a = self.a as u16;
        let c = (self.p & FLAG_C) as u16;
        let sum = a + v as u16 + c;
        let r = sum as u8;
        self.set_flag(FLAG_C, sum > 0xFF);
        self.set_flag(FLAG_V, ((!(self.a ^ v) & (self.a ^ r)) & 0x80) != 0);
        self.a = r;
        self.set_nz(r);
    }
    #[inline]
    fn sbc(&mut self, v: u8) {
        self.adc(v ^ 0xFF);
    }
    #[inline]
    fn cmp(&mut self, reg: u8, v: u8) {
        let diff = reg.wrapping_sub(v);
        self.set_flag(FLAG_C, reg >= v);
        self.set_nz(diff);
    }
    #[inline]
    fn and(&mut self, v: u8) {
        self.a &= v;
        let r = self.a;
        self.set_nz(r);
    }
    #[inline]
    fn ora(&mut self, v: u8) {
        self.a |= v;
        let r = self.a;
        self.set_nz(r);
    }
    #[inline]
    fn eor(&mut self, v: u8) {
        self.a ^= v;
        let r = self.a;
        self.set_nz(r);
    }
    #[inline]
    fn asl(&mut self, v: u8) -> u8 {
        self.set_flag(FLAG_C, v & 0x80 != 0);
        let r = v << 1;
        self.set_nz(r);
        r
    }
    #[inline]
    fn lsr(&mut self, v: u8) -> u8 {
        self.set_flag(FLAG_C, v & 0x01 != 0);
        let r = v >> 1;
        self.set_nz(r);
        r
    }
    #[inline]
    fn rol(&mut self, v: u8) -> u8 {
        let c = self.p & FLAG_C;
        self.set_flag(FLAG_C, v & 0x80 != 0);
        let r = (v << 1) | c;
        self.set_nz(r);
        r
    }
    #[inline]
    fn ror(&mut self, v: u8) -> u8 {
        let c = self.p & FLAG_C;
        self.set_flag(FLAG_C, v & 0x01 != 0);
        let r = (v >> 1) | (c << 7);
        self.set_nz(r);
        r
    }

    #[inline]
    fn branch<B: Bus>(&mut self, bus: &mut B, cond: bool) -> u32 {
        let off = self.read_pc(bus) as i8;
        if cond {
            let old = self.pc;
            let target = old.wrapping_add(off as u16);
            self.pc = target;
            2 + if (old & 0xFF00) != (target & 0xFF00) { 2 } else { 1 }
        } else {
            2
        }
    }

    // ---------- 执行一条指令 ----------
    /// 执行一条指令并返回消耗的 CPU 周期数。
    pub fn step<B: Bus>(&mut self, bus: &mut B) -> u32 {
        if self.nmi_pending {
            self.nmi_pending = false;
            self.nmi_count += 1;
            self.idle(bus);
            self.idle(bus);
            self.push16(bus, self.pc);
            let p = (self.p | FLAG_U) & !FLAG_B;
            self.push(bus, p);
            self.p |= FLAG_I;
            self.pc = self.read16(bus, 0xFFFA);
            self.cycles += 7;
            return 7;
        }
        if self.irq_line && (self.p & FLAG_I) == 0 {
            self.irq_count += 1;
            self.idle(bus);
            self.idle(bus);
            self.push16(bus, self.pc);
            let p = (self.p | FLAG_U) & !FLAG_B;
            self.push(bus, p);
            self.p |= FLAG_I;
            self.pc = self.read16(bus, 0xFFFE);
            self.cycles += 7;
            return 7;
        }
        let op = self.read_pc(bus);
        let c = self.exec(op, bus);
        self.cycles += c as u64;
        c
    }

    fn exec<B: Bus>(&mut self, op: u8, bus: &mut B) -> u32 {
        use FLAG_C;
        match op {
            // ================= LDA =================
            0xA9 => { let v = self.read_pc(bus); self.a = v; self.set_nz(v); 2 }
            0xA5 => { let a = self.addr_zp(bus); let v = bus.cpu_read(a); self.a = v; self.set_nz(v); 3 }
            0xB5 => { let a = self.addr_zpx(bus); let v = bus.cpu_read(a); self.a = v; self.set_nz(v); 4 }
            0xAD => { let a = self.addr_abs(bus); let v = bus.cpu_read(a); self.a = v; self.set_nz(v); 4 }
            0xBD => { let (a, x) = self.addr_absx(bus); let v = bus.cpu_read(a); self.a = v; self.set_nz(v); 4 + x as u32 }
            0xB9 => { let (a, x) = self.addr_absy(bus); let v = bus.cpu_read(a); self.a = v; self.set_nz(v); 4 + x as u32 }
            0xA1 => { let a = self.addr_izx(bus); let v = bus.cpu_read(a); self.a = v; self.set_nz(v); 6 }
            0xB1 => { let (a, x) = self.addr_izy(bus); let v = bus.cpu_read(a); self.a = v; self.set_nz(v); 5 + x as u32 }

            // ================= LDX =================
            0xA2 => { let v = self.read_pc(bus); self.x = v; self.set_nz(v); 2 }
            0xA6 => { let a = self.addr_zp(bus); let v = bus.cpu_read(a); self.x = v; self.set_nz(v); 3 }
            0xB6 => { let a = self.addr_zpy(bus); let v = bus.cpu_read(a); self.x = v; self.set_nz(v); 4 }
            0xAE => { let a = self.addr_abs(bus); let v = bus.cpu_read(a); self.x = v; self.set_nz(v); 4 }
            0xBE => { let (a, x) = self.addr_absy(bus); let v = bus.cpu_read(a); self.x = v; self.set_nz(v); 4 + x as u32 }

            // ================= LDY =================
            0xA0 => { let v = self.read_pc(bus); self.y = v; self.set_nz(v); 2 }
            0xA4 => { let a = self.addr_zp(bus); let v = bus.cpu_read(a); self.y = v; self.set_nz(v); 3 }
            0xB4 => { let a = self.addr_zpx(bus); let v = bus.cpu_read(a); self.y = v; self.set_nz(v); 4 }
            0xAC => { let a = self.addr_abs(bus); let v = bus.cpu_read(a); self.y = v; self.set_nz(v); 4 }
            0xBC => { let (a, x) = self.addr_absx(bus); let v = bus.cpu_read(a); self.y = v; self.set_nz(v); 4 + x as u32 }

            // ================= STA =================
            0x85 => { let a = self.addr_zp(bus); bus.cpu_write(a, self.a); 3 }
            0x95 => { let a = self.addr_zpx(bus); bus.cpu_write(a, self.a); 4 }
            0x8D => { let a = self.addr_abs(bus); bus.cpu_write(a, self.a); 4 }
            0x9D => { let a = self.addr_absx(bus).0; bus.cpu_write(a, self.a); 5 }
            0x99 => { let a = self.addr_absy(bus).0; bus.cpu_write(a, self.a); 5 }
            0x81 => { let a = self.addr_izx(bus); bus.cpu_write(a, self.a); 6 }
            0x91 => { let a = self.addr_izy(bus).0; bus.cpu_write(a, self.a); 6 }

            // ================= STX / STY =================
            0x86 => { let a = self.addr_zp(bus); bus.cpu_write(a, self.x); 3 }
            0x96 => { let a = self.addr_zpy(bus); bus.cpu_write(a, self.x); 4 }
            0x8E => { let a = self.addr_abs(bus); bus.cpu_write(a, self.x); 4 }
            0x84 => { let a = self.addr_zp(bus); bus.cpu_write(a, self.y); 3 }
            0x94 => { let a = self.addr_zpx(bus); bus.cpu_write(a, self.y); 4 }
            0x8C => { let a = self.addr_abs(bus); bus.cpu_write(a, self.y); 4 }

            // ================= 传输 =================
            0xAA => { self.x = self.a; self.set_nz(self.x); 2 } // TAX
            0xA8 => { self.y = self.a; self.set_nz(self.y); 2 } // TAY
            0x8A => { self.a = self.x; self.set_nz(self.a); 2 } // TXA
            0x98 => { self.a = self.y; self.set_nz(self.a); 2 } // TYA
            0xBA => { self.x = self.sp; self.set_nz(self.x); 2 } // TSX
            0x9A => { self.sp = self.x; 2 } // TXS

            // ================= 栈 =================
            0x48 => { self.push(bus, self.a); 3 } // PHA
            0x08 => { let p = self.p | FLAG_B | FLAG_U; self.push(bus, p); 3 } // PHP
            0x68 => { self.a = self.pop(bus); self.set_nz(self.a); 4 } // PLA
            0x28 => { self.p = (self.pop(bus) & !FLAG_B) | FLAG_U; 4 } // PLP

            // ================= 逻辑 =================
            0x29 => { let v = self.read_pc(bus); self.and(v); 2 }
            0x25 => { let a = self.addr_zp(bus); let v = bus.cpu_read(a); self.and(v); 3 }
            0x35 => { let a = self.addr_zpx(bus); let v = bus.cpu_read(a); self.and(v); 4 }
            0x2D => { let a = self.addr_abs(bus); let v = bus.cpu_read(a); self.and(v); 4 }
            0x3D => { let (a, x) = self.addr_absx(bus); let v = bus.cpu_read(a); self.and(v); 4 + x as u32 }
            0x39 => { let (a, x) = self.addr_absy(bus); let v = bus.cpu_read(a); self.and(v); 4 + x as u32 }
            0x21 => { let a = self.addr_izx(bus); let v = bus.cpu_read(a); self.and(v); 6 }
            0x31 => { let (a, x) = self.addr_izy(bus); let v = bus.cpu_read(a); self.and(v); 5 + x as u32 }

            0x09 => { let v = self.read_pc(bus); self.ora(v); 2 }
            0x05 => { let a = self.addr_zp(bus); let v = bus.cpu_read(a); self.ora(v); 3 }
            0x15 => { let a = self.addr_zpx(bus); let v = bus.cpu_read(a); self.ora(v); 4 }
            0x0D => { let a = self.addr_abs(bus); let v = bus.cpu_read(a); self.ora(v); 4 }
            0x1D => { let (a, x) = self.addr_absx(bus); let v = bus.cpu_read(a); self.ora(v); 4 + x as u32 }
            0x19 => { let (a, x) = self.addr_absy(bus); let v = bus.cpu_read(a); self.ora(v); 4 + x as u32 }
            0x01 => { let a = self.addr_izx(bus); let v = bus.cpu_read(a); self.ora(v); 6 }
            0x11 => { let (a, x) = self.addr_izy(bus); let v = bus.cpu_read(a); self.ora(v); 5 + x as u32 }

            0x49 => { let v = self.read_pc(bus); self.eor(v); 2 }
            0x45 => { let a = self.addr_zp(bus); let v = bus.cpu_read(a); self.eor(v); 3 }
            0x55 => { let a = self.addr_zpx(bus); let v = bus.cpu_read(a); self.eor(v); 4 }
            0x4D => { let a = self.addr_abs(bus); let v = bus.cpu_read(a); self.eor(v); 4 }
            0x5D => { let (a, x) = self.addr_absx(bus); let v = bus.cpu_read(a); self.eor(v); 4 + x as u32 }
            0x59 => { let (a, x) = self.addr_absy(bus); let v = bus.cpu_read(a); self.eor(v); 4 + x as u32 }
            0x41 => { let a = self.addr_izx(bus); let v = bus.cpu_read(a); self.eor(v); 6 }
            0x51 => { let (a, x) = self.addr_izy(bus); let v = bus.cpu_read(a); self.eor(v); 5 + x as u32 }

            0x24 => { let a = self.addr_zp(bus); let v = bus.cpu_read(a); self.bit(v); 3 } // BIT zp
            0x2C => { let a = self.addr_abs(bus); let v = bus.cpu_read(a); self.bit(v); 4 } // BIT abs

            // ================= ADC / SBC =================
            0x69 => { let v = self.read_pc(bus); self.adc(v); 2 }
            0x65 => { let a = self.addr_zp(bus); let v = bus.cpu_read(a); self.adc(v); 3 }
            0x75 => { let a = self.addr_zpx(bus); let v = bus.cpu_read(a); self.adc(v); 4 }
            0x6D => { let a = self.addr_abs(bus); let v = bus.cpu_read(a); self.adc(v); 4 }
            0x7D => { let (a, x) = self.addr_absx(bus); let v = bus.cpu_read(a); self.adc(v); 4 + x as u32 }
            0x79 => { let (a, x) = self.addr_absy(bus); let v = bus.cpu_read(a); self.adc(v); 4 + x as u32 }
            0x61 => { let a = self.addr_izx(bus); let v = bus.cpu_read(a); self.adc(v); 6 }
            0x71 => { let (a, x) = self.addr_izy(bus); let v = bus.cpu_read(a); self.adc(v); 5 + x as u32 }

            0xE9 => { let v = self.read_pc(bus); self.sbc(v); 2 }
            0xE5 => { let a = self.addr_zp(bus); let v = bus.cpu_read(a); self.sbc(v); 3 }
            0xF5 => { let a = self.addr_zpx(bus); let v = bus.cpu_read(a); self.sbc(v); 4 }
            0xED => { let a = self.addr_abs(bus); let v = bus.cpu_read(a); self.sbc(v); 4 }
            0xFD => { let (a, x) = self.addr_absx(bus); let v = bus.cpu_read(a); self.sbc(v); 4 + x as u32 }
            0xF9 => { let (a, x) = self.addr_absy(bus); let v = bus.cpu_read(a); self.sbc(v); 4 + x as u32 }
            0xE1 => { let a = self.addr_izx(bus); let v = bus.cpu_read(a); self.sbc(v); 6 }
            0xF1 => { let (a, x) = self.addr_izy(bus); let v = bus.cpu_read(a); self.sbc(v); 5 + x as u32 }

            // ================= CMP / CPX / CPY =================
            0xC9 => { let v = self.read_pc(bus); self.cmp(self.a, v); 2 }
            0xC5 => { let a = self.addr_zp(bus); let v = bus.cpu_read(a); self.cmp(self.a, v); 3 }
            0xD5 => { let a = self.addr_zpx(bus); let v = bus.cpu_read(a); self.cmp(self.a, v); 4 }
            0xCD => { let a = self.addr_abs(bus); let v = bus.cpu_read(a); self.cmp(self.a, v); 4 }
            0xDD => { let (a, x) = self.addr_absx(bus); let v = bus.cpu_read(a); self.cmp(self.a, v); 4 + x as u32 }
            0xD9 => { let (a, x) = self.addr_absy(bus); let v = bus.cpu_read(a); self.cmp(self.a, v); 4 + x as u32 }
            0xC1 => { let a = self.addr_izx(bus); let v = bus.cpu_read(a); self.cmp(self.a, v); 6 }
            0xD1 => { let (a, x) = self.addr_izy(bus); let v = bus.cpu_read(a); self.cmp(self.a, v); 5 + x as u32 }

            0xE0 => { let v = self.read_pc(bus); self.cmp(self.x, v); 2 }
            0xE4 => { let a = self.addr_zp(bus); let v = bus.cpu_read(a); self.cmp(self.x, v); 3 }
            0xEC => { let a = self.addr_abs(bus); let v = bus.cpu_read(a); self.cmp(self.x, v); 4 }
            0xC0 => { let v = self.read_pc(bus); self.cmp(self.y, v); 2 }
            0xC4 => { let a = self.addr_zp(bus); let v = bus.cpu_read(a); self.cmp(self.y, v); 3 }
            0xCC => { let a = self.addr_abs(bus); let v = bus.cpu_read(a); self.cmp(self.y, v); 4 }

            // ================= INC / DEC =================
            0xE6 => { let a = self.addr_zp(bus); let v = bus.cpu_read(a).wrapping_add(1); bus.cpu_write(a, v); self.set_nz(v); 5 }
            0xF6 => { let a = self.addr_zpx(bus); let v = bus.cpu_read(a).wrapping_add(1); bus.cpu_write(a, v); self.set_nz(v); 6 }
            0xEE => { let a = self.addr_abs(bus); let v = bus.cpu_read(a).wrapping_add(1); bus.cpu_write(a, v); self.set_nz(v); 6 }
            0xFE => { let a = self.addr_absx(bus).0; let v = bus.cpu_read(a).wrapping_add(1); bus.cpu_write(a, v); self.set_nz(v); 7 }
            0xC6 => { let a = self.addr_zp(bus); let v = bus.cpu_read(a).wrapping_sub(1); bus.cpu_write(a, v); self.set_nz(v); 5 }
            0xD6 => { let a = self.addr_zpx(bus); let v = bus.cpu_read(a).wrapping_sub(1); bus.cpu_write(a, v); self.set_nz(v); 6 }
            0xCE => { let a = self.addr_abs(bus); let v = bus.cpu_read(a).wrapping_sub(1); bus.cpu_write(a, v); self.set_nz(v); 6 }
            0xDE => { let a = self.addr_absx(bus).0; let v = bus.cpu_read(a).wrapping_sub(1); bus.cpu_write(a, v); self.set_nz(v); 7 }
            0xE8 => { self.x = self.x.wrapping_add(1); self.set_nz(self.x); 2 } // INX
            0xC8 => { self.y = self.y.wrapping_add(1); self.set_nz(self.y); 2 } // INY
            0xCA => { self.x = self.x.wrapping_sub(1); self.set_nz(self.x); 2 } // DEX
            0x88 => { self.y = self.y.wrapping_sub(1); self.set_nz(self.y); 2 } // DEY

            // ================= 移位 =================
            0x0A => { let v = self.a; self.a = self.asl(v); 2 }
            0x06 => { let a = self.addr_zp(bus); let v = bus.cpu_read(a); let r = self.asl(v); bus.cpu_write(a, r); 5 }
            0x16 => { let a = self.addr_zpx(bus); let v = bus.cpu_read(a); let r = self.asl(v); bus.cpu_write(a, r); 6 }
            0x0E => { let a = self.addr_abs(bus); let v = bus.cpu_read(a); let r = self.asl(v); bus.cpu_write(a, r); 6 }
            0x1E => { let a = self.addr_absx(bus).0; let v = bus.cpu_read(a); let r = self.asl(v); bus.cpu_write(a, r); 7 }

            0x4A => { let v = self.a; self.a = self.lsr(v); 2 }
            0x46 => { let a = self.addr_zp(bus); let v = bus.cpu_read(a); let r = self.lsr(v); bus.cpu_write(a, r); 5 }
            0x56 => { let a = self.addr_zpx(bus); let v = bus.cpu_read(a); let r = self.lsr(v); bus.cpu_write(a, r); 6 }
            0x4E => { let a = self.addr_abs(bus); let v = bus.cpu_read(a); let r = self.lsr(v); bus.cpu_write(a, r); 6 }
            0x5E => { let a = self.addr_absx(bus).0; let v = bus.cpu_read(a); let r = self.lsr(v); bus.cpu_write(a, r); 7 }

            0x2A => { let v = self.a; self.a = self.rol(v); 2 }
            0x26 => { let a = self.addr_zp(bus); let v = bus.cpu_read(a); let r = self.rol(v); bus.cpu_write(a, r); 5 }
            0x36 => { let a = self.addr_zpx(bus); let v = bus.cpu_read(a); let r = self.rol(v); bus.cpu_write(a, r); 6 }
            0x2E => { let a = self.addr_abs(bus); let v = bus.cpu_read(a); let r = self.rol(v); bus.cpu_write(a, r); 6 }
            0x3E => { let a = self.addr_absx(bus).0; let v = bus.cpu_read(a); let r = self.rol(v); bus.cpu_write(a, r); 7 }

            0x6A => { let v = self.a; self.a = self.ror(v); 2 }
            0x66 => { let a = self.addr_zp(bus); let v = bus.cpu_read(a); let r = self.ror(v); bus.cpu_write(a, r); 5 }
            0x76 => { let a = self.addr_zpx(bus); let v = bus.cpu_read(a); let r = self.ror(v); bus.cpu_write(a, r); 6 }
            0x6E => { let a = self.addr_abs(bus); let v = bus.cpu_read(a); let r = self.ror(v); bus.cpu_write(a, r); 6 }
            0x7E => { let a = self.addr_absx(bus).0; let v = bus.cpu_read(a); let r = self.ror(v); bus.cpu_write(a, r); 7 }

            // ================= 跳转 / 子程序 =================
            0x4C => { self.pc = self.addr_abs(bus); 3 } // JMP abs
            0x6C => {
                // JMP (ind) —— 6502 的页内回绕 bug
                let ptr = self.addr_abs(bus);
                let lo = bus.cpu_read(ptr) as u16;
                let hi_addr = (ptr & 0xFF00) | ((ptr.wrapping_add(1)) & 0x00FF);
                let hi = bus.cpu_read(hi_addr) as u16;
                self.pc = lo | (hi << 8);
                5
            }
            0x20 => {
                // JSR
                let lo = self.read_pc(bus) as u16;
                self.idle(bus);
                self.push16(bus, self.pc);
                let hi = bus.cpu_read(self.pc) as u16;
                self.pc = lo | (hi << 8);
                6
            }
            0x60 => {
                // RTS
                self.idle(bus);
                self.idle(bus);
                let v = self.pop16(bus);
                self.pc = v.wrapping_add(1);
                self.idle(bus);
                6
            }
            0x40 => {
                // RTI
                self.idle(bus);
                self.idle(bus);
                self.p = (self.pop(bus) & !FLAG_B) | FLAG_U;
                self.pc = self.pop16(bus);
                6
            }
            0x00 => {
                // BRK
                self.idle(bus);
                self.push16(bus, self.pc.wrapping_add(1));
                let p = self.p | FLAG_B | FLAG_U;
                self.push(bus, p);
                self.p |= FLAG_I;
                self.pc = self.read16(bus, 0xFFFE);
                7
            }

            // ================= 分支 =================
            0x10 => self.branch(bus, self.p & FLAG_N == 0), // BPL
            0x30 => self.branch(bus, self.p & FLAG_N != 0), // BMI
            0x50 => self.branch(bus, self.p & FLAG_V == 0), // BVC
            0x70 => self.branch(bus, self.p & FLAG_V != 0), // BVS
            0x90 => self.branch(bus, self.p & FLAG_C == 0), // BCC
            0xB0 => self.branch(bus, self.p & FLAG_C != 0), // BCS
            0xD0 => self.branch(bus, self.p & FLAG_Z == 0), // BNE
            0xF0 => self.branch(bus, self.p & FLAG_Z != 0), // BEQ

            // ================= 标志位 =================
            0x18 => { self.p &= !FLAG_C; 2 } // CLC
            0x38 => { self.p |= FLAG_C; 2 } // SEC
            0x58 => { self.p &= !FLAG_I; 2 } // CLI
            0x78 => { self.p |= FLAG_I; 2 } // SEI
            0xB8 => { self.p &= !FLAG_V; 2 } // CLV
            0xD8 => { self.p &= !FLAG_D; 2 } // CLD
            0xF8 => { self.p |= FLAG_D; 2 } // SED

            // ================= NOP =================
            0xEA => 2,
            0x1A | 0x3A | 0x5A | 0x7A | 0xDA | 0xFA => 2,
            0x80 | 0x82 | 0x89 | 0xC2 | 0xE2 => { self.read_pc(bus); 2 }
            0x04 | 0x44 | 0x64 => { self.addr_zp(bus); 3 }
            0x14 | 0x34 | 0x54 | 0x74 | 0xD4 | 0xF4 => { let _ = self.addr_zpx(bus); 4 }
            0x0C => { self.addr_abs(bus); 4 }
            0x1C | 0x3C | 0x5C | 0x7C | 0xDC | 0xFC => { let (_, x) = self.addr_absx(bus); 4 + x as u32 }

            // ================= 非官方指令 =================
            _ => self.exec_unofficial(op, bus),
        }
    }

    #[inline]
    fn bit(&mut self, v: u8) {
        self.set_flag(FLAG_Z, (self.a & v) == 0);
        self.set_flag(FLAG_N, v & 0x80 != 0);
        self.set_flag(FLAG_V, v & 0x40 != 0);
    }

    fn exec_unofficial<B: Bus>(&mut self, op: u8, bus: &mut B) -> u32 {
        use FLAG_C;
        // 解构非官方指令：aaa bbb cc
        let aaa = op >> 5;
        let bbb = (op >> 2) & 7;
        let cc = op & 3;
        match op {
            // ---- LAX ----
            0xA3 => { let a = self.addr_izx(bus); let v = bus.cpu_read(a); self.a = v; self.x = v; self.set_nz(v); 6 }
            0xA7 => { let a = self.addr_zp(bus); let v = bus.cpu_read(a); self.a = v; self.x = v; self.set_nz(v); 3 }
            0xB7 => { let a = self.addr_zpy(bus); let v = bus.cpu_read(a); self.a = v; self.x = v; self.set_nz(v); 4 }
            0xAF => { let a = self.addr_abs(bus); let v = bus.cpu_read(a); self.a = v; self.x = v; self.set_nz(v); 4 }
            0xBF => { let (a, x) = self.addr_absy(bus); let v = bus.cpu_read(a); self.a = v; self.x = v; self.set_nz(v); 4 + x as u32 }
            0xB3 => { let (a, x) = self.addr_izy(bus); let v = bus.cpu_read(a); self.a = v; self.x = v; self.set_nz(v); 5 + x as u32 }
            0xAB => { let v = self.read_pc(bus); self.a = v; self.x = v; self.set_nz(v); 2 } // LAX # (不稳定)
            // ---- SAX ----
            0x83 => { let a = self.addr_izx(bus); bus.cpu_write(a, self.a & self.x); 6 }
            0x87 => { let a = self.addr_zp(bus); bus.cpu_write(a, self.a & self.x); 3 }
            0x97 => { let a = self.addr_zpy(bus); bus.cpu_write(a, self.a & self.x); 4 }
            0x8F => { let a = self.addr_abs(bus); bus.cpu_write(a, self.a & self.x); 4 }
            // ---- DCP ----
            0xC3 => { let a = self.addr_izx(bus); self.dcp(bus, a); 8 }
            0xC7 => { let a = self.addr_zp(bus); self.dcp(bus, a); 5 }
            0xD7 => { let a = self.addr_zpx(bus); self.dcp(bus, a); 6 }
            0xCF => { let a = self.addr_abs(bus); self.dcp(bus, a); 6 }
            0xDF => { let a = self.addr_absx(bus).0; self.dcp(bus, a); 7 }
            0xDB => { let a = self.addr_absy(bus).0; self.dcp(bus, a); 7 }
            0xD3 => { let a = self.addr_izy(bus).0; self.dcp(bus, a); 8 }
            // ---- ISC / ISB ----
            0xE3 => { let a = self.addr_izx(bus); self.isc(bus, a); 8 }
            0xE7 => { let a = self.addr_zp(bus); self.isc(bus, a); 5 }
            0xF7 => { let a = self.addr_zpx(bus); self.isc(bus, a); 6 }
            0xEF => { let a = self.addr_abs(bus); self.isc(bus, a); 6 }
            0xFF => { let a = self.addr_absx(bus).0; self.isc(bus, a); 7 }
            0xFB => { let a = self.addr_absy(bus).0; self.isc(bus, a); 7 }
            0xF3 => { let a = self.addr_izy(bus).0; self.isc(bus, a); 8 }
            // ---- SLO ----
            0x03 => { let a = self.addr_izx(bus); self.slo(bus, a); 8 }
            0x07 => { let a = self.addr_zp(bus); self.slo(bus, a); 5 }
            0x17 => { let a = self.addr_zpx(bus); self.slo(bus, a); 6 }
            0x0F => { let a = self.addr_abs(bus); self.slo(bus, a); 6 }
            0x1F => { let a = self.addr_absx(bus).0; self.slo(bus, a); 7 }
            0x1B => { let a = self.addr_absy(bus).0; self.slo(bus, a); 7 }
            0x13 => { let a = self.addr_izy(bus).0; self.slo(bus, a); 8 }
            // ---- RLA ----
            0x23 => { let a = self.addr_izx(bus); self.rla(bus, a); 8 }
            0x27 => { let a = self.addr_zp(bus); self.rla(bus, a); 5 }
            0x37 => { let a = self.addr_zpx(bus); self.rla(bus, a); 6 }
            0x2F => { let a = self.addr_abs(bus); self.rla(bus, a); 6 }
            0x3F => { let a = self.addr_absx(bus).0; self.rla(bus, a); 7 }
            0x3B => { let a = self.addr_absy(bus).0; self.rla(bus, a); 7 }
            0x33 => { let a = self.addr_izy(bus).0; self.rla(bus, a); 8 }
            // ---- SRE ----
            0x43 => { let a = self.addr_izx(bus); self.sre(bus, a); 8 }
            0x47 => { let a = self.addr_zp(bus); self.sre(bus, a); 5 }
            0x57 => { let a = self.addr_zpx(bus); self.sre(bus, a); 6 }
            0x4F => { let a = self.addr_abs(bus); self.sre(bus, a); 6 }
            0x5F => { let a = self.addr_absx(bus).0; self.sre(bus, a); 7 }
            0x5B => { let a = self.addr_absy(bus).0; self.sre(bus, a); 7 }
            0x53 => { let a = self.addr_izy(bus).0; self.sre(bus, a); 8 }
            // ---- RRA ----
            0x63 => { let a = self.addr_izx(bus); self.rra(bus, a); 8 }
            0x67 => { let a = self.addr_zp(bus); self.rra(bus, a); 5 }
            0x77 => { let a = self.addr_zpx(bus); self.rra(bus, a); 6 }
            0x6F => { let a = self.addr_abs(bus); self.rra(bus, a); 6 }
            0x7F => { let a = self.addr_absx(bus).0; self.rra(bus, a); 7 }
            0x7B => { let a = self.addr_absy(bus).0; self.rra(bus, a); 7 }
            0x73 => { let a = self.addr_izy(bus).0; self.rra(bus, a); 8 }
            // ---- 立即数运算 ----
            0x0B | 0x2B => {
                // ANC
                let v = self.read_pc(bus);
                self.a &= v;
                self.set_nz(self.a);
                self.set_flag(FLAG_C, self.a & 0x80 != 0);
                2
            }
            0x4B => {
                // ALR
                let v = self.read_pc(bus);
                self.a &= v;
                let a = self.a;
                self.a = self.lsr(a);
                2
            }
            0x6B => {
                // ARR
                let v = self.read_pc(bus);
                self.a &= v;
                let a = self.a;
                let r = self.ror(a);
                self.a = r;
                self.set_flag(FLAG_C, r & 0x40 != 0);
                self.set_flag(FLAG_V, ((r >> 6) ^ (r >> 5)) & 1 != 0);
                2
            }
            0xCB => {
                // AXS / SBX
                let v = self.read_pc(bus);
                let ax = self.a & self.x;
                self.set_flag(FLAG_C, ax >= v);
                let r = ax.wrapping_sub(v);
                self.x = r;
                self.set_nz(r);
                2
            }
            0xEB => {
                // SBC # (非官方副本)
                let v = self.read_pc(bus);
                self.sbc(v);
                2
            }
            // ---- 其他不稳定指令，按长度消耗周期 ----
            0x93 | 0x9F => { let a = self.addr_izy(bus).0; bus.cpu_write(a, self.a & self.x); 6 } // AHX
            0x9C => { let a = self.addr_absx(bus).0; bus.cpu_write(a, self.y & (((a >> 8) as u8).wrapping_add(1))); 5 } // SHY
            0x9E => { let a = self.addr_absy(bus).0; bus.cpu_write(a, self.x & (((a >> 8) as u8).wrapping_add(1))); 5 } // SHX
            0x9B => { let a = self.addr_absy(bus).0; self.sp = self.a & self.x; bus.cpu_write(a, self.sp & (((a >> 8) as u8).wrapping_add(1))); 5 } // TAS
            0xBB => { let (a, x) = self.addr_absy(bus); let v = bus.cpu_read(a) & self.sp; self.a = v; self.x = v; self.sp = v; self.set_nz(v); 4 + x as u32 } // LAS
            0x8B => { let v = self.read_pc(bus); self.a &= v & self.x; self.set_nz(self.a); 2 } // ANE (近似)
            _ => {
                // 剩余未定义 opcode：当作 NOP（根据 cc 字段推断操作数长度）
                match cc {
                    1 => { let _ = self.addr_izx(bus); let _ = aaa; 6 }
                    2 => { let v = self.read_pc(bus); let _ = (aaa, bbb, v); 2 }
                    3 => { let _ = self.addr_izy(bus); 8 }
                    _ => 2,
                }
            }
        }
    }

    #[inline]
    fn dcp<B: Bus>(&mut self, bus: &mut B, a: u16) {
        let v = bus.cpu_read(a).wrapping_sub(1);
        bus.cpu_write(a, v);
        self.cmp(self.a, v);
    }
    #[inline]
    fn isc<B: Bus>(&mut self, bus: &mut B, a: u16) {
        let v = bus.cpu_read(a).wrapping_add(1);
        bus.cpu_write(a, v);
        self.sbc(v);
    }
    #[inline]
    fn slo<B: Bus>(&mut self, bus: &mut B, a: u16) {
        let v = bus.cpu_read(a);
        let r = self.asl(v);
        bus.cpu_write(a, r);
        self.ora(r);
    }
    #[inline]
    fn rla<B: Bus>(&mut self, bus: &mut B, a: u16) {
        let v = bus.cpu_read(a);
        let r = self.rol(v);
        bus.cpu_write(a, r);
        self.and(r);
    }
    #[inline]
    fn sre<B: Bus>(&mut self, bus: &mut B, a: u16) {
        let v = bus.cpu_read(a);
        let r = self.lsr(v);
        bus.cpu_write(a, r);
        self.eor(r);
    }
    #[inline]
    fn rra<B: Bus>(&mut self, bus: &mut B, a: u16) {
        let v = bus.cpu_read(a);
        let r = self.ror(v);
        bus.cpu_write(a, r);
        self.adc(r);
    }
}