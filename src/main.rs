//! RustFC —— 纯 Rust + CPU 软件渲染的 FC/NES 模拟器。
//!
//! 用法：
//!   rustfc [rom.nes]                  启动图形界面
//!   rustfc --headless rom.nes --frames 120 --shot out.png
//!   rustfc --nestest roms/test/nestest.nes roms/test/nestest.log
//!   rustfc --test rom.nes             运行 blargg 风格测试 ROM（$6000 状态字）

use std::io::Write;
use std::path::Path;

use rustfc::cart::Cart;
use rustfc::nes::Nes;

const APP_NAME: &str = "RustFC";
const APP_VERSION: &str = "0.1.0";

struct Args {
    rom: Option<String>,
    headless: bool,
    frames: u32,
    shot: Option<String>,
    nestest: Option<String>,
    blargg: bool,
    scale: u32,
    fullscreen: bool,
    mute: bool,
    show_help: bool,
    show_version: bool,
    trace: usize,
    debug: bool,
}

fn parse_args() -> Args {
    let mut a = Args {
        rom: None,
        headless: false,
        frames: 60,
        shot: None,
        nestest: None,
        blargg: false,
        scale: 3,
        fullscreen: false,
        mute: false,
        show_help: false,
        show_version: false,
        trace: 0,
        debug: false,
    };
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    let mut nestest_rom_or_log = Vec::new();
    while i < raw.len() {
        let s = &raw[i];
        match s.as_str() {
            "--headless" => a.headless = true,
            "--test" => {
                a.headless = true;
                a.blargg = true;
            }
            "--nestest" => {
                a.headless = true;
                // 其后最多两个位置参数：rom 与 log（顺序任意，扩展名区分）
                while i + 1 < raw.len() && !raw[i + 1].starts_with("--") {
                    i += 1;
                    nestest_rom_or_log.push(raw[i].clone());
                }
                for p in &nestest_rom_or_log {
                    if p.ends_with(".log") || p.ends_with(".txt") {
                        a.nestest = Some(p.clone());
                    } else {
                        a.rom = Some(p.clone());
                    }
                }
            }
            "--frames" => {
                i += 1;
                if i < raw.len() {
                    a.frames = raw[i].parse().unwrap_or(60);
                }
            }
            "--shot" => {
                i += 1;
                if i < raw.len() {
                    a.shot = Some(raw[i].clone());
                }
            }
            "--scale" => {
                i += 1;
                if i < raw.len() {
                    a.scale = raw[i].parse().unwrap_or(3).clamp(1, 8);
                }
            }
            "--fullscreen" => a.fullscreen = true,
            "--trace" => {
                a.headless = true;
                i += 1;
                if i < raw.len() {
                    a.trace = raw[i].parse().unwrap_or(100);
                }
            }
            "--mute" => a.mute = true,
            "--debug" => a.debug = true,
            "-h" | "--help" => a.show_help = true,
            "-V" | "--version" => a.show_version = true,
            other => {
                if !other.starts_with("--") && a.rom.is_none() {
                    a.rom = Some(other.to_string());
                }
            }
        }
        i += 1;
    }
    a
}

fn print_help() {
    println!(
        r#"{APP_NAME} {APP_VERSION} —— 纯 Rust + CPU 软件渲染的 FC/NES 模拟器

用法:
  rustfc [rom.nes] [选项]            启动窗口运行游戏（不带 ROM 时显示内置 ROM 选择界面）
  rustfc --headless rom.nes --frames N --shot out.png --scale 3
  rustfc --nestest roms/test/nestest.nes roms/test/nestest.log
  rustfc --test rom.nes              运行 blargg 风格测试 ROM 并打印 $6000 状态

窗口快捷键:
  W A S D / 方向键    十字键
  J 或 Z              A 键
  K 或 X              B 键
  Enter               Start
  Right Shift / C     Select
  P                   暂停 / 继续
  F1                  显示 / 隐藏按键提示
  F2                  复位
  F3 / F4             音量 - / +
  F5 / F9             即时存档 / 读档
  F6                  静音
  F7 / F8             减速 / 加速
  F11                 全屏切换
  F12                 截图（保存到 shots/ 目录）
  Esc                 退出
  鼠标拖放 .nes 文件到窗口即可直接载入

手柄（gilrs / XInput 兼容手柄，即插即用，可与键盘同时使用）:
  十字键 / 左摇杆    十字键
  A(South) / B(East) NES A / B
  Start / Select     START / SELECT
  Start + Select     复位
  ROM 选择界面：十字键/左摇杆上下选择，A 或 Start 载入当前 ROM
"#,
        APP_NAME = APP_NAME,
        APP_VERSION = APP_VERSION
    );
}

fn load_rom(path: &str, sample_rate: u32) -> Result<Nes, String> {
    let data = std::fs::read(path).map_err(|e| format!("读取 ROM 失败: {} ({})", path, e))?;
    let cart = Cart::load(&data, path)?;
    Ok(Nes::new(cart, sample_rate))
}

fn save_png(path: &str, frame: &[u32], width: u32, height: u32) -> std::io::Result<()> {
    if let Some(parent) = Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let file = std::fs::File::create(path)?;
    let w = std::io::BufWriter::new(file);
    let mut encoder = png::Encoder::new(w, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder
        .write_header()
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))?;
    let mut data = Vec::with_capacity((width * height * 4) as usize);
    for &px in frame {
        data.push((px >> 16) as u8);
        data.push((px >> 8) as u8);
        data.push(px as u8);
        data.push(255);
    }
    writer
        .write_image_data(&data)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))?;
    Ok(())
}

fn headless_run(args: &Args) -> i32 {
    let Some(rom) = &args.rom else {
        eprintln!("缺少 ROM 路径");
        return 2;
    };
    let mut nes = match load_rom(rom, 44100) {
        Ok(n) => n,
        Err(e) => {
            eprintln!("{}", e);
            return 2;
        }
    };
    let info = format!(
        "[RustFC] ROM={} mapper={}({}) PRG={}KB CHR={}KB mirroring={}",
        rom,
        nes.bus.cart.mapper,
        nes.bus.cart.mapper_name(),
        nes.bus.cart.rom.len() / 1024,
        nes.bus.cart.chr.len() / 1024,
        nes.bus.cart.mirroring
    );
    println!("{}", info);

    if args.trace > 0 {
        for i in 0..args.trace {
            println!(
                "{:6} PC:{:04X} A:{:02X} X:{:02X} Y:{:02X} P:{:02X} SP:{:02X} CYC:{}",
                i,
                nes.cpu.pc,
                nes.cpu.a,
                nes.cpu.x,
                nes.cpu.y,
                nes.cpu.p & 0xEF,
                nes.cpu.sp,
                nes.cpu.cycles
            );
            nes.step();
            nes.bus.apu.samples.clear();
        }
        return 0;
    }

    let mut cycles = 0u64;
    let mut frames = args.frames.max(1);
    if args.blargg {
        // 最多跑 60 秒虚拟时间（ppu_read_buffer 等长测试需要超过 1200 帧）
        frames = args.frames.max(3600);
    }
    let mut done_frame = 0u32;
    let mut blargg_inited = false;
    for f in 0..frames {
        let c = nes.run_frame();
        cycles += c as u64;
        nes.bus.apu.samples.clear();
        done_frame = f + 1;
        if args.blargg {
            // blargg 新框架协议：初始化后 $6001-$6003 = DE B0 61 且 $6000 = 0x80（运行中），
            // 测试结束时向 $6000 写入结果码（0 = 通过）。
            let ram = &nes.bus.cart.prg_ram;
            if ram[1] == 0xDE && ram[2] == 0xB0 && ram[3] == 0x61 {
                blargg_inited = true;
            }
            if blargg_inited && ram[0] != 0x80 {
                break;
            }
        }
    }

    if args.blargg {
        let ram = &nes.bus.cart.prg_ram;
        let status = ram[0];
        let text: String = ram[4..0x1000.min(ram.len())]
            .split(|&b| b == 0)
            .next()
            .unwrap_or(&[])
            .iter()
            .map(|&b| {
                if b == b'\n' {
                    '\n'
                } else if b == b'\r' {
                    ' '
                } else if (0x20..0x7F).contains(&b) {
                    b as char
                } else {
                    ' '
                }
            })
            .collect();
        println!("[RustFC] RAM6000={:02X?} frames={}", &ram[0..8], done_frame);
        println!("[RustFC] 输出文本: {}", text.replace('\n', " / "));
        println!("status=0x{:02X} frames={}", status, done_frame);
        println!("{}", text.trim());
        // 通过判定：文本包含 Passed，或结果码为 0 且文本不含 Failed
        let pass = text.contains("Passed") || (status == 0x00 && !text.contains("Failed") && done_frame < frames);
        return if pass { 0 } else { 1 };
    }

    if let Some(shot) = &args.shot {
        match save_png(shot, &nes.bus.ppu.frame_buf, 256, 240) {
            Ok(_) => println!("[RustFC] 截图已保存: {}", shot),
            Err(e) => eprintln!("保存截图失败: {}", e),
        }
    }
    println!(
        "[RustFC] frames={} cpu_cycles={} avg_cycles/frame={:.1} pc=0x{:04X} ppu[ctrl={:02X} mask={:02X} status={:02X} sl={} dot={}] nmi={} irq={}",
        done_frame,
        cycles,
        cycles as f64 / done_frame.max(1) as f64,
        nes.cpu.pc,
        nes.bus.ppu.ctrl,
        nes.bus.ppu.mask,
        nes.bus.ppu.status,
        nes.bus.ppu.scanline,
        nes.bus.ppu.dot,
        nes.cpu.nmi_count,
        nes.cpu.irq_count
    );
    if args.debug {
        let hex = |v: &[u8]| -> String { v.iter().map(|b| format!("{:02X}", b)).collect::<Vec<_>>().join(" ") };
        println!("[debug] palette: {}", hex(&nes.bus.ppu.palette));
        println!("[debug] vram[0..64]: {}", hex(&nes.bus.ppu.vram[0..64]));
        println!("[debug] chr[0..32]: {}", hex(&nes.bus.cart.chr[0..32]));
        println!(
            "[debug] m1[ctrl={:02X} chr0={:02X} chr1={:02X} prg={:02X} mirror={}] ram10={:02X} ram11={:02X} ram15={:02X} ram19={:02X}",
            nes.bus.cart.m1_control,
            nes.bus.cart.m1_chr0,
            nes.bus.cart.m1_chr1,
            nes.bus.cart.m1_prg,
            nes.bus.cart.mirroring,
            nes.bus.ram[0x10],
            nes.bus.ram[0x11],
            nes.bus.ram[0x15],
            nes.bus.ram[0x19]
        );
    }
    0
}

fn parse_nestest_line(line: &str) -> Option<(u16, u8, u8, u8, u8, u8, u64)> {
    // 例: C000  4C F5 C5  JMP $C5F5                       A:00 X:00 Y:00 P:24 SP:FD PPU:  0, 21 CYC:7
    let line = line.trim();
    if line.len() < 4 {
        return None;
    }
    let pc = u16::from_str_radix(&line[0..4], 16).ok()?;
    let find = |key: &str| -> Option<&str> {
        line.find(key).map(|i| &line[i + key.len()..])
    };
    let hex2 = |s: &str| -> Option<u8> { u8::from_str_radix(s.get(0..2)?, 16).ok() };
    let a = hex2(find("A:")?)?;
    let x = hex2(find("X:")?)?;
    let y = hex2(find("Y:")?)?;
    let p = hex2(find("P:")?)?;
    let sp = hex2(find("SP:")?)?;
    let cyc_s = find("CYC:")?;
    let cyc: u64 = cyc_s
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()?;
    Some((pc, a, x, y, p, sp, cyc))
}

fn nestest_run(args: &Args) -> i32 {
    let rom = args
        .rom
        .clone()
        .unwrap_or_else(|| "roms/test/nestest.nes".to_string());
    let log_path = args
        .nestest
        .clone()
        .unwrap_or_else(|| "roms/test/nestest.log".to_string());
    let data = match std::fs::read(&rom) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("读取 {} 失败: {}", rom, e);
            return 2;
        }
    };
    let cart = match Cart::load(&data, &rom) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{}", e);
            return 2;
        }
    };
    let log_text = match std::fs::read_to_string(&log_path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("读取 {} 失败: {}", log_path, e);
            return 2;
        }
    };
    let golden: Vec<(u16, u8, u8, u8, u8, u8, u64)> = log_text
        .lines()
        .filter_map(parse_nestest_line)
        .collect();
    println!("[nestest] golden lines = {}", golden.len());

    let mut nes = Nes::new(cart, 44100);
    // nestest 自动运行入口：PC=0xC000，寄存器为复位值，CYC 从 7 开始
    nes.cpu.pc = 0xC000;
    nes.cpu.a = 0;
    nes.cpu.x = 0;
    nes.cpu.y = 0;
    nes.cpu.sp = 0xFD;
    nes.cpu.p = 0x24;
    nes.cpu.cycles = 7;
    nes.cpu.nmi_pending = false;
    nes.cpu.irq_pending = false;
    nes.cpu.irq_line = false;
    nes.bus.ppu.reset();
    nes.bus.apu.reset();
    nes.total_cycles = 0;
    // 关掉 APU IRQ 影响（nestest 会写 $4017 关闭帧 IRQ）
    for (i, &(pc, a, x, y, p, sp, cyc)) in golden.iter().enumerate() {
        let got = (
            nes.cpu.pc,
            nes.cpu.a,
            nes.cpu.x,
            nes.cpu.y,
            nes.cpu.p & !0x10 & 0xFF,
            nes.cpu.sp,
            nes.cpu.cycles,
        );
        let want = (pc, a, x, y, p & !0x10, sp, cyc);
        if got != want {
            println!(
                "[nestest] 第 {} 条指令不一致 (golden line {}):",
                i + 1,
                i + 1
            );
            println!(
                "  期望: PC:{:04X} A:{:02X} X:{:02X} Y:{:02X} P:{:02X} SP:{:02X} CYC:{}",
                want.0, want.1, want.2, want.3, want.4, want.5, want.6
            );
            println!(
                "  实际: PC:{:04X} A:{:02X} X:{:02X} Y:{:02X} P:{:02X} SP:{:02X} CYC:{}",
                got.0, got.1, got.2, got.3, got.4, got.5, got.6
            );
            // 打印上下文
            let from = i.saturating_sub(4);
            for (j, g) in golden.iter().enumerate().take(i + 1).skip(from) {
                println!("    golden[{}] {:04X} A:{:02X} X:{:02X} Y:{:02X} P:{:02X} SP:{:02X} CYC:{}", j + 1, g.0, g.1, g.2, g.3, g.4, g.5, g.6);
            }
            return 1;
        }
        if i + 1 == golden.len() {
            break;
        }
        nes.cpu.step(&mut nes.bus);
        nes.bus.apu.samples.clear();
    }
    println!(
        "[nestest] 通过！{} 条指令全部与 golden log 一致（PC/A/X/Y/P/SP/CYC）",
        golden.len()
    );
    0
}

fn main() {
    let args = parse_args();
    if args.show_help {
        print_help();
        return;
    }
    if args.show_version {
        println!("{} {}", APP_NAME, APP_VERSION);
        return;
    }
    if args.headless {
        let code = if args.nestest.is_some() {
            nestest_run(&args)
        } else {
            headless_run(&args)
        };
        std::io::stdout().flush().ok();
        std::process::exit(code);
    }
    // 图形界面
    let opts = rustfc::gui::GuiOptions {
        rom: args.rom.clone(),
        scale: args.scale,
        fullscreen: args.fullscreen,
        mute: args.mute,
    };
    if let Err(e) = rustfc::gui::run(opts) {
        eprintln!("{}", e);
        std::process::exit(1);
    }
}