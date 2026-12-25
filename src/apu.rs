//! APU（2A03 音频单元）：脉冲×2、三角、噪声、DMC，帧计数器、长度/包络/扫频、混音与重采样。
//!
//! 时序模型（NTSC）：
//! - 帧计数器与 DMC 定时器每个 CPU 周期推进一次；
//! - 脉冲/噪声的定时器每 2 个 CPU 周期（一个 APU 周期）推进一次，三角定时器每 CPU 周期推进；
//! - 帧计数器 4 步模式：29830 周期，IRQ 标志在 29828 周期置位，半帧在 14913/29829；
//!   5 步模式（写 $4017 bit7）：37282 周期，无 IRQ，写入时立即时钟一次半帧；
//! - 写 $4017 后计数器延迟 3 或 4 个 CPU 周期复位（奇偶抖动）。

pub const CPU_CLOCK: f64 = 1_789_773.0;

const DUTY_TABLE: [[u8; 8]; 4] = [
    [0, 1, 0, 0, 0, 0, 0, 0],
    [0, 1, 1, 0, 0, 0, 0, 0],
    [0, 1, 1, 1, 1, 0, 0, 0],
    [1, 0, 0, 1, 1, 1, 1, 1],
];

const LENGTH_TABLE: [u8; 32] = [
    10, 254, 20, 2, 40, 4, 80, 6, 160, 8, 60, 10, 14, 12, 26, 14, 12, 16, 24, 18, 48, 20, 96, 22, 192,
    24, 72, 26, 16, 28, 32, 30,
];

const TRIANGLE_SEQ: [u8; 32] = [
    15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12,
    13, 14, 15,
];

/// NTSC 噪声周期表（CPU 周期）
const NOISE_PERIODS: [u16; 16] = [
    4, 8, 16, 32, 64, 96, 128, 160, 202, 254, 380, 508, 762, 1016, 2034, 4068,
];

/// NTSC DMC 速率表（CPU 周期）
const DMC_RATES: [u16; 16] = [
    428, 380, 340, 320, 286, 254, 226, 214, 190, 160, 142, 128, 106, 84, 72, 54,
];

// 帧计数器事件表（CPU 周期）
const FC_M0_LEN: i32 = 29830;
const FC_M1_LEN: i32 = 37282;
const FC_QUARTER: [i32; 4] = [7457, 14913, 22371, 29829];
const FC_HALF: [i32; 2] = [14913, 29829];
const FC_IRQ_AT: i32 = 29828;
const FC_M1_QUARTER: [i32; 4] = [7457, 14913, 22371, 37281];
const FC_M1_HALF: [i32; 2] = [14913, 37281];

#[derive(Clone, Copy, Default)]
struct Envelope {
    start: bool,
    divider: u8,
    decay: u8,
    loop_flag: bool,
    constant: bool,
    volume: u8,
}

impl Envelope {
    fn clock(&mut self) {
        if self.start {
            self.start = false;
            self.decay = 15;
            self.divider = self.volume;
        } else if self.divider == 0 {
            self.divider = self.volume;
            if self.decay == 0 {
                if self.loop_flag {
                    self.decay = 15;
                }
            } else {
                self.decay -= 1;
            }
        } else {
            self.divider -= 1;
        }
    }

    fn output(&self) -> u8 {
        if self.constant {
            self.volume
        } else {
            self.decay
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Pulse {
    enabled: bool,
    duty: u8,
    duty_step: u8,
    timer_period: u16,
    timer: u16,
    length_counter: u8,
    length_halt: bool,
    sweep_enabled: bool,
    sweep_period: u8,
    sweep_negate: bool,
    sweep_shift: u8,
    sweep_reload: bool,
    sweep_divider: u8,
    env: Envelope,
}

impl Pulse {
    fn clock_timer(&mut self) {
        if self.timer == 0 {
            self.timer = self.timer_period;
            self.duty_step = (self.duty_step + 1) & 7;
        } else {
            self.timer -= 1;
        }
    }

    fn sweep_target(&self) -> i32 {
        let p = self.timer_period as i32;
        let delta = p >> self.sweep_shift;
        if self.sweep_negate {
            p - delta - 1
        } else {
            p + delta
        }
    }

    fn is_muted(&self) -> bool {
        if self.length_counter == 0 || !self.enabled {
            return true;
        }
        let target = self.sweep_target();
        self.timer_period < 8 || target > 0x7FF || target < 0
    }

    fn clock_sweep(&mut self) {
        let target = self.sweep_target();
        if self.sweep_divider == 0 && self.sweep_enabled && self.sweep_shift != 0 {
            if self.timer_period >= 8 && target <= 0x7FF && target >= 0 {
                self.timer_period = target as u16;
            }
        }
        if self.sweep_divider == 0 || self.sweep_reload {
            self.sweep_divider = self.sweep_period;
            self.sweep_reload = false;
        } else {
            self.sweep_divider -= 1;
        }
    }

    fn output(&self) -> u8 {
        if self.is_muted() {
            0
        } else {
            DUTY_TABLE[self.duty as usize][self.duty_step as usize] * self.env.output()
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Triangle {
    enabled: bool,
    timer_period: u16,
    timer: u16,
    step: u8,
    length_counter: u8,
    length_halt: bool,
    control: bool,
    linear_counter: u8,
    linear_reload_value: u8,
    linear_reload_flag: bool,
}

impl Triangle {
    fn clock_timer(&mut self) {
        if self.timer == 0 {
            self.timer = self.timer_period;
            if self.length_counter > 0 && self.linear_counter > 0 {
                self.step = (self.step + 1) & 31;
            }
        } else {
            self.timer -= 1;
        }
    }

    fn output(&self) -> u8 {
        if !self.enabled {
            0
        } else {
            TRIANGLE_SEQ[self.step as usize]
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Noise {
    enabled: bool,
    timer_period: u16,
    timer: u16,
    shift: u16,
    mode: bool,
    length_counter: u8,
    length_halt: bool,
    env: Envelope,
}

impl Noise {
    fn clock_timer(&mut self) {
        if self.timer == 0 {
            self.timer = self.timer_period.saturating_sub(1);
            let tap = if self.mode { 6 } else { 1 };
            let bit = (self.shift & 1) ^ ((self.shift >> tap) & 1);
            self.shift = (self.shift >> 1) | (bit << 14);
        } else {
            self.timer -= 1;
        }
    }

    fn output(&self) -> u8 {
        if !self.enabled || self.length_counter == 0 || (self.shift & 1) != 0 {
            0
        } else {
            self.env.output()
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Dmc {
    enabled: bool,
    irq_enable: bool,
    loop_flag: bool,
    timer_period: u16,
    timer: u16,
    sample_buffer: Option<u8>,
    bits_remaining: u8,
    shift_register: u8,
    output: u8,
    sample_addr: u16,
    current_addr: u16,
    /// $4013 写入的样本长度（字节数 = val*16+1），重启/循环时装入 bytes_remaining
    length_reg: u16,
    bytes_remaining: u16,
    need_byte: bool,
    dma_addr: u16,
    irq_pending: bool,
}

#[derive(Clone)]
pub struct Apu {
    pulse1: Pulse,
    pulse2: Pulse,
    triangle: Triangle,
    noise: Noise,
    dmc: Dmc,

    // 帧计数器
    mode5: bool,
    irq_inhibit: bool,
    /// 当前帧计数器位置；负数表示 $4017 写入后的复位延迟（-3 或 -4）
    frame_cycle: i32,
    frame_irq: bool,
    /// 送给 CPU 的 IRQ 线电平（比内部标志晚 1 个 CPU 周期可见：硬件里 APU 在 φ2 内
    /// 置位标志，而 CPU 对 IRQ 线的电平采样发生在同一 φ2 的稍早时刻）
    irq_out: bool,
    /// APU 分频相位：每个 CPU 周期翻转；为 true 时本周期时钟脉冲/噪声定时器
    apu_phase: bool,

    // 混音/重采样
    pub sample_rate: u32,
    sample_counter: f64,
    hp_prev_in: f32,
    hp_prev_out: f32,
    lp_out: f32,
    /// 输出的单声道采样（由上层取走）
    pub samples: Vec<f32>,
    /// 主音量（0.0 ~ 1.0）
    pub volume: f32,
    pub muted: bool,

    // 调试计数
    pub apu_cycles: u64,
}

impl Apu {
    pub fn new(sample_rate: u32) -> Self {
        Apu {
            pulse1: Pulse::default(),
            pulse2: Pulse::default(),
            triangle: Triangle::default(),
            noise: Noise {
                shift: 1,
                ..Noise::default()
            },
            dmc: Dmc {
                timer_period: DMC_RATES[0],
                ..Dmc::default()
            },
            mode5: false,
            irq_inhibit: false,
            frame_cycle: 0,
            frame_irq: false,
            irq_out: false,
            apu_phase: false,
            sample_rate: sample_rate.max(8000),
            sample_counter: 0.0,
            hp_prev_in: 0.0,
            hp_prev_out: 0.0,
            lp_out: 0.0,
            samples: Vec::with_capacity(4096),
            volume: 0.7,
            muted: false,
            apu_cycles: 0,
        }
    }

    pub fn reset(&mut self) {
        let sr = self.sample_rate;
        *self = Apu::new(sr);
    }

    // ---------------- 寄存器 ----------------
    pub fn write(&mut self, addr: u16, val: u8) {
        match addr {
            0x4000 => {
                let p = &mut self.pulse1;
                p.duty = (val >> 6) & 3;
                p.length_halt = val & 0x20 != 0;
                p.env.loop_flag = val & 0x20 != 0;
                p.env.constant = val & 0x10 != 0;
                p.env.volume = val & 0x0F;
            }
            0x4001 => {
                let p = &mut self.pulse1;
                p.sweep_enabled = val & 0x80 != 0;
                p.sweep_period = (val >> 4) & 7;
                p.sweep_negate = val & 0x08 != 0;
                p.sweep_shift = val & 0x07;
                p.sweep_reload = true;
            }
            0x4002 => {
                let p = &mut self.pulse1;
                p.timer_period = (p.timer_period & 0x0700) | val as u16;
            }
            0x4003 => {
                let p = &mut self.pulse1;
                p.timer_period = (p.timer_period & 0x00FF) | (((val & 7) as u16) << 8);
                if p.enabled {
                    p.length_counter = LENGTH_TABLE[(val >> 3) as usize];
                }
                p.duty_step = 0;
                p.env.start = true;
            }
            0x4004 => {
                let p = &mut self.pulse2;
                p.duty = (val >> 6) & 3;
                p.length_halt = val & 0x20 != 0;
                p.env.loop_flag = val & 0x20 != 0;
                p.env.constant = val & 0x10 != 0;
                p.env.volume = val & 0x0F;
            }
            0x4005 => {
                let p = &mut self.pulse2;
                p.sweep_enabled = val & 0x80 != 0;
                p.sweep_period = (val >> 4) & 7;
                p.sweep_negate = val & 0x08 != 0;
                p.sweep_shift = val & 0x07;
                p.sweep_reload = true;
            }
            0x4006 => {
                let p = &mut self.pulse2;
                p.timer_period = (p.timer_period & 0x0700) | val as u16;
            }
            0x4007 => {
                let p = &mut self.pulse2;
                p.timer_period = (p.timer_period & 0x00FF) | (((val & 7) as u16) << 8);
                if p.enabled {
                    p.length_counter = LENGTH_TABLE[(val >> 3) as usize];
                }
                p.duty_step = 0;
                p.env.start = true;
            }
            0x4008 => {
                let t = &mut self.triangle;
                t.control = val & 0x80 != 0;
                t.linear_reload_value = val & 0x7F;
                t.length_halt = val & 0x80 != 0;
            }
            0x400A => {
                let t = &mut self.triangle;
                t.timer_period = (t.timer_period & 0x0700) | val as u16;
            }
            0x400B => {
                let t = &mut self.triangle;
                t.timer_period = (t.timer_period & 0x00FF) | (((val & 7) as u16) << 8);
                if t.enabled {
                    t.length_counter = LENGTH_TABLE[(val >> 3) as usize];
                }
                t.linear_reload_flag = true;
            }
            0x400C => {
                let n = &mut self.noise;
                n.length_halt = val & 0x20 != 0;
                n.env.loop_flag = val & 0x20 != 0;
                n.env.constant = val & 0x10 != 0;
                n.env.volume = val & 0x0F;
            }
            0x400E => {
                let n = &mut self.noise;
                n.mode = val & 0x80 != 0;
                n.timer_period = NOISE_PERIODS[(val & 0x0F) as usize];
            }
            0x400F => {
                let n = &mut self.noise;
                if n.enabled {
                    n.length_counter = LENGTH_TABLE[(val >> 3) as usize];
                }
                n.env.start = true;
            }
            0x4010 => {
                let d = &mut self.dmc;
                d.irq_enable = val & 0x80 != 0;
                d.loop_flag = val & 0x40 != 0;
                d.timer_period = DMC_RATES[(val & 0x0F) as usize];
                if !d.irq_enable {
                    d.irq_pending = false;
                }
            }
            0x4011 => {
                self.dmc.output = val & 0x7F;
            }
            0x4012 => {
                self.dmc.sample_addr = ((val as u16) << 6) & 0xFFC0;
            }
            0x4013 => {
                self.dmc.length_reg = ((val as u16) << 4) | 1;
            }
            0x4015 => {
                self.pulse1.enabled = val & 0x01 != 0;
                if !self.pulse1.enabled {
                    self.pulse1.length_counter = 0;
                }
                self.pulse2.enabled = val & 0x02 != 0;
                if !self.pulse2.enabled {
                    self.pulse2.length_counter = 0;
                }
                self.triangle.enabled = val & 0x04 != 0;
                if !self.triangle.enabled {
                    self.triangle.length_counter = 0;
                }
                self.noise.enabled = val & 0x08 != 0;
                if !self.noise.enabled {
                    self.noise.length_counter = 0;
                }
                self.dmc.enabled = val & 0x10 != 0;
                if !self.dmc.enabled {
                    self.dmc.bytes_remaining = 0;
                    self.dmc.need_byte = false;
                    self.dmc.bits_remaining = 0;
                    self.dmc.sample_buffer = None;
                } else if self.dmc.bytes_remaining == 0 {
                    // 仅在上一段样本已结束/未在播放时重启
                    self.dmc.current_addr = 0xC000 | self.dmc.sample_addr;
                    self.dmc.bytes_remaining = self.dmc.length_reg;
                }
                self.dmc.irq_pending = false;
                self.dmc_update_request();
            }
            0x4017 => {
                self.mode5 = val & 0x80 != 0;
                self.irq_inhibit = val & 0x40 != 0;
                if self.irq_inhibit {
                    self.frame_irq = false;
                }
                // 复位延迟 3 或 4 个 CPU 周期（由 APU 分频相位决定）
                let delay = if self.apu_phase { 4 } else { 3 };
                if self.mode5 {
                    // 立即时钟一次 quarter + half
                    self.clock_quarter();
                    self.clock_half();
                }
                self.frame_cycle = -delay;
            }
            _ => {}
        }
    }

    pub fn read_status(&mut self) -> u8 {
        let mut v = 0u8;
        if self.pulse1.length_counter > 0 {
            v |= 0x01;
        }
        if self.pulse2.length_counter > 0 {
            v |= 0x02;
        }
        if self.triangle.length_counter > 0 {
            v |= 0x04;
        }
        if self.noise.length_counter > 0 {
            v |= 0x08;
        }
        if self.dmc.bytes_remaining > 0 || self.dmc.bits_remaining > 0 {
            v |= 0x10;
        }
        if self.frame_irq {
            v |= 0x40;
        }
        if self.dmc.irq_pending {
            v |= 0x80;
        }
        self.frame_irq = false;
        v
    }

    pub fn irq_line(&self) -> bool {
        self.irq_out
    }

    #[inline]
    fn dmc_update_request(&mut self) {
        let d = &mut self.dmc;
        if d.enabled && d.sample_buffer.is_none() && d.bytes_remaining > 0 && !d.need_byte {
            d.need_byte = true;
            d.dma_addr = d.current_addr;
        }
    }

    /// 由总线在 CPU 读周期调用：如果需要取 DMC 字节，返回要读取的 CPU 地址。
    pub fn take_dmc_request(&mut self) -> Option<u16> {
        if self.dmc.need_byte && self.dmc.enabled && self.dmc.bytes_remaining > 0 {
            self.dmc.need_byte = false;
            Some(self.dmc.dma_addr)
        } else {
            self.dmc.need_byte = false;
            None
        }
    }

    pub fn fill_dmc(&mut self, byte: u8) {
        let d = &mut self.dmc;
        d.need_byte = false;
        d.sample_buffer = Some(byte);
        d.current_addr = d.current_addr.wrapping_add(1);
        if d.bytes_remaining > 0 {
            d.bytes_remaining -= 1;
        }
        if d.bytes_remaining == 0 {
            if d.loop_flag {
                d.current_addr = 0xC000 | d.sample_addr;
                d.bytes_remaining = d.length_reg;
            } else if d.irq_enable {
                d.irq_pending = true;
            }
        }
        self.dmc_update_request();
    }

    // ---------------- 时钟 ----------------
    fn clock_quarter(&mut self) {
        self.pulse1.env.clock();
        self.pulse2.env.clock();
        self.noise.env.clock();
        let t = &mut self.triangle;
        if t.linear_reload_flag {
            t.linear_counter = t.linear_reload_value;
        } else if t.linear_counter > 0 {
            t.linear_counter -= 1;
        }
        if !t.control {
            t.linear_reload_flag = false;
        }
    }

    fn clock_half(&mut self) {
        if !self.pulse1.length_halt && self.pulse1.length_counter > 0 {
            self.pulse1.length_counter -= 1;
        }
        if !self.pulse2.length_halt && self.pulse2.length_counter > 0 {
            self.pulse2.length_counter -= 1;
        }
        if !self.triangle.length_halt && self.triangle.length_counter > 0 {
            self.triangle.length_counter -= 1;
        }
        if !self.noise.length_halt && self.noise.length_counter > 0 {
            self.noise.length_counter -= 1;
        }
        self.pulse1.clock_sweep();
        self.pulse2.clock_sweep();
    }

    fn clock_frame_counter(&mut self) {
        self.frame_cycle += 1;
        let mut quarter = false;
        let mut half = false;
        if self.mode5 {
            if FC_M1_QUARTER.contains(&self.frame_cycle) {
                quarter = true;
            }
            if FC_M1_HALF.contains(&self.frame_cycle) {
                half = true;
            }
            if self.frame_cycle >= FC_M1_LEN {
                self.frame_cycle = 0;
            }
        } else {
            if FC_QUARTER.contains(&self.frame_cycle) {
                quarter = true;
            }
            if FC_HALF.contains(&self.frame_cycle) {
                half = true;
            }
            if (FC_IRQ_AT..=FC_M0_LEN).contains(&self.frame_cycle) && !self.irq_inhibit {
                // 帧 IRQ 标志在回绕前连续 3 个 CPU 周期被置位（读 $4015 清除后可能再次置位）
                self.frame_irq = true;
            }
            if self.frame_cycle >= FC_M0_LEN {
                self.frame_cycle = 0;
            }
        }
        if quarter {
            self.clock_quarter();
        }
        if half {
            self.clock_half();
        }
    }

    fn dmc_tick(&mut self) {
        let d = &mut self.dmc;
        if d.timer == 0 {
            d.timer = d.timer_period.saturating_sub(1);
            if d.bits_remaining == 0 {
                if let Some(b) = d.sample_buffer.take() {
                    d.shift_register = b;
                    d.bits_remaining = 8;
                }
            }
            if d.bits_remaining > 0 {
                if d.shift_register & 1 != 0 {
                    if d.output <= 125 {
                        d.output += 2;
                    }
                } else if d.output >= 2 {
                    d.output -= 2;
                }
                d.shift_register >>= 1;
                d.bits_remaining -= 1;
                // 8 位播完后同一个 tick 立即从缓冲区装载下一字节（不留状态位掉 0 的空隙）
                if d.bits_remaining == 0 {
                    if let Some(b) = d.sample_buffer.take() {
                        d.shift_register = b;
                        d.bits_remaining = 8;
                    }
                }
            }
        } else {
            d.timer -= 1;
        }
    }

    #[inline]
    fn mix(&self) -> f32 {
        let p1 = self.pulse1.output() as f32;
        let p2 = self.pulse2.output() as f32;
        let pulse_sum = p1 + p2;
        let pulse_out = if pulse_sum > 0.0 {
            95.88 / (8128.0 / pulse_sum + 100.0)
        } else {
            0.0
        };
        let t = self.triangle.output() as f32 / 8227.0;
        let n = self.noise.output() as f32 / 12241.0;
        let d = if self.dmc.enabled {
            (self.dmc.output & 0x7F) as f32
        } else {
            0.0
        } / 22638.0;
        let tnd_sum = t + n + d;
        let tnd_out = if tnd_sum > 0.0 {
            159.79 / (1.0 / tnd_sum + 100.0)
        } else {
            0.0
        };
        pulse_out + tnd_out
    }

    /// 推进一个 CPU 周期：帧计数器、DMC 与三角每周期推进，脉冲/噪声每两周期推进一次，
    /// 并按采样率重采样输出。
    pub fn tick_cpu(&mut self) {
        self.apu_cycles += 1;
        // CPU 对 IRQ 线的采样点早于本周期内 APU 置位标志的时刻：先把上一周期末尾的
        // IRQ 状态锁存给 CPU，再推进 APU 逻辑
        self.irq_out = self.frame_irq || self.dmc.irq_pending;

        // 帧计数器
        self.clock_frame_counter();

        // 三角与 DMC 定时器：每个 CPU 周期
        self.triangle.clock_timer();
        self.dmc_tick();

        // 脉冲与噪声定时器：每两个 CPU 周期（一个 APU 周期）
        self.apu_phase = !self.apu_phase;
        if self.apu_phase {
            self.pulse1.clock_timer();
            self.pulse2.clock_timer();
            self.noise.clock_timer();
        }

        self.dmc_update_request();

        // 重采样
        let inc = self.sample_rate as f64 / CPU_CLOCK;
        self.sample_counter += inc;
        if self.sample_counter >= 1.0 {
            self.sample_counter -= 1.0;
            let mut s = self.mix();
            // 高通（去直流，~90Hz）
            let hp = 0.996 * (self.hp_prev_out + s - self.hp_prev_in);
            self.hp_prev_in = s;
            self.hp_prev_out = hp;
            s = hp;
            // 低通（柔化高频毛刺）
            self.lp_out += 0.25 * (s - self.lp_out);
            let out = if self.muted { 0.0 } else { self.lp_out * self.volume };
            self.samples.push(out);
        }
    }
}