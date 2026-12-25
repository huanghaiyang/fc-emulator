//! 6502 (Ricoh 2A03) CPU 核心 —— 周期级总线访问模型。
//!
//! 每个时钟周期恰好发生一次总线读或写（包括哑读、RMW 的两次写入等），
//! PPU/APU 的推进由 `Bus` 实现在每次访问时完成。中断在每条指令的
//! 倒数第二周期采样（CLI/SEI/PLP 延迟、RTI 立即生效、分支延迟均由
//! 该规则自然产生）。

pub const FLAG_C: u8 = 0x01;
pub const FLAG_Z: u8 = 0x02;
pub const FLAG_I: u8 = 0x04;
pub const FLAG_D: u8 = 0x08;
pub const FLAG_B: u8 = 0x10;
pub const FLAG_U: u8 = 0x20;
pub const FLAG_V: u8 = 0x40;
pub const FLAG_N: u8 = 0x80;

pub trait Bus {
    /// 一个 CPU 读周期：推进 1 个 CPU 周期（PPU/APU）并返回读取值
    fn cpu_read(&mut self, addr: u16) -> u8;
    /// 一个 CPU 写周期：推进 1 个 CPU 周期（PPU/APU）并写入
    fn cpu_write(&mut self, addr: u16, val: u8);
    /// 当前 IRQ 电平（APU 帧 IRQ / DMC IRQ / Mapper IRQ）
    fn irq_level(&self) -> bool;
    /// 取走并清除尚未被轮询的 NMI 上升沿
    fn take_nmi_edge(&mut self) -> bool;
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
    /// 已轮询到、等待下一条指令前响应的 NMI
    pub nmi_pending: bool,
    /// 已轮询到、等待下一条指令前响应的 IRQ
    pub irq_pending: bool,
    /// 调试/状态：最近一次轮询时的 IRQ 线电平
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

/// 绝对索引寻址结果：`wrong` 为页跨越时先发生的哑读地址（未跨页时等于 eff）
#[derive(Clone, Copy)]
struct IdxEa {
    eff: u16,
    wrong: u16,
    crossed: bool,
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
            irq_pending: false,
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
        self.irq_pending = false;
        self.irq_line = false;
        self.cycles = 0;
        // 复位序列共 7 个周期：2 次哑读 + 3 次栈哑读 + 读向量 2 次
        let _ = self.rd(bus, self.pc);
        let _ = self.rd(bus, self.pc);
        let _ = self.rd(bus, 0x0100 | self.sp as u16);
        self.sp = self.sp.wrapping_sub(1);
        let _ = self.rd(bus, 0x0100 | self.sp as u16);
        self.sp = self.sp.wrapping_sub(1);
        let _ = self.rd(bus, 0x0100 | self.sp as u16);
        self.sp = self.sp.wrapping_sub(1);
        let lo = self.rd(bus, 0xFFFC) as u16;
        let hi = self.rd(bus, 0xFFFD) as u16;
        self.pc = lo | (hi << 8);
        // 复位后等待 7 个周期才取指（cycles 已计 7）
    }

    // ---------- 基本总线操作（各占 1 个周期） ----------
    #[inline]
    fn rd<B: Bus>(&mut self, bus: &mut B, addr: u16) -> u8 {
        self.cycles += 1;
        bus.cpu_read(addr)
    }

    #[inline]
    fn wr<B: Bus>(&mut self, bus: &mut B, addr: u16, val: u8) {
        self.cycles += 1;
        bus.cpu_write(addr, val);
    }

    #[inline]
    fn fetch<B: Bus>(&mut self, bus: &mut B) -> u8 {
        let v = self.rd(bus, self.pc);
        self.pc = self.pc.wrapping_add(1);
        v
    }

    /// 在轮询点采样中断线：IRQ 为电平采样（按当前 I 标志即时判定、可被后续轮询覆盖），
    /// NMI 为边沿锁存（置位后保持到被响应为止）。
    #[inline]
    fn poll<B: Bus>(&mut self, bus: &mut B) {
        if bus.take_nmi_edge() {
            self.nmi_pending = true;
        }
        let irq = bus.irq_level();
        self.irq_line = irq;
        self.irq_pending = irq && (self.p & FLAG_I) == 0;
    }

    // ---------- 寻址辅助（只消耗周期与哑读，不做最终访问） ----------
    #[inline]
    fn zp_ea<B: Bus>(&mut self, bus: &mut B) -> u16 {
        self.fetch(bus) as u16
    }

    /// zp,X / zp,Y：第 3 周期对未加索引的零页基址做哑读
    #[inline]
    fn zp_idx_ea<B: Bus>(&mut self, bus: &mut B, idx: u8) -> u16 {
        let b = self.fetch(bus);
        let _ = self.rd(bus, b as u16);
        b.wrapping_add(idx) as u16
    }

    #[inline]
    fn abs_ea<B: Bus>(&mut self, bus: &mut B) -> u16 {
        let lo = self.fetch(bus) as u16;
        let hi = self.fetch(bus) as u16;
        lo | (hi << 8)
    }

    /// abs,X / abs,Y 的 lo/hi 读取；`wrong` 为页内回绕地址（哑读由调用方执行）
    #[inline]
    fn abs_idx_prep<B: Bus>(&mut self, bus: &mut B, idx: u8) -> IdxEa {
        let base = self.abs_ea(bus);
        let eff = base.wrapping_add(idx as u16);
        let wrong = (base & 0xFF00) | (eff & 0x00FF);
        IdxEa {
            eff,
            wrong,
            crossed: (base & 0xFF00) != (eff & 0xFF00),
        }
    }

    /// (zp,X)：第 3 周期对零页指针基址哑读，再读 lo/hi
    #[inline]
    fn izx_ea<B: Bus>(&mut self, bus: &mut B) -> u16 {
        let ptr = self.fetch(bus);
        let _ = self.rd(bus, ptr as u16);
        let p = ptr.wrapping_add(self.x);
        let lo = self.rd(bus, p as u16) as u16;
        let hi = self.rd(bus, p.wrapping_add(1) as u16) as u16;
        lo | (hi << 8)
    }

    /// (zp),Y：读指针 lo/hi，准备有效地址与错误地址
    #[inline]
    fn izy_prep<B: Bus>(&mut self, bus: &mut B) -> IdxEa {
        let ptr = self.fetch(bus);
        let lo = self.rd(bus, ptr as u16) as u16;
        let hi = self.rd(bus, ptr.wrapping_add(1) as u16) as u16;
        let base = lo | (hi << 8);
        let eff = base.wrapping_add(self.y as u16);
        let wrong = (base & 0xFF00) | (eff & 0x00FF);
        IdxEa {
            eff,
            wrong,
            crossed: (base & 0xFF00) != (eff & 0xFF00),
        }
    }

    // ---------- 读类最终周期辅助（含轮询） ----------
    #[inline]
    fn imm<B: Bus>(&mut self, bus: &mut B) -> u8 {
        self.poll(bus);
        self.fetch(bus)
    }
    #[inline]
    fn read_zp<B: Bus>(&mut self, bus: &mut B) -> u8 {
        let a = self.zp_ea(bus);
        self.poll(bus);
        self.rd(bus, a)
    }
    #[inline]
    fn read_zpx<B: Bus>(&mut self, bus: &mut B) -> u8 {
        let a = self.zp_idx_ea(bus, self.x);
        self.poll(bus);
        self.rd(bus, a)
    }
    #[inline]
    fn read_zpy<B: Bus>(&mut self, bus: &mut B) -> u8 {
        let a = self.zp_idx_ea(bus, self.y);
        self.poll(bus);
        self.rd(bus, a)
    }
    #[inline]
    fn read_abs<B: Bus>(&mut self, bus: &mut B) -> u8 {
        let a = self.abs_ea(bus);
        self.poll(bus);
        self.rd(bus, a)
    }
    #[inline]
    fn read_absx<B: Bus>(&mut self, bus: &mut B) -> u8 {
        let e = self.abs_idx_prep(bus, self.x);
        if e.crossed {
            let _ = self.rd(bus, e.wrong);
            self.poll(bus);
            self.rd(bus, e.eff)
        } else {
            self.poll(bus);
            self.rd(bus, e.eff)
        }
    }
    #[inline]
    fn read_absy<B: Bus>(&mut self, bus: &mut B) -> u8 {
        let e = self.abs_idx_prep(bus, self.y);
        if e.crossed {
            let _ = self.rd(bus, e.wrong);
            self.poll(bus);
            self.rd(bus, e.eff)
        } else {
            self.poll(bus);
            self.rd(bus, e.eff)
        }
    }
    #[inline]
    fn read_izx<B: Bus>(&mut self, bus: &mut B) -> u8 {
        let a = self.izx_ea(bus);
        self.poll(bus);
        self.rd(bus, a)
    }
    #[inline]
    fn read_izy<B: Bus>(&mut self, bus: &mut B) -> u8 {
        let e = self.izy_prep(bus);
        if e.crossed {
            let _ = self.rd(bus, e.wrong);
            self.poll(bus);
            self.rd(bus, e.eff)
        } else {
            self.poll(bus);
            self.rd(bus, e.eff)
        }
    }

    // ---------- 写类辅助 ----------
    #[inline]
    fn write_zp<B: Bus>(&mut self, bus: &mut B, val: u8) {
        let a = self.zp_ea(bus);
        self.poll(bus);
        self.wr(bus, a, val);
    }
    #[inline]
    fn write_zpx<B: Bus>(&mut self, bus: &mut B, val: u8) {
        let a = self.zp_idx_ea(bus, self.x);
        self.poll(bus);
        self.wr(bus, a, val);
    }
    #[inline]
    fn write_zpy<B: Bus>(&mut self, bus: &mut B, val: u8) {
        let a = self.zp_idx_ea(bus, self.y);
        self.poll(bus);
        self.wr(bus, a, val);
    }
    #[inline]
    fn write_abs<B: Bus>(&mut self, bus: &mut B, val: u8) {
        let a = self.abs_ea(bus);
        self.poll(bus);
        self.wr(bus, a, val);
    }
    #[inline]
    fn write_absx<B: Bus>(&mut self, bus: &mut B, val: u8) {
        let e = self.abs_idx_prep(bus, self.x);
        let _ = self.rd(bus, e.wrong);
        self.poll(bus);
        self.wr(bus, e.eff, val);
    }
    #[inline]
    fn write_absy<B: Bus>(&mut self, bus: &mut B, val: u8) {
        let e = self.abs_idx_prep(bus, self.y);
        let _ = self.rd(bus, e.wrong);
        self.poll(bus);
        self.wr(bus, e.eff, val);
    }
    #[inline]
    fn write_izx<B: Bus>(&mut self, bus: &mut B, val: u8) {
        let a = self.izx_ea(bus);
        self.poll(bus);
        self.wr(bus, a, val);
    }
    #[inline]
    fn write_izy<B: Bus>(&mut self, bus: &mut B, val: u8) {
        let e = self.izy_prep(bus);
        let _ = self.rd(bus, e.wrong);
        self.poll(bus);
        self.wr(bus, e.eff, val);
    }

    // ---------- RMW ----------
    #[inline]
    fn rmw_here<B: Bus>(&mut self, bus: &mut B, addr: u16, op: u8) {
        let old = self.rd(bus, addr);
        let new = self.rmw_apply(op, old);
        self.wr(bus, addr, old); // 哑写原值
        self.poll(bus);
        self.wr(bus, addr, new);
    }
    #[inline]
    fn rmw_zp<B: Bus>(&mut self, bus: &mut B, op: u8) {
        let a = self.zp_ea(bus);
        self.rmw_here(bus, a, op);
    }
    #[inline]
    fn rmw_zpx<B: Bus>(&mut self, bus: &mut B, op: u8) {
        let a = self.zp_idx_ea(bus, self.x);
        self.rmw_here(bus, a, op);
    }
    #[inline]
    fn rmw_abs<B: Bus>(&mut self, bus: &mut B, op: u8) {
        let a = self.abs_ea(bus);
        self.rmw_here(bus, a, op);
    }
    #[inline]
    fn rmw_absx<B: Bus>(&mut self, bus: &mut B, op: u8) {
        let e = self.abs_idx_prep(bus, self.x);
        let _ = self.rd(bus, e.wrong);
        self.rmw_here(bus, e.eff, op);
    }
    #[inline]
    fn rmw_absy<B: Bus>(&mut self, bus: &mut B, op: u8) {
        let e = self.abs_idx_prep(bus, self.y);
        let _ = self.rd(bus, e.wrong);
        self.rmw_here(bus, e.eff, op);
    }
    #[inline]
    fn rmw_izx<B: Bus>(&mut self, bus: &mut B, op: u8) {
        let a = self.izx_ea(bus);
        self.rmw_here(bus, a, op);
    }
    #[inline]
    fn rmw_izy<B: Bus>(&mut self, bus: &mut B, op: u8) {
        let e = self.izy_prep(bus);
        let _ = self.rd(bus, e.wrong);
        self.rmw_here(bus, e.eff, op);
    }

    /// RMW 系列指令：给定 opcode 与原值，计算新值并更新标志/寄存器
    fn rmw_apply(&mut self, op: u8, v: u8) -> u8 {
        match op {
            // ASL / LSR / ROL / ROR
            0x06 | 0x16 | 0x0E | 0x1E => self.asl(v),
            0x26 | 0x36 | 0x2E | 0x3E => self.rol(v),
            0x46 | 0x56 | 0x4E | 0x5E => self.lsr(v),
            0x66 | 0x76 | 0x6E | 0x7E => self.ror(v),
            // INC / DEC
            0xE6 | 0xF6 | 0xEE | 0xFE => {
                let r = v.wrapping_add(1);
                self.set_nz(r);
                r
            }
            0xC6 | 0xD6 | 0xCE | 0xDE => {
                let r = v.wrapping_sub(1);
                self.set_nz(r);
                r
            }
            // SLO
            0x03 | 0x07 | 0x17 | 0x0F | 0x1F | 0x1B | 0x13 => {
                let r = self.asl(v);
                self.ora(r);
                r
            }
            // RLA
            0x23 | 0x27 | 0x37 | 0x2F | 0x3F | 0x3B | 0x33 => {
                let r = self.rol(v);
                self.and(r);
                r
            }
            // SRE
            0x43 | 0x47 | 0x57 | 0x4F | 0x5F | 0x5B | 0x53 => {
                let r = self.lsr(v);
                self.eor(r);
                r
            }
            // RRA
            0x63 | 0x67 | 0x77 | 0x6F | 0x7F | 0x7B | 0x73 => {
                let r = self.ror(v);
                self.adc(r);
                r
            }
            // DCP
            0xC3 | 0xC7 | 0xD7 | 0xCF | 0xDF | 0xDB | 0xD3 => {
                let r = v.wrapping_sub(1);
                self.cmp(self.a, r);
                r
            }
            // ISC / ISB
            0xE3 | 0xE7 | 0xF7 | 0xEF | 0xFF | 0xFB | 0xF3 => {
                let r = v.wrapping_add(1);
                self.sbc(r);
                r
            }
            _ => v,
        }
    }

    // ---------- 分支 ----------
    // 中断轮询点：
    //  - 不跳转（2 周期）：第 1 周期（操作码取指）末轮询
    //  - 跳转（3/4 周期）：第 2 周期（取偏移）末轮询；跳转的额外周期不轮询，
    //    因此最后周期到达的 IRQ 会被推迟到再下一条指令之后（blargg 5-branch_delays_irq）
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
    fn bit(&mut self, v: u8) {
        self.set_flag(FLAG_Z, (self.a & v) == 0);
        self.set_flag(FLAG_N, v & 0x80 != 0);
        self.set_flag(FLAG_V, v & 0x40 != 0);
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

    // ---------- 栈 ----------
    #[inline]
    fn push<B: Bus>(&mut self, bus: &mut B, v: u8) {
        self.wr(bus, 0x0100 | self.sp as u16, v);
        self.sp = self.sp.wrapping_sub(1);
    }
    #[inline]
    fn push16<B: Bus>(&mut self, bus: &mut B, v: u16) {
        self.push(bus, (v >> 8) as u8);
        self.push(bus, v as u8);
    }

    // ---------- 执行一条指令 ----------
    /// 执行一条指令（或一次中断序列）并返回消耗的 CPU 周期数。
    pub fn step<B: Bus>(&mut self, bus: &mut B) -> u32 {
        let start = self.cycles;
        if self.nmi_pending || self.irq_pending {
            let nmi = self.nmi_pending;
            self.nmi_pending = false;
            self.irq_pending = false;
            if nmi {
                self.nmi_count += 1;
            } else {
                self.irq_count += 1;
            }
            self.interrupt_sequence(bus, nmi);
        } else {
            let op = self.fetch(bus);
            self.exec(op, bus);
        }
        (self.cycles - start) as u32
    }

    /// 硬件中断序列（7 周期）。`vec_is_nmi` 表示使用 NMI 向量。
    /// 第 4 周期（压入 PCL）之后、第 5 周期（压 P）之前采样 NMI 信号决定使用哪个向量，
    /// 从而复现中断劫持（IRQ/BRK 序列被随后到达的 NMI 打断）。
    fn interrupt_sequence<B: Bus>(&mut self, bus: &mut B, vec_is_nmi: bool) {
        let _ = self.rd(bus, self.pc); // 周期 1：哑读
        let _ = self.rd(bus, self.pc); // 周期 2：哑读
        self.push16(bus, self.pc); // 周期 3、4：PCH、PCL
        let mut use_nmi = vec_is_nmi;
        if !use_nmi && bus.take_nmi_edge() {
            use_nmi = true;
            self.nmi_count += 1;
            self.irq_count = self.irq_count.saturating_sub(1);
        }
        let p = (self.p | FLAG_U) & !FLAG_B;
        self.push(bus, p); // 周期 5：状态（B 位为 0）
        self.p |= FLAG_I;
        let vec = if use_nmi { 0xFFFAu16 } else { 0xFFFEu16 };
        let lo = self.rd(bus, vec) as u16; // 周期 6
        let hi = self.rd(bus, vec + 1) as u16; // 周期 7
        self.pc = lo | (hi << 8);
    }

    fn exec<B: Bus>(&mut self, op: u8, bus: &mut B) {
        use FLAG_C;
        match op {
            // ================= LDA =================
            0xA9 => { let v = self.imm(bus); self.a = v; self.set_nz(v); }
            0xA5 => { let v = self.read_zp(bus); self.a = v; self.set_nz(v); }
            0xB5 => { let v = self.read_zpx(bus); self.a = v; self.set_nz(v); }
            0xAD => { let v = self.read_abs(bus); self.a = v; self.set_nz(v); }
            0xBD => { let v = self.read_absx(bus); self.a = v; self.set_nz(v); }
            0xB9 => { let v = self.read_absy(bus); self.a = v; self.set_nz(v); }
            0xA1 => { let v = self.read_izx(bus); self.a = v; self.set_nz(v); }
            0xB1 => { let v = self.read_izy(bus); self.a = v; self.set_nz(v); }

            // ================= LDX =================
            0xA2 => { let v = self.imm(bus); self.x = v; self.set_nz(v); }
            0xA6 => { let v = self.read_zp(bus); self.x = v; self.set_nz(v); }
            0xB6 => { let v = self.read_zpy(bus); self.x = v; self.set_nz(v); }
            0xAE => { let v = self.read_abs(bus); self.x = v; self.set_nz(v); }
            0xBE => { let v = self.read_absy(bus); self.x = v; self.set_nz(v); }

            // ================= LDY =================
            0xA0 => { let v = self.imm(bus); self.y = v; self.set_nz(v); }
            0xA4 => { let v = self.read_zp(bus); self.y = v; self.set_nz(v); }
            0xB4 => { let v = self.read_zpx(bus); self.y = v; self.set_nz(v); }
            0xAC => { let v = self.read_abs(bus); self.y = v; self.set_nz(v); }
            0xBC => { let v = self.read_absx(bus); self.y = v; self.set_nz(v); }

            // ================= STA =================
            0x85 => { self.write_zp(bus, self.a); }
            0x95 => { self.write_zpx(bus, self.a); }
            0x8D => { self.write_abs(bus, self.a); }
            0x9D => { self.write_absx(bus, self.a); }
            0x99 => { self.write_absy(bus, self.a); }
            0x81 => { self.write_izx(bus, self.a); }
            0x91 => { self.write_izy(bus, self.a); }

            // ================= STX / STY =================
            0x86 => { self.write_zp(bus, self.x); }
            0x96 => { self.write_zpy(bus, self.x); }
            0x8E => { self.write_abs(bus, self.x); }
            0x84 => { self.write_zp(bus, self.y); }
            0x94 => { self.write_zpx(bus, self.y); }
            0x8C => { self.write_abs(bus, self.y); }

            // ================= 传输 / 自增自减 / 标志位（2 周期隐含） =================
            0xAA => self.implied(bus, |c| { c.x = c.a; c.set_nz(c.x); }), // TAX
            0xA8 => self.implied(bus, |c| { c.y = c.a; c.set_nz(c.y); }), // TAY
            0x8A => self.implied(bus, |c| { c.a = c.x; c.set_nz(c.a); }), // TXA
            0x98 => self.implied(bus, |c| { c.a = c.y; c.set_nz(c.a); }), // TYA
            0xBA => self.implied(bus, |c| { c.x = c.sp; c.set_nz(c.x); }), // TSX
            0x9A => self.implied(bus, |c| { c.sp = c.x; }), // TXS
            0xE8 => self.implied(bus, |c| { c.x = c.x.wrapping_add(1); c.set_nz(c.x); }), // INX
            0xC8 => self.implied(bus, |c| { c.y = c.y.wrapping_add(1); c.set_nz(c.y); }), // INY
            0xCA => self.implied(bus, |c| { c.x = c.x.wrapping_sub(1); c.set_nz(c.x); }), // DEX
            0x88 => self.implied(bus, |c| { c.y = c.y.wrapping_sub(1); c.set_nz(c.y); }), // DEY
            0x18 => self.implied(bus, |c| c.p &= !FLAG_C), // CLC
            0x38 => self.implied(bus, |c| c.p |= FLAG_C), // SEC
            0x58 => self.implied(bus, |c| c.p &= !FLAG_I), // CLI
            0x78 => self.implied(bus, |c| c.p |= FLAG_I), // SEI
            0xB8 => self.implied(bus, |c| c.p &= !FLAG_V), // CLV
            0xD8 => self.implied(bus, |c| c.p &= !FLAG_D), // CLD
            0xF8 => self.implied(bus, |c| c.p |= FLAG_D), // SED
            0x0A => self.implied(bus, |c| { let v = c.a; c.a = c.asl(v); }), // ASL A
            0x4A => self.implied(bus, |c| { let v = c.a; c.a = c.lsr(v); }), // LSR A
            0x2A => self.implied(bus, |c| { let v = c.a; c.a = c.rol(v); }), // ROL A
            0x6A => self.implied(bus, |c| { let v = c.a; c.a = c.ror(v); }), // ROR A

            // ================= 栈 =================
            0x48 => {
                let _ = self.rd(bus, self.pc); // 周期 2：哑读
                self.poll(bus);
                self.push(bus, self.a);
            }
            0x08 => {
                let _ = self.rd(bus, self.pc);
                self.poll(bus);
                let p = self.p | FLAG_B | FLAG_U;
                self.push(bus, p);
            }
            0x68 => {
                let _ = self.rd(bus, self.pc); // 周期 2
                let _ = self.rd(bus, 0x0100 | self.sp as u16); // 周期 3：读旧栈顶
                self.sp = self.sp.wrapping_add(1);
                self.poll(bus);
                let v = self.rd(bus, 0x0100 | self.sp as u16); // 周期 4
                self.a = v;
                self.set_nz(v);
            }
            0x28 => {
                let _ = self.rd(bus, self.pc);
                let _ = self.rd(bus, 0x0100 | self.sp as u16);
                self.sp = self.sp.wrapping_add(1);
                self.poll(bus);
                let v = self.rd(bus, 0x0100 | self.sp as u16);
                self.p = (v & !FLAG_B) | FLAG_U;
            }

            // ================= 逻辑 =================
            0x29 => { let v = self.imm(bus); self.and(v); }
            0x25 => { let v = self.read_zp(bus); self.and(v); }
            0x35 => { let v = self.read_zpx(bus); self.and(v); }
            0x2D => { let v = self.read_abs(bus); self.and(v); }
            0x3D => { let v = self.read_absx(bus); self.and(v); }
            0x39 => { let v = self.read_absy(bus); self.and(v); }
            0x21 => { let v = self.read_izx(bus); self.and(v); }
            0x31 => { let v = self.read_izy(bus); self.and(v); }

            0x09 => { let v = self.imm(bus); self.ora(v); }
            0x05 => { let v = self.read_zp(bus); self.ora(v); }
            0x15 => { let v = self.read_zpx(bus); self.ora(v); }
            0x0D => { let v = self.read_abs(bus); self.ora(v); }
            0x1D => { let v = self.read_absx(bus); self.ora(v); }
            0x19 => { let v = self.read_absy(bus); self.ora(v); }
            0x01 => { let v = self.read_izx(bus); self.ora(v); }
            0x11 => { let v = self.read_izy(bus); self.ora(v); }

            0x49 => { let v = self.imm(bus); self.eor(v); }
            0x45 => { let v = self.read_zp(bus); self.eor(v); }
            0x55 => { let v = self.read_zpx(bus); self.eor(v); }
            0x4D => { let v = self.read_abs(bus); self.eor(v); }
            0x5D => { let v = self.read_absx(bus); self.eor(v); }
            0x59 => { let v = self.read_absy(bus); self.eor(v); }
            0x41 => { let v = self.read_izx(bus); self.eor(v); }
            0x51 => { let v = self.read_izy(bus); self.eor(v); }

            0x24 => { let v = self.read_zp(bus); self.bit(v); }
            0x2C => { let v = self.read_abs(bus); self.bit(v); }

            // ================= ADC / SBC =================
            0x69 => { let v = self.imm(bus); self.adc(v); }
            0x65 => { let v = self.read_zp(bus); self.adc(v); }
            0x75 => { let v = self.read_zpx(bus); self.adc(v); }
            0x6D => { let v = self.read_abs(bus); self.adc(v); }
            0x7D => { let v = self.read_absx(bus); self.adc(v); }
            0x79 => { let v = self.read_absy(bus); self.adc(v); }
            0x61 => { let v = self.read_izx(bus); self.adc(v); }
            0x71 => { let v = self.read_izy(bus); self.adc(v); }

            0xE9 => { let v = self.imm(bus); self.sbc(v); }
            0xE5 => { let v = self.read_zp(bus); self.sbc(v); }
            0xF5 => { let v = self.read_zpx(bus); self.sbc(v); }
            0xED => { let v = self.read_abs(bus); self.sbc(v); }
            0xFD => { let v = self.read_absx(bus); self.sbc(v); }
            0xF9 => { let v = self.read_absy(bus); self.sbc(v); }
            0xE1 => { let v = self.read_izx(bus); self.sbc(v); }
            0xF1 => { let v = self.read_izy(bus); self.sbc(v); }

            // ================= CMP / CPX / CPY =================
            0xC9 => { let v = self.imm(bus); self.cmp(self.a, v); }
            0xC5 => { let v = self.read_zp(bus); self.cmp(self.a, v); }
            0xD5 => { let v = self.read_zpx(bus); self.cmp(self.a, v); }
            0xCD => { let v = self.read_abs(bus); self.cmp(self.a, v); }
            0xDD => { let v = self.read_absx(bus); self.cmp(self.a, v); }
            0xD9 => { let v = self.read_absy(bus); self.cmp(self.a, v); }
            0xC1 => { let v = self.read_izx(bus); self.cmp(self.a, v); }
            0xD1 => { let v = self.read_izy(bus); self.cmp(self.a, v); }
            0xE0 => { let v = self.imm(bus); self.cmp(self.x, v); }
            0xE4 => { let v = self.read_zp(bus); self.cmp(self.x, v); }
            0xEC => { let v = self.read_abs(bus); self.cmp(self.x, v); }
            0xC0 => { let v = self.imm(bus); self.cmp(self.y, v); }
            0xC4 => { let v = self.read_zp(bus); self.cmp(self.y, v); }
            0xCC => { let v = self.read_abs(bus); self.cmp(self.y, v); }

            // ================= 移位 / RMW =================
            0x06 | 0x16 | 0x0E | 0x1E | 0x26 | 0x36 | 0x2E | 0x3E | 0x46 | 0x56 | 0x4E
            | 0x5E | 0x66 | 0x76 | 0x6E | 0x7E | 0xE6 | 0xF6 | 0xEE | 0xFE | 0xC6 | 0xD6
            | 0xCE | 0xDE => self.exec_rmw(op, bus),

            // ================= 跳转 / 子程序 / 中断 =================
            0x4C => {
                // JMP abs：3 周期，第 2 周期末轮询
                let lo = self.fetch(bus);
                self.poll(bus);
                let hi = self.fetch(bus);
                self.pc = (lo as u16) | ((hi as u16) << 8);
            }
            0x6C => {
                // JMP (ind)：5 周期，含页内回绕
                let ptr = self.abs_ea(bus); // 周期 2、3
                let lo = self.rd(bus, ptr); // 周期 4
                self.poll(bus);
                let hi_addr = (ptr & 0xFF00) | ((ptr.wrapping_add(1)) & 0x00FF);
                let hi = self.rd(bus, hi_addr); // 周期 5
                self.pc = (lo as u16) | ((hi as u16) << 8);
            }
            0x20 => {
                // JSR abs
                let lo = self.fetch(bus); // 周期 2
                let _ = self.rd(bus, 0x0100 | self.sp as u16); // 周期 3：栈哑读
                self.wr(bus, 0x0100 | self.sp as u16, (self.pc >> 8) as u8); // 周期 4：PCH
                self.sp = self.sp.wrapping_sub(1);
                self.wr(bus, 0x0100 | self.sp as u16, self.pc as u8); // 周期 5：PCL
                self.sp = self.sp.wrapping_sub(1);
                self.poll(bus);
                let hi = self.fetch(bus); // 周期 6：取高位
                self.pc = (lo as u16) | ((hi as u16) << 8);
            }
            0x60 => {
                // RTS
                let _ = self.rd(bus, self.pc); // 周期 2
                let _ = self.rd(bus, 0x0100 | self.sp as u16); // 周期 3
                self.sp = self.sp.wrapping_add(1);
                let lo = self.rd(bus, 0x0100 | self.sp as u16); // 周期 4：PCL
                self.sp = self.sp.wrapping_add(1);
                let hi = self.rd(bus, 0x0100 | self.sp as u16); // 周期 5：PCH
                self.poll(bus);
                let addr = (lo as u16) | ((hi as u16) << 8);
                let _ = self.rd(bus, addr); // 周期 6：自增前的哑读
                self.pc = addr.wrapping_add(1);
            }
            0x40 => {
                // RTI
                let _ = self.rd(bus, self.pc); // 周期 2
                let _ = self.rd(bus, 0x0100 | self.sp as u16); // 周期 3
                self.sp = self.sp.wrapping_add(1);
                let pv = self.rd(bus, 0x0100 | self.sp as u16); // 周期 4：P
                self.p = (pv & !FLAG_B) | FLAG_U;
                self.sp = self.sp.wrapping_add(1);
                let lo = self.rd(bus, 0x0100 | self.sp as u16); // 周期 5：PCL
                self.poll(bus);
                self.sp = self.sp.wrapping_add(1);
                let hi = self.rd(bus, 0x0100 | self.sp as u16); // 周期 6：PCH
                self.pc = (lo as u16) | ((hi as u16) << 8);
            }
            0x00 => {
                // BRK
                let _ = self.rd(bus, self.pc); // 周期 2：读填充字节（丢弃）
                let ret = self.pc.wrapping_add(1);
                self.pc = ret;
                self.push16(bus, ret); // 周期 3、4
                // 周期 4 之后、压状态之前采样 NMI 信号（可被 NMI 劫持并使用 NMI 向量）
                let mut vec_is_nmi = false;
                if bus.take_nmi_edge() {
                    vec_is_nmi = true;
                    self.nmi_count += 1;
                }
                self.nmi_pending = false;
                self.irq_pending = false;
                let p = self.p | FLAG_B | FLAG_U;
                self.push(bus, p); // 周期 5
                self.p |= FLAG_I;
                let vec = if vec_is_nmi { 0xFFFAu16 } else { 0xFFFEu16 };
                let lo = self.rd(bus, vec) as u16; // 周期 6
                let hi = self.rd(bus, vec + 1) as u16; // 周期 7
                self.pc = lo | (hi << 8);
            }

            // ================= 分支 =================
            0x10 | 0x30 | 0x50 | 0x70 | 0x90 | 0xB0 | 0xD0 | 0xF0 => self.exec_branch(op, bus),

            // ================= NOP =================
            0xEA | 0x1A | 0x3A | 0x5A | 0x7A | 0xDA | 0xFA => self.implied(bus, |_| {}),
            0x80 | 0x82 | 0x89 | 0xC2 | 0xE2 => {
                let _ = self.imm(bus);
            }
            0x04 | 0x44 | 0x64 => {
                let a = self.zp_ea(bus);
                self.poll(bus);
                let _ = self.rd(bus, a);
            }
            0x14 | 0x34 | 0x54 | 0x74 | 0xD4 | 0xF4 => {
                let _ = self.read_zpx(bus);
            }
            0x0C => {
                let _ = self.read_abs(bus);
            }
            0x1C | 0x3C | 0x5C | 0x7C | 0xDC | 0xFC => {
                let _ = self.read_absx(bus);
            }

            // ================= 非官方指令 =================
            _ => self.exec_unofficial(op, bus),
        }
    }

    /// 2 周期隐含指令：第 1 周期（操作码取指）末轮询，第 2 周期哑读后执行操作
    #[inline]
    fn implied<B: Bus>(&mut self, bus: &mut B, f: impl FnOnce(&mut Self)) {
        self.poll(bus);
        let _ = self.rd(bus, self.pc);
        f(self);
    }

    fn exec_rmw<B: Bus>(&mut self, op: u8, bus: &mut B) {
        match op {
            0x06 | 0x26 | 0x46 | 0x66 | 0xE6 | 0xC6 => self.rmw_zp(bus, op),
            0x16 | 0x36 | 0x56 | 0x76 | 0xF6 | 0xD6 => self.rmw_zpx(bus, op),
            0x0E | 0x2E | 0x4E | 0x6E | 0xEE | 0xCE => self.rmw_abs(bus, op),
            0x1E | 0x3E | 0x5E | 0x7E | 0xFE | 0xDE => self.rmw_absx(bus, op),
            _ => {}
        }
    }

    fn exec_branch<B: Bus>(&mut self, op: u8, bus: &mut B) {
        let cond = match op {
            0x10 => self.p & FLAG_N == 0, // BPL
            0x30 => self.p & FLAG_N != 0, // BMI
            0x50 => self.p & FLAG_V == 0, // BVC
            0x70 => self.p & FLAG_V != 0, // BVS
            0x90 => self.p & FLAG_C == 0, // BCC
            0xB0 => self.p & FLAG_C != 0, // BCS
            0xD0 => self.p & FLAG_Z == 0, // BNE
            0xF0 => self.p & FLAG_Z != 0, // BEQ
            _ => false,
        };
        // 分支指令都在第 1 周期末（取偏移量之前）轮询
        self.poll(bus);
        let off = self.fetch(bus) as i8; // 周期 2：取偏移
        if !cond {
            return;
        }
        let old = self.pc;
        let target = old.wrapping_add(off as i16 as u16);
        let crossed = (old & 0xFF00) != (target & 0xFF00);
        let _ = self.rd(bus, old); // 周期 3：哑读
        if crossed {
            // 页跨越的跳转分支在修正周期前再次轮询
            self.poll(bus);
            let wrong = (old & 0xFF00) | (target & 0x00FF);
            let _ = self.rd(bus, wrong); // 周期 4：哑读错误地址
        }
        self.pc = target;
    }

    fn exec_unofficial<B: Bus>(&mut self, op: u8, bus: &mut B) {
        use FLAG_C;
        match op {
            // ---- LAX ----
            0xA3 => { let v = self.read_izx(bus); self.a = v; self.x = v; self.set_nz(v); }
            0xA7 => { let v = self.read_zp(bus); self.a = v; self.x = v; self.set_nz(v); }
            0xB7 => { let v = self.read_zpy(bus); self.a = v; self.x = v; self.set_nz(v); }
            0xAF => { let v = self.read_abs(bus); self.a = v; self.x = v; self.set_nz(v); }
            0xBF => { let v = self.read_absy(bus); self.a = v; self.x = v; self.set_nz(v); }
            0xB3 => { let v = self.read_izy(bus); self.a = v; self.x = v; self.set_nz(v); }
            0xAB => { let v = self.imm(bus); self.a = v; self.x = v; self.set_nz(v); } // LXA（不稳定）

            // ---- SAX ----
            0x83 => { let v = self.a & self.x; self.write_izx(bus, v); }
            0x87 => { let v = self.a & self.x; self.write_zp(bus, v); }
            0x97 => { let v = self.a & self.x; self.write_zpy(bus, v); }
            0x8F => { let v = self.a & self.x; self.write_abs(bus, v); }

            // ---- RMW 组合 ----
            0xC3 | 0xE3 | 0x03 | 0x23 | 0x43 | 0x63 | 0xC7 | 0xE7 | 0x07 | 0x27 | 0x47 | 0x67 | 0xD7
            | 0xF7 | 0x17 | 0x37 | 0x57 | 0x77 | 0xCF | 0xEF | 0x0F | 0x2F | 0x4F | 0x6F | 0xDF | 0xFF
            | 0x1F | 0x3F | 0x5F | 0x7F | 0xDB | 0xFB | 0x1B | 0x3B | 0x5B | 0x7B | 0xD3 | 0xF3 | 0x13
            | 0x33 | 0x53 | 0x73 => self.exec_unofficial_rmw(op, bus),

            // ---- 立即数运算 ----
            0x0B | 0x2B => {
                // ANC
                let v = self.imm(bus);
                self.a &= v;
                self.set_nz(self.a);
                self.set_flag(FLAG_C, self.a & 0x80 != 0);
            }
            0x4B => {
                // ALR
                let v = self.imm(bus);
                self.a &= v;
                let a = self.a;
                self.a = self.lsr(a);
            }
            0x6B => {
                // ARR
                let v = self.imm(bus);
                self.a &= v;
                let a = self.a;
                let r = self.ror(a);
                self.a = r;
                self.set_flag(FLAG_C, r & 0x40 != 0);
                self.set_flag(FLAG_V, ((r >> 6) ^ (r >> 5)) & 1 != 0);
            }
            0xCB => {
                // AXS / SBX
                let v = self.imm(bus);
                let ax = self.a & self.x;
                self.set_flag(FLAG_C, ax >= v);
                let r = ax.wrapping_sub(v);
                self.x = r;
                self.set_nz(r);
            }
            0xEB => {
                // SBC #（非官方副本）
                let v = self.imm(bus);
                self.sbc(v);
            }
            0x8B => {
                // ANE（不稳定；常见实现取 A | $EE）
                let v = self.imm(bus);
                self.a = (self.a | 0xEE) & self.x & v;
                self.set_nz(self.a);
            }

            // ---- 不稳定存储类：SHX / SHY / AHX / TAS ----
            0x9E => self.unstable_store_absy(bus, 1), // SHX abs,Y
            0x9C => self.unstable_store_absx(bus, 0), // SHY abs,X
            0x9B => {
                // TAS abs,Y：SP = A & X；写入 SP & (H+1)
                self.sp = self.a & self.x;
                self.unstable_store_absy(bus, 4);
            }
            0x9F => self.unstable_store_absy(bus, 2), // AHX/SHA abs,Y
            0x93 => self.unstable_store_izy(bus),     // AHX/SHA (zp),Y

            // ---- LAS ----
            0xBB => {
                let v = self.read_absy(bus) & self.sp;
                self.a = v;
                self.x = v;
                self.sp = v;
                self.set_nz(v);
            }

            _ => {
                // 其余未定义 opcode：按 2 周期 NOP 处理（哑读）
                self.implied(bus, |_| {});
            }
        }
    }

    fn exec_unofficial_rmw<B: Bus>(&mut self, op: u8, bus: &mut B) {
        match op {
            0xC3 | 0xE3 | 0x03 | 0x23 | 0x43 | 0x63 => self.rmw_izx(bus, op),
            0xC7 | 0xE7 | 0x07 | 0x27 | 0x47 | 0x67 => self.rmw_zp(bus, op),
            0xD7 | 0xF7 | 0x17 | 0x37 | 0x57 | 0x77 => self.rmw_zpx(bus, op),
            0xCF | 0xEF | 0x0F | 0x2F | 0x4F | 0x6F => self.rmw_abs(bus, op),
            0xDF | 0xFF | 0x1F | 0x3F | 0x5F | 0x7F => self.rmw_absx(bus, op),
            0xDB | 0xFB | 0x1B | 0x3B | 0x5B | 0x7B => self.rmw_absy(bus, op),
            0xD3 | 0xF3 | 0x13 | 0x33 | 0x53 | 0x73 => self.rmw_izy(bus, op),
            _ => {}
        }
    }

    /// 不稳定存储的公共逻辑：`kind`: 0=SHY(Y), 1=SHX(X), 2=AHX(A&X), 4=TAS(SP)
    fn unstable_value(&self, kind: u8, h1: u8) -> u8 {
        let reg = match kind {
            0 => self.y,
            1 => self.x,
            2 => self.a & self.x,
            _ => self.sp,
        };
        reg & h1
    }

    fn unstable_store_absx<B: Bus>(&mut self, bus: &mut B, kind: u8) {
        let base = self.abs_ea(bus);
        let eff = base.wrapping_add(self.x as u16);
        let h = (base >> 8) as u8;
        let val = self.unstable_value(kind, h.wrapping_add(1));
        let wrong = (base & 0xFF00) | (eff & 0x00FF);
        let _ = self.rd(bus, wrong); // 周期 4：哑读
        self.poll(bus);
        let addr = if (base & 0xFF00) != (eff & 0xFF00) {
            ((val as u16) << 8) | (eff & 0x00FF)
        } else {
            eff
        };
        self.wr(bus, addr, val); // 周期 5
    }

    fn unstable_store_absy<B: Bus>(&mut self, bus: &mut B, kind: u8) {
        let base = self.abs_ea(bus);
        let eff = base.wrapping_add(self.y as u16);
        let h = (base >> 8) as u8;
        let val = self.unstable_value(kind, h.wrapping_add(1));
        let wrong = (base & 0xFF00) | (eff & 0x00FF);
        let _ = self.rd(bus, wrong);
        self.poll(bus);
        let addr = if (base & 0xFF00) != (eff & 0xFF00) {
            ((val as u16) << 8) | (eff & 0x00FF)
        } else {
            eff
        };
        self.wr(bus, addr, val); // 周期 5
    }

    fn unstable_store_izy<B: Bus>(&mut self, bus: &mut B) {
        let ptr = self.fetch(bus);
        let lo = self.rd(bus, ptr as u16) as u16;
        let hi = self.rd(bus, ptr.wrapping_add(1) as u16) as u16;
        let base = lo | (hi << 8);
        let eff = base.wrapping_add(self.y as u16);
        let h = (base >> 8) as u8;
        let val = self.unstable_value(2, h.wrapping_add(1));
        let wrong = (base & 0xFF00) | (eff & 0x00FF);
        let _ = self.rd(bus, wrong); // 周期 5：哑读
        self.poll(bus);
        let addr = if (base & 0xFF00) != (eff & 0xFF00) {
            ((val as u16) << 8) | (eff & 0x00FF)
        } else {
            eff
        };
        self.wr(bus, addr, val); // 周期 6
    }
}