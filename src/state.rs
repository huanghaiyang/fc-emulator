//! 即时存档（F5 存 / F9 读）：把 CPU、RAM、PPU、卡带 Mapper 与 PRG RAM 的完整状态
//! 序列化为紧凑的二进制快照，读档后从同一时点继续运行。

use crate::nes::Nes;

const MAGIC: &[u8; 4] = b"RFC3";

struct Writer {
    buf: Vec<u8>,
}

impl Writer {
    fn new() -> Self {
        Self { buf: Vec::with_capacity(1 << 16) }
    }
    fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }
    fn bool(&mut self, v: bool) {
        self.buf.push(v as u8);
    }
    fn u16(&mut self, v: u16) {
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
    fn bytes(&mut self, v: &[u8]) {
        self.u32(v.len() as u32);
        self.buf.extend_from_slice(v);
    }
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.pos + n > self.buf.len() {
            return Err("存档数据不完整".into());
        }
        let s = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn bool(&mut self) -> Result<bool, String> {
        Ok(self.u8()? != 0)
    }
    fn u16(&mut self) -> Result<u16, String> {
        let s = self.take(2)?;
        Ok(u16::from_le_bytes([s[0], s[1]]))
    }
    fn u32(&mut self) -> Result<u32, String> {
        let s = self.take(4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }
    fn i32(&mut self) -> Result<i32, String> {
        Ok(self.u32()? as i32)
    }
    fn u64(&mut self) -> Result<u64, String> {
        let s = self.take(8)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(s);
        Ok(u64::from_le_bytes(a))
    }
    fn bytes_into(&mut self, dst: &mut [u8]) -> Result<(), String> {
        let n = self.u32()? as usize;
        let s = self.take(n)?;
        let m = n.min(dst.len());
        dst[..m].copy_from_slice(&s[..m]);
        Ok(())
    }
    fn bytes(&mut self) -> Result<Vec<u8>, String> {
        let n = self.u32()? as usize;
        Ok(self.take(n)?.to_vec())
    }
}

/// 生成当前状态的快照。
pub fn save_state(nes: &Nes) -> Vec<u8> {
    let mut w = Writer::new();
    w.buf.extend_from_slice(MAGIC);
    // ---- CPU ----
    let cpu = &nes.cpu;
    w.u8(cpu.a);
    w.u8(cpu.x);
    w.u8(cpu.y);
    w.u8(cpu.sp);
    w.u8(cpu.p);
    w.u16(cpu.pc);
    w.u64(cpu.cycles);
    w.bool(cpu.nmi_pending);
    w.bool(cpu.irq_pending);
    w.bool(cpu.irq_line);
    w.u64(cpu.nmi_count);
    w.u64(cpu.irq_count);
    // ---- 总线 ----
    w.bytes(&nes.bus.ram);
    w.u8(nes.bus.open_bus);
    w.bool(nes.bus.nmi_pending);
    w.u64(nes.bus.cycles);
    match nes.bus.oam_dma_page {
        Some(p) => {
            w.bool(true);
            w.u8(p);
        }
        None => {
            w.bool(false);
            w.u8(0);
        }
    }
    w.u64(nes.total_cycles);
    for c in &nes.bus.ctrl {
        w.u8(c.buttons);
        w.bool(c.strobe);
        w.u8(c.shift);
    }
    // ---- PPU ----
    let p = &nes.bus.ppu;
    w.u8(p.ctrl);
    w.u8(p.mask);
    w.u8(p.status);
    w.u8(p.oam_addr);
    w.u16(p.v);
    w.u16(p.t);
    w.u8(p.fine_x);
    w.bool(p.w);
    w.u8(p.read_buffer);
    w.u8(p.io_db);
    for t in &p.io_db_time {
        w.u64(*t);
    }
    w.u64(p.total_dots);
    w.bytes(&p.vram);
    w.bytes(&p.palette);
    w.bytes(&p.oam);
    w.i32(p.scanline);
    w.u16(p.dot);
    w.u64(p.frame);
    w.bool(p.odd_frame);
    w.u8(p.nt_latch);
    w.u8(p.at_latch);
    w.u8(p.bg_lo_latch);
    w.u8(p.bg_hi_latch);
    w.u16(p.bg_shift_lo);
    w.u16(p.bg_shift_hi);
    w.u16(p.bg_attr_lo);
    w.u16(p.bg_attr_hi);
    for s in &p.sprites {
        w.u8(s.x);
        w.u8(s.attr);
        w.u8(s.lo);
        w.u8(s.hi);
        w.bool(s.is_zero);
    }
    w.u8(p.sprite_count);
    w.bytes(&p.secondary_oam);
    w.u16(p.sec_oam_addr);
    w.u8(p.eval_addr_h);
    w.u8(p.eval_addr_l);
    w.bool(p.eval_in_range);
    w.bool(p.eval_copy_done);
    w.bool(p.eval_sprite0);
    w.u8(p.eval_bug_cnt);
    w.u8(p.oam_read_buf);
    w.bool(p.nmi_output);
    w.bool(p.vbl_suppress);
    w.u8(p.nmi_countdown);
    w.bool(p.rendering_prev);
    w.bool(p.frame_ready);
    w.u64(p.frames_rendered);
    // ---- 卡带 ----
    let c = &nes.bus.cart;
    w.u16(c.mapper);
    w.u8(c.mirroring);
    w.u8(c.m1_shift);
    w.u8(c.m1_control);
    w.u8(c.m1_chr0);
    w.u8(c.m1_chr1);
    w.u8(c.m1_prg);
    w.u8(c.bank);
    w.u8(c.chr_bank);
    w.u8(c.m30_prg);
    w.u8(c.m30_chr);
    w.u8(c.m28_sel);
    w.u8(c.m28_chr);
    w.u8(c.m28_inner);
    w.u8(c.m28_mode);
    w.u8(c.m28_outer);
    w.u8(c.m3.bank_select);
    w.bytes(&c.m3.banks);
    w.u8(c.m3.ram_protect);
    w.u8(c.m3.irq_latch);
    w.u8(c.m3.irq_counter);
    w.bool(c.m3.irq_reload);
    w.bool(c.m3.irq_enable);
    w.bool(c.m3.irq_pending);
    w.bool(c.m3.last_a12);
    w.bytes(&c.prg_ram);
    if c.chr_ram {
        w.bytes(&c.chr);
    }
    w.buf
}

/// 从快照恢复状态。返回 Err 时 nes 状态可能已被部分修改（调用方应提示读档失败）。
pub fn load_state(nes: &mut Nes, data: &[u8]) -> Result<(), String> {
    let mut r = Reader::new(data);
    if r.take(4)? != MAGIC {
        return Err("不是 RustFC 的即时存档".into());
    }
    // ---- CPU ----
    {
        let cpu = &mut nes.cpu;
        cpu.a = r.u8()?;
        cpu.x = r.u8()?;
        cpu.y = r.u8()?;
        cpu.sp = r.u8()?;
        cpu.p = r.u8()?;
        cpu.pc = r.u16()?;
        cpu.cycles = r.u64()?;
        cpu.nmi_pending = r.bool()?;
        cpu.irq_pending = r.bool()?;
        cpu.irq_line = r.bool()?;
        cpu.nmi_count = r.u64()?;
        cpu.irq_count = r.u64()?;
    }
    // ---- 总线 ----
    r.bytes_into(&mut nes.bus.ram)?;
    nes.bus.open_bus = r.u8()?;
    nes.bus.nmi_pending = r.bool()?;
    nes.bus.cycles = r.u64()?;
    let has_dma = r.bool()?;
    let dma_page = r.u8()?;
    nes.bus.oam_dma_page = if has_dma { Some(dma_page) } else { None };
    nes.total_cycles = r.u64()?;
    for c in nes.bus.ctrl.iter_mut() {
        c.buttons = r.u8()?;
        c.strobe = r.bool()?;
        c.shift = r.u8()?;
    }
    // ---- PPU ----
    {
        let p = &mut nes.bus.ppu;
        p.ctrl = r.u8()?;
        p.mask = r.u8()?;
        p.status = r.u8()?;
        p.oam_addr = r.u8()?;
        p.v = r.u16()?;
        p.t = r.u16()?;
        p.fine_x = r.u8()?;
        p.w = r.bool()?;
        p.read_buffer = r.u8()?;
        p.io_db = r.u8()?;
        for t in p.io_db_time.iter_mut() {
            *t = r.u64()?;
        }
        p.total_dots = r.u64()?;
        p.vram = r.bytes()?;
        let pal = r.bytes()?;
        p.palette = [0u8; 32];
        let n = pal.len().min(32);
        p.palette[..n].copy_from_slice(&pal[..n]);
        r.bytes_into(&mut p.oam)?;
        p.scanline = r.i32()?;
        p.dot = r.u16()?;
        p.frame = r.u64()?;
        p.odd_frame = r.bool()?;
        p.nt_latch = r.u8()?;
        p.at_latch = r.u8()?;
        p.bg_lo_latch = r.u8()?;
        p.bg_hi_latch = r.u8()?;
        p.bg_shift_lo = r.u16()?;
        p.bg_shift_hi = r.u16()?;
        p.bg_attr_lo = r.u16()?;
        p.bg_attr_hi = r.u16()?;
        for s in p.sprites.iter_mut() {
            s.x = r.u8()?;
            s.attr = r.u8()?;
            s.lo = r.u8()?;
            s.hi = r.u8()?;
            s.is_zero = r.bool()?;
        }
        p.sprite_count = r.u8()?;
        r.bytes_into(&mut p.secondary_oam)?;
        p.sec_oam_addr = r.u16()?;
        p.eval_addr_h = r.u8()?;
        p.eval_addr_l = r.u8()?;
        p.eval_in_range = r.bool()?;
        p.eval_copy_done = r.bool()?;
        p.eval_sprite0 = r.bool()?;
        p.eval_bug_cnt = r.u8()?;
        p.oam_read_buf = r.u8()?;
        p.nmi_output = r.bool()?;
        p.vbl_suppress = r.bool()?;
        p.nmi_countdown = r.u8()?;
        p.rendering_prev = r.bool()?;
        p.frame_ready = r.bool()?;
        p.frames_rendered = r.u64()?;
    }
    // ---- 卡带 ----
    {
        let c = &mut nes.bus.cart;
        c.mapper = r.u16()?;
        c.mirroring = r.u8()?;
        c.m1_shift = r.u8()?;
        c.m1_control = r.u8()?;
        c.m1_chr0 = r.u8()?;
        c.m1_chr1 = r.u8()?;
        c.m1_prg = r.u8()?;
        c.bank = r.u8()?;
        c.chr_bank = r.u8()?;
        c.m30_prg = r.u8()?;
        c.m30_chr = r.u8()?;
        c.m28_sel = r.u8()?;
        c.m28_chr = r.u8()?;
        c.m28_inner = r.u8()?;
        c.m28_mode = r.u8()?;
        c.m28_outer = r.u8()?;
        c.m3.bank_select = r.u8()?;
        let banks = r.bytes()?;
        c.m3.banks = [0u8; 8];
        let n = banks.len().min(8);
        c.m3.banks[..n].copy_from_slice(&banks[..n]);
        c.m3.ram_protect = r.u8()?;
        c.m3.irq_latch = r.u8()?;
        c.m3.irq_counter = r.u8()?;
        c.m3.irq_reload = r.bool()?;
        c.m3.irq_enable = r.bool()?;
        c.m3.irq_pending = r.bool()?;
        c.m3.last_a12 = r.bool()?;
        let ram = r.bytes()?;
        let n = ram.len().min(c.prg_ram.len());
        c.prg_ram[..n].copy_from_slice(&ram[..n]);
        if c.chr_ram {
            let chr = r.bytes()?;
            let n = chr.len().min(c.chr.len());
            c.chr[..n].copy_from_slice(&chr[..n]);
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::cart::Cart;

    /// 存读档往返一致性：存档后继续跑 N 帧与读档后再跑 N 帧画面应完全一致。
    #[test]
    fn savestate_roundtrip() {
        let path = "roms/games/owlia.nes";
        let Ok(data) = std::fs::read(path) else {
            eprintln!("跳过：缺少 {}", path);
            return;
        };
        let cart = Cart::load(&data, path).unwrap();
        let mut nes = Nes::new(cart, 44100);
        for _ in 0..20 {
            nes.run_frame();
            nes.bus.apu.samples.clear();
        }
        let snap = save_state(&nes);
        for _ in 0..20 {
            nes.run_frame();
            nes.bus.apu.samples.clear();
        }
        let frame_a: Vec<u32> = nes.bus.ppu.frame_buf.clone();
        let mut nes2 = Nes::new(Cart::load(&data, path).unwrap(), 44100);
        load_state(&mut nes2, &snap).unwrap();
        for _ in 0..20 {
            nes2.run_frame();
            nes2.bus.apu.samples.clear();
        }
        let frame_b: Vec<u32> = nes2.bus.ppu.frame_buf.clone();
        assert_eq!(frame_a, frame_b, "读档后运行的画面应与连续运行一致");
        assert_eq!(nes.cpu.pc, nes2.cpu.pc);
        assert_eq!(nes.bus.ram[..], nes2.bus.ram[..]);
    }

    /// NES 2.0 头解析：CHR-RAM（无 CHR-ROM）的 ROM 必须识别为 chr_ram 并分配 8KB。
    #[test]
    fn nes2_chr_ram_header() {
        let path = "roms/games/novathesquirrel.nes";
        let Ok(data) = std::fs::read(path) else {
            eprintln!("跳过：缺少 {}", path);
            return;
        };
        let cart = Cart::load(&data, path).unwrap();
        assert_eq!(cart.mapper, 1);
        assert!(cart.chr_ram, "Nova the Squirrel 使用 CHR RAM");
        assert_eq!(cart.chr.len(), 0x2000);
        assert_eq!(cart.rom.len(), 16 * 0x4000);
    }
}
