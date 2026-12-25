//! 图形界面：winit 0.30 窗口 + softbuffer 0.4 的纯 CPU 软件渲染。
//!
//! - 画面：256×240 帧缓冲按整数倍最近邻放大、居中，四周黑边。
//! - 无参数启动时显示内置 ROM 选择界面（5×7 点阵字，仅 ASCII）。
//! - 支持键盘与手柄操作（gilrs / XInput 兼容手柄，即插即用）、拖放 .nes、即时存档/读档、截图、全屏、音量/静音、变速、暂停。

use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use softbuffer::{Context, Surface};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, KeyEvent, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Fullscreen, Window, WindowId};

use crate::audio::AudioOutput;
use crate::cart::Cart;
use crate::nes::{Controller, Nes};
use crate::pad::{pad_action, Gamepads, PadAction};
use crate::state::{load_state, save_state};

const W: usize = 256;
const H: usize = 240;
const APP_TITLE: &str = "RustFC 0.1.0 — FC/NES 模拟器（Rust + CPU 软件渲染）";
const SPEEDS: [f32; 5] = [0.25, 0.5, 1.0, 2.0, 4.0];
const SPEED_NAMES: [&str; 5] = ["0.25x", "0.5x", "1x", "2x", "4x"];

/// 5×7 点阵字体（ASCII 0x20..=0x7E），每字符 5 列，每列 bit0 为最上一行。
#[rustfmt::skip]
const FONT5X7: [[u8; 5]; 95] = [
    [0x00,0x00,0x00,0x00,0x00], // ' '
    [0x00,0x00,0x5F,0x00,0x00], // !
    [0x00,0x07,0x00,0x07,0x00], // "
    [0x14,0x7F,0x14,0x7F,0x14], // #
    [0x24,0x2A,0x7F,0x2A,0x12], // $
    [0x23,0x13,0x08,0x64,0x62], // %
    [0x36,0x49,0x55,0x22,0x50], // &
    [0x00,0x05,0x03,0x00,0x00], // '
    [0x00,0x1C,0x22,0x41,0x00], // (
    [0x00,0x41,0x22,0x1C,0x00], // )
    [0x14,0x08,0x3E,0x08,0x14], // *
    [0x08,0x08,0x3E,0x08,0x08], // +
    [0x00,0x50,0x30,0x00,0x00], // ,
    [0x08,0x08,0x08,0x08,0x08], // -
    [0x00,0x60,0x60,0x00,0x00], // .
    [0x20,0x10,0x08,0x04,0x02], // /
    [0x3E,0x51,0x49,0x45,0x3E], // 0
    [0x00,0x42,0x7F,0x40,0x00], // 1
    [0x42,0x61,0x51,0x49,0x46], // 2
    [0x21,0x41,0x45,0x4B,0x31], // 3
    [0x18,0x14,0x12,0x7F,0x10], // 4
    [0x27,0x45,0x45,0x45,0x39], // 5
    [0x3C,0x4A,0x49,0x49,0x30], // 6
    [0x01,0x71,0x09,0x05,0x03], // 7
    [0x36,0x49,0x49,0x49,0x36], // 8
    [0x06,0x49,0x49,0x29,0x1E], // 9
    [0x00,0x36,0x36,0x00,0x00], // :
    [0x00,0x56,0x36,0x00,0x00], // ;
    [0x08,0x14,0x22,0x41,0x00], // <
    [0x14,0x14,0x14,0x14,0x14], // =
    [0x00,0x41,0x22,0x14,0x08], // >
    [0x02,0x01,0x51,0x09,0x06], // ?
    [0x32,0x49,0x79,0x41,0x3E], // @
    [0x7E,0x11,0x11,0x11,0x7E], // A
    [0x7F,0x49,0x49,0x49,0x36], // B
    [0x3E,0x41,0x41,0x41,0x22], // C
    [0x7F,0x41,0x41,0x22,0x1C], // D
    [0x7F,0x49,0x49,0x49,0x41], // E
    [0x7F,0x09,0x09,0x09,0x01], // F
    [0x3E,0x41,0x49,0x49,0x7A], // G
    [0x7F,0x08,0x08,0x08,0x7F], // H
    [0x00,0x41,0x7F,0x41,0x00], // I
    [0x20,0x40,0x41,0x3F,0x01], // J
    [0x7F,0x08,0x14,0x22,0x41], // K
    [0x7F,0x40,0x40,0x40,0x40], // L
    [0x7F,0x02,0x0C,0x02,0x7F], // M
    [0x7F,0x04,0x08,0x10,0x7F], // N
    [0x3E,0x41,0x41,0x41,0x3E], // O
    [0x7F,0x09,0x09,0x09,0x06], // P
    [0x3E,0x41,0x51,0x21,0x5E], // Q
    [0x7F,0x09,0x19,0x29,0x46], // R
    [0x46,0x49,0x49,0x49,0x31], // S
    [0x01,0x01,0x7F,0x01,0x01], // T
    [0x3F,0x40,0x40,0x40,0x3F], // U
    [0x1F,0x20,0x40,0x20,0x1F], // V
    [0x3F,0x40,0x38,0x40,0x3F], // W
    [0x63,0x14,0x08,0x14,0x63], // X
    [0x07,0x08,0x70,0x08,0x07], // Y
    [0x61,0x51,0x49,0x45,0x43], // Z
    [0x00,0x7F,0x41,0x41,0x00], // [
    [0x02,0x04,0x08,0x10,0x20], // backslash
    [0x00,0x41,0x41,0x7F,0x00], // ]
    [0x04,0x02,0x01,0x02,0x04], // ^
    [0x40,0x40,0x40,0x40,0x40], // _
    [0x00,0x01,0x02,0x04,0x00], // `
    [0x20,0x54,0x54,0x54,0x78], // a
    [0x7F,0x48,0x44,0x44,0x38], // b
    [0x38,0x44,0x44,0x44,0x20], // c
    [0x38,0x44,0x44,0x48,0x7F], // d
    [0x38,0x54,0x54,0x54,0x18], // e
    [0x08,0x7E,0x09,0x01,0x02], // f
    [0x0C,0x52,0x52,0x52,0x3E], // g
    [0x7F,0x08,0x04,0x04,0x78], // h
    [0x00,0x44,0x7D,0x40,0x00], // i
    [0x20,0x40,0x44,0x3D,0x00], // j
    [0x7F,0x10,0x28,0x44,0x00], // k
    [0x00,0x41,0x7F,0x40,0x00], // l
    [0x7C,0x04,0x18,0x04,0x78], // m
    [0x7C,0x08,0x04,0x04,0x78], // n
    [0x38,0x44,0x44,0x44,0x38], // o
    [0x7C,0x14,0x14,0x14,0x08], // p
    [0x08,0x14,0x14,0x18,0x7C], // q
    [0x7C,0x08,0x04,0x04,0x08], // r
    [0x48,0x54,0x54,0x54,0x20], // s
    [0x04,0x3F,0x44,0x40,0x20], // t
    [0x3C,0x40,0x40,0x20,0x7C], // u
    [0x1C,0x20,0x40,0x20,0x1C], // v
    [0x3C,0x40,0x30,0x40,0x3C], // w
    [0x44,0x28,0x10,0x28,0x44], // x
    [0x0C,0x50,0x50,0x50,0x3C], // y
    [0x44,0x64,0x54,0x4C,0x44], // z
    [0x00,0x08,0x36,0x41,0x00], // {
    [0x00,0x00,0x7F,0x00,0x00], // |
    [0x00,0x41,0x36,0x08,0x00], // }
    [0x08,0x04,0x08,0x10,0x08], // ~
];

fn font_glyph(c: char) -> &'static [u8; 5] {
    let idx = c as u32;
    if (0x20..=0x7E).contains(&idx) {
        &FONT5X7[(idx - 0x20) as usize]
    } else {
        &FONT5X7[0]
    }
}

fn fill_rect(canvas: &mut [u32], x: i32, y: i32, w: i32, h: i32, color: u32) {
    for yy in y..y + h {
        if yy < 0 || yy >= H as i32 {
            continue;
        }
        for xx in x..x + w {
            if xx < 0 || xx >= W as i32 {
                continue;
            }
            canvas[yy as usize * W + xx as usize] = color;
        }
    }
}

/// 在 256×240 画布上绘制 ASCII 文本。返回文本宽度（像素）。
fn draw_text(canvas: &mut [u32], x: i32, y: i32, text: &str, color: u32, scale: i32) -> i32 {
    let mut cx = x;
    for ch in text.chars() {
        let g = font_glyph(ch);
        for (col, &bits) in g.iter().enumerate() {
            for row in 0..7 {
                if bits & (1 << row) != 0 {
                    fill_rect(canvas, cx + col as i32 * scale, y + row as i32 * scale, scale, scale, color);
                }
            }
        }
        cx += 6 * scale;
    }
    cx - x
}

fn text_width(text: &str, scale: i32) -> i32 {
    text.chars().count() as i32 * 6 * scale - scale
}

fn draw_text_centered(canvas: &mut [u32], y: i32, text: &str, color: u32, scale: i32) {
    let w = text_width(text, scale);
    draw_text(canvas, (W as i32 - w) / 2, y, text, color, scale);
}

pub struct GuiOptions {
    pub rom: Option<String>,
    pub scale: u32,
    pub fullscreen: bool,
    pub mute: bool,
}

struct Layout {
    scale: i32,
    x0: i32,
    y0: i32,
}

struct App {
    opts: GuiOptions,
    window: Option<Arc<Window>>,
    _ctx: Option<Context<Arc<Window>>>,
    surf: Option<Surface<Arc<Window>, Arc<Window>>>,
    nes: Option<Nes>,
    rom_path: Option<String>,
    /// 因手柄断开而退回 ROM 列表时，自动续存了进度的 ROM 路径；重选该 ROM 时自动读回
    pending_resume: Option<String>,
    rom_list: Vec<(String, String)>,
    sel: usize,
    list_start: usize,
    audio: Option<AudioOutput>,
    paused: bool,
    speed_idx: usize,
    show_help: bool,
    osd: Option<(String, Instant)>,
    last_time: Instant,
    canvas: Vec<u32>,
    held: Vec<KeyCode>,
    /// 手柄子系统（gilrs，热插拔）
    pad: Gamepads,
    /// 上一帧的手柄按键位（用于选择界面与组合键的边沿检测）
    pad_prev: u8,
    layout: Layout,
    cursor: (f64, f64),
    last_click: Option<(usize, Instant)>,
}

impl App {
    fn new(opts: GuiOptions) -> Self {
        App {
            opts,
            window: None,
            _ctx: None,
            surf: None,
            nes: None,
            rom_path: None,
            pending_resume: None,
            rom_list: Vec::new(),
            sel: 0,
            list_start: 0,
            audio: None,
            paused: false,
            speed_idx: 2,
            show_help: false,
            osd: None,
            last_time: Instant::now(),
            canvas: vec![0u32; W * H],
            held: Vec::new(),
            pad: Gamepads::new(),
            pad_prev: 0,
            layout: Layout { scale: 1, x0: 0, y0: 0 },
            cursor: (0.0, 0.0),
            last_click: None,
        }
    }

    fn speed(&self) -> f32 {
        SPEEDS[self.speed_idx]
    }

    fn set_osd(&mut self, msg: impl Into<String>) {
        self.osd = Some((msg.into(), Instant::now()));
    }

    fn scan_roms(&mut self) {
        self.rom_list.clear();
        let mut dirs = vec![PathBuf::from("roms/games"), PathBuf::from("roms")];
        // 程序所在目录
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                dirs.push(dir.join("roms"));
                dirs.push(dir.join("roms/games"));
            }
        }
        let mut seen = std::collections::HashSet::new();
        for d in dirs {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            let mut files: Vec<PathBuf> = rd
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| {
                    p.extension()
                        .map(|x| x.to_string_lossy().eq_ignore_ascii_case("nes"))
                        .unwrap_or(false)
                })
                .collect();
            files.sort();
            for p in files {
                if seen.insert(p.clone()) {
                    let name = p
                        .file_stem()
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or_default();
                    self.rom_list.push((name, p.to_string_lossy().to_string()));
                }
            }
        }
    }

    fn update_title(&self) {
        if let Some(w) = &self.window {
            let t = match (&self.nes, &self.rom_path) {
                (Some(_), Some(p)) => {
                    let name = std::path::Path::new(p)
                        .file_name()
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let mut t = format!("{} — {} — P 暂停 | F1 帮助 | O 选择 ROM", APP_TITLE, name);
                    if self.paused {
                        t.push_str("（已暂停）");
                    }
                    t
                }
                _ => format!("{} — 请选择 ROM", APP_TITLE),
            };
            w.set_title(&t);
        }
    }

    /// 把当前卡带的电池 RAM（PRG RAM）写回 `<ROM>.sav`，退出/切 ROM 时调用。
    fn persist_battery(&self) {
        if let Some(nes) = &self.nes {
            nes.bus.cart.save_battery();
        }
    }

    fn load_rom(&mut self, path: &str) {
        self.persist_battery();
        let data = match std::fs::read(path) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("[RustFC] 读取 ROM 失败: {} ({})", path, e);
                self.set_osd("LOAD FAILED");
                return;
            }
        };
        let cart = match Cart::load(&data, path) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("[RustFC] {}", e);
                self.set_osd("BAD ROM");
                return;
            }
        };
        let sample_rate = self.audio.as_ref().map(|a| a.sample_rate).unwrap_or(44100);
        let mut nes = Nes::new(cart, sample_rate);
        nes.bus.apu.muted = self.opts.mute;
        if let Some(a) = &self.audio {
            a.clear();
        }
        // 手柄断开自动退回 ROM 列表时写的续存存档：重选同一个 ROM 则自动恢复进度
        let mut resumed = false;
        if self.pending_resume.as_deref().map_or(false, |p| same_rom(p, path)) {
            let rp = resume_path(path);
            if let Ok(data) = std::fs::read(&rp) {
                if load_state(&mut nes, &data).is_ok() {
                    resumed = true;
                } else {
                    eprintln!("[RustFC] 续存存档无效，已忽略: {}", rp);
                }
            }
            let _ = std::fs::remove_file(&rp);
        } else if let Some(old) = self.pending_resume.take() {
            // 选了别的 ROM：清掉上一次的续存槽
            let _ = std::fs::remove_file(resume_path(&old));
        }
        self.pending_resume = None;
        self.nes = Some(nes);
        self.rom_path = Some(path.to_string());
        self.paused = false;
        self.show_help = false;
        self.held.clear();
        self.last_time = Instant::now();
        if resumed {
            self.set_osd("RESUMED LAST GAME");
        }
        self.update_title();
    }

    fn open_chooser(&mut self) {
        self.persist_battery();
        self.nes = None;
        self.rom_path = None;
        self.pending_resume = None;
        self.paused = false;
        self.held.clear();
        self.scan_roms();
        if self.sel >= self.rom_list.len() {
            self.sel = 0;
        }
        self.update_title();
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    /// 退回 ROM 选择界面（游戏内手柄 B+Select，或最后一支手柄断开时自动触发）。
    ///
    /// 先把当前进度写入 `<ROM>.resume` 自动续存槽（不覆盖手动 F5 的 `<ROM>.state`），
    /// 回到列表后光标停在刚才的 ROM 上；再次载入该 ROM 时自动从续存槽恢复。
    fn back_to_roms(&mut self) {
        let cur = self.rom_path.clone();
        let mut saved = false;
        if let (Some(p), Some(nes)) = (cur.as_ref(), self.nes.as_ref()) {
            let data = save_state(nes);
            let rp = resume_path(p);
            match std::fs::write(&rp, &data) {
                Ok(_) => saved = true,
                Err(e) => eprintln!("[RustFC] 写入续存存档失败: {} ({})", rp, e),
            }
        }
        self.open_chooser();
        if let Some(p) = cur {
            if let Some(i) = self.rom_list.iter().position(|(_, q)| same_rom(q, &p)) {
                self.sel = i;
                if saved {
                    // 记列表里的路径写法（与用户随后从列表载入时传给 load_rom 的字符串一致）
                    self.pending_resume = Some(self.rom_list[i].1.clone());
                }
            }
        }
    }

    fn screenshot(&mut self) {
        let Ok(shots) = std::fs::create_dir_all("shots").map(|_| "shots") else {
            self.set_osd("SHOT FAILED");
            return;
        };
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let path = format!("{}/rustfc_{}.png", shots, ts);
        let frame = &self.canvas;
        match save_png_rgba(&path, frame, W as u32, H as u32) {
            Ok(_) => self.set_osd(format!("SHOT {}", ts)),
            Err(e) => {
                eprintln!("[RustFC] 截图失败: {}", e);
                self.set_osd("SHOT FAILED");
            }
        }
    }

    fn state_path(&self) -> Option<String> {
        self.rom_path.as_ref().map(|p| format!("{}.state", p))
    }

    fn save_snapshot(&mut self) {
        let Some(nes) = &self.nes else { return };
        let Some(path) = self.state_path() else { return };
        let data = save_state(nes);
        match std::fs::write(&path, &data) {
            Ok(_) => self.set_osd("STATE SAVED (F5)"),
            Err(e) => {
                eprintln!("[RustFC] 存档失败: {}", e);
                self.set_osd("SAVE FAILED");
            }
        }
    }

    fn load_snapshot(&mut self) {
        let Some(path) = self.state_path() else { return };
        let Ok(data) = std::fs::read(&path) else {
            self.set_osd("NO SAVE FILE");
            return;
        };
        let Some(nes) = &mut self.nes else { return };
        match load_state(nes, &data) {
            Ok(_) => {
                if let Some(a) = &self.audio {
                    a.clear();
                }
                nes.bus.apu.samples.clear();
                self.last_time = Instant::now();
                self.set_osd("STATE LOADED (F9)");
            }
            Err(e) => {
                eprintln!("[RustFC] 读档失败: {}", e);
                self.set_osd("LOAD STATE FAILED");
            }
        }
    }

    // ---------------- 画布绘制 ----------------

    fn compose_canvas(&mut self) {
        let muted = match &self.nes {
            Some(nes) => {
                let fb = &nes.bus.ppu.frame_buf;
                let n = (W * H).min(fb.len()).min(self.canvas.len());
                self.canvas[..n].copy_from_slice(&fb[..n]);
                nes.bus.apu.muted
            }
            None => {
                self.draw_chooser();
                return;
            }
        };
        // 暂停 / 帮助 / OSD 叠加
        if self.paused {
            fill_rect(&mut self.canvas, 88, 8, 80, 17, 0x00101820);
            draw_text_centered(&mut self.canvas, 13, "PAUSED", 0x00F8D030, 1);
        }
        if self.show_help {
            self.draw_help();
        }
        if let Some((msg, _)) = &self.osd {
            let msg = msg.clone();
            let w = text_width(&msg, 1);
            fill_rect(&mut self.canvas, (W as i32 - w) / 2 - 4, 214, w + 8, 15, 0x00101820);
            draw_text_centered(&mut self.canvas, 218, &msg, 0x00FFFFFF, 1);
        }
        if muted {
            draw_text(&mut self.canvas, 4, 4, "MUTE", 0x00F86060, 1);
        }
    }

    fn draw_help(&mut self) {
        let lines = [
            "KEYS:",
            " WASD / ARROWS : D-PAD",
            " J / Z : A     K / X : B",
            " ENTER : START   R-SHIFT / C : SELECT",
            " P : PAUSE   F2 : RESET   F1 : HELP",
            " F3 / F4 : VOLUME   F6 : MUTE",
            " F7 / F8 : SPEED   F11 : FULLSCREEN",
            " F5 : SAVE STATE   F9 : LOAD STATE",
            " F12 : SCREENSHOT   O : ROM LIST",
            " PAD: D-PAD / L-STICK : D-PAD",
            " PAD: A : A   B : B   START : START",
            " PAD: SELECT:SELECT START+SELECT:RESET",
            " PAD: B + SELECT : BACK TO ROM LIST",
            " DRAG & DROP .NES FILE TO LOAD",
            " ESC : QUIT",
        ];
        fill_rect(&mut self.canvas, 8, 42, 240, 172, 0x00101820);
        for (i, l) in lines.iter().enumerate() {
            draw_text(&mut self.canvas, 14, 48 + i as i32 * 11, l, 0x00E8E8E8, 1);
        }
    }

    fn draw_chooser(&mut self) {
        // 背景
        for px in self.canvas.iter_mut() {
            *px = 0x00101828;
        }
        fill_rect(&mut self.canvas, 0, 0, W as i32, 17, 0x002870B0);
        draw_text(&mut self.canvas, 6, 5, "RustFC - NES EMULATOR (RUST + CPU)", 0x00FFFFFF, 1);
        draw_text(&mut self.canvas, 6, 24, "SELECT A ROM  (ENTER: PLAY)", 0x00A0D8FF, 1);

        let visible = 13usize;
        if self.sel < self.list_start {
            self.list_start = self.sel;
        }
        if self.sel >= self.list_start + visible {
            self.list_start = self.sel + 1 - visible;
        }
        if self.rom_list.is_empty() {
            draw_text(&mut self.canvas, 10, 48, "NO .NES FILES FOUND", 0x00FF8080, 1);
            draw_text(&mut self.canvas, 10, 62, "PUT ROMS IN roms/ OR roms/games/", 0x00C0C0C0, 1);
            draw_text(&mut self.canvas, 10, 76, "OR PASS A ROM PATH AS ARGUMENT", 0x00C0C0C0, 1);
        }
        for row in 0..visible {
            let idx = self.list_start + row;
            if idx >= self.rom_list.len() {
                break;
            }
            let y = 44 + row as i32 * 12;
            let name = &self.rom_list[idx].0;
            if idx == self.sel {
                fill_rect(&mut self.canvas, 2, y - 2, W as i32 - 4, 12, 0x003068A8);
                draw_text(&mut self.canvas, 8, y, ">", 0x00FFE060, 1);
                draw_text(&mut self.canvas, 20, y, &truncate_ascii(name, 37), 0x00FFFFFF, 1);
            } else {
                draw_text(&mut self.canvas, 20, y, &truncate_ascii(name, 37), 0x00B8C8D8, 1);
            }
        }
        // 滚动指示与底部提示
        if !self.rom_list.is_empty() {
            let info = format!("{} / {}", self.sel + 1, self.rom_list.len());
            draw_text(&mut self.canvas, 214 - text_width(&info, 1), 24, &info, 0x0070A0C0, 1);
        }
        fill_rect(&mut self.canvas, 0, 222, W as i32, 18, 0x00202838);
        draw_text(&mut self.canvas, 4, 227, "UP/DOWN: MOVE  ENTER: LOAD  ESC: QUIT", 0x0090A8B8, 1);
        // 继续游戏提示：手柄断开自动退回 / B+Select 退回时，光标停在刚才的 ROM 上并留有自动续存
        let resume_here = match &self.pending_resume {
            Some(p) => self.rom_list.get(self.sel).map(|(_, q)| q == p).unwrap_or(false),
            None => false,
        };
        if resume_here {
            fill_rect(&mut self.canvas, 0, 207, W as i32, 14, 0x002A4020);
            draw_text_centered(&mut self.canvas, 211, "ENTER / PAD A: RESUME LAST GAME", 0x00B0F0B0, 1);
        }
        // OSD（手柄热插拔提示等）在选择界面也要能看到
        if let Some((msg, _)) = &self.osd {
            let msg = msg.clone();
            let w = text_width(&msg, 1);
            fill_rect(&mut self.canvas, (W as i32 - w) / 2 - 4, 207, w + 8, 15, 0x00101820);
            draw_text_centered(&mut self.canvas, 211, &msg, 0x00FFFFFF, 1);
        }
    }

    // ---------------- 呈现 ----------------

    fn redraw(&mut self) {
        let Some(window) = self.window.clone() else { return };
        self.compose_canvas();
        let size = window.inner_size();
        let (pw, ph) = (size.width.max(1), size.height.max(1));
        let Some(surf) = self.surf.as_mut() else { return };
        if surf.resize(NonZeroU32::new(pw).unwrap(), NonZeroU32::new(ph).unwrap()).is_err() {
            return;
        }
        let mut buf = match surf.buffer_mut() {
            Ok(b) => b,
            Err(_) => return,
        };
        let pw = pw as usize;
        let ph = ph as usize;
        let scale = ((pw / W).min(ph / H)).max(1) as i32;
        let sw = W as i32 * scale;
        let sh = H as i32 * scale;
        let x0 = (pw as i32 - sw) / 2;
        let y0 = (ph as i32 - sh) / 2;
        self.layout = Layout { scale, x0, y0 };
        buf.fill(0);
        for y in 0..H {
            let row = &self.canvas[y * W..y * W + W];
            for sy in 0..scale {
                let dy = y0 + y as i32 * scale + sy;
                if dy < 0 || dy >= ph as i32 {
                    continue;
                }
                let base = dy as usize * pw;
                for x in 0..W {
                    let px = row[x] & 0x00FF_FFFF;
                    let dx = x0 + x as i32 * scale;
                    for sx in 0..scale {
                        let ddx = dx + sx;
                        if ddx >= 0 && ddx < pw as i32 {
                            buf[base + ddx as usize] = px;
                        }
                    }
                }
            }
        }
        window.pre_present_notify();
        let _ = buf.present();
    }

    // ---------------- 输入 ----------------

    fn set_buttons(&mut self) {
        // 手柄与键盘同时生效：按位或合并
        let mut b = self.pad.buttons();
        for k in &self.held {
            b |= match k {
                KeyCode::KeyJ | KeyCode::KeyZ => Controller::A,
                KeyCode::KeyK | KeyCode::KeyX => Controller::B,
                KeyCode::Enter | KeyCode::NumpadEnter => Controller::START,
                KeyCode::ShiftRight | KeyCode::KeyC => Controller::SELECT,
                KeyCode::KeyW | KeyCode::ArrowUp => Controller::UP,
                KeyCode::KeyS | KeyCode::ArrowDown => Controller::DOWN,
                KeyCode::KeyA | KeyCode::ArrowLeft => Controller::LEFT,
                KeyCode::KeyD | KeyCode::ArrowRight => Controller::RIGHT,
                _ => 0,
            };
        }
        if let Some(nes) = &mut self.nes {
            nes.bus.ctrl[0].buttons = b;
        }
    }

    /// 复位当前游戏（键盘 F2 或手柄 Start+Select 组合键）。
    fn reset_game(&mut self) {
        if let Some(nes) = &mut self.nes {
            nes.reset();
            nes.bus.apu.samples.clear();
        }
        if let Some(a) = &self.audio {
            a.clear();
        }
        self.held.clear();
        self.set_buttons();
        self.last_time = Instant::now();
        self.set_osd("RESET");
    }

    /// 手柄轮询（每帧调用）：
    /// - 热插拔（接入 / 切换 / 断开）提示走 OSD；
    /// - 最后一支手柄断开且正在游戏中 → 自动续存并退回 ROM 选择界面（重选同一 ROM 可继续）；
    /// - ROM 选择界面：十字键/左摇杆上下移动，A 或 Start 载入；
    /// - 游戏中：Start+Select = 复位，B+Select = 退回 ROM 列表；其余按键由 `set_buttons()` 写入 1P 手柄。
    fn poll_gamepad(&mut self) {
        if !self.pad.available() {
            return;
        }
        let cur = self.pad.poll();
        let lost = self.pad.take_lost_all();
        let mut redraw = false;
        while let Some(msg) = self.pad.take_notice() {
            self.set_osd(msg);
            redraw = true;
        }
        if lost {
            if self.nes.is_some() {
                // 最后一支手柄断开：自动退回 ROM 列表（先续存当前进度）
                self.back_to_roms();
                self.set_osd("PAD LOST - BACK TO ROM LIST");
                redraw = true;
            } else {
                // 已在 ROM 列表：只刷新列表提示
                redraw = true;
            }
        }
        match pad_action(self.nes.is_none(), cur, self.pad_prev) {
            PadAction::MenuUp => {
                if self.sel > 0 {
                    self.sel -= 1;
                    redraw = true;
                }
            }
            PadAction::MenuDown => {
                if self.sel + 1 < self.rom_list.len() {
                    self.sel += 1;
                    redraw = true;
                }
            }
            PadAction::MenuConfirm => {
                if let Some((_, path)) = self.rom_list.get(self.sel).cloned() {
                    self.load_rom(&path);
                    redraw = true;
                }
            }
            PadAction::Reset => {
                self.reset_game();
                redraw = true;
            }
            PadAction::BackToRoms => {
                if self.nes.is_some() {
                    self.back_to_roms();
                    self.set_osd("BACK TO ROM LIST");
                    redraw = true;
                }
            }
            PadAction::None => {}
        }
        if self.nes.is_some() {
            self.set_buttons();
        }
        self.pad_prev = cur;
        if redraw {
            if let Some(w) = &self.window {
                w.request_redraw();
            }
        }
    }

    fn toggle_fullscreen(&mut self) {
        if let Some(w) = &self.window {
            if w.fullscreen().is_some() {
                w.set_fullscreen(None);
                self.set_osd("WINDOWED");
            } else {
                w.set_fullscreen(Some(Fullscreen::Borderless(None)));
                self.set_osd("FULLSCREEN");
            }
        }
    }

    fn on_key(&mut self, event: &KeyEvent, event_loop: &ActiveEventLoop) {
        // 优先用物理键（不受键盘布局/输入法影响）；无法识别时退回逻辑键。
        // 另外有些输入方式会把方向键上报成小键盘键（Numpad2/4/6/8），此时以逻辑键为准。
        let logical_code = logical_to_keycode(&event.logical_key);
        let code = match event.physical_key {
            PhysicalKey::Code(c) => {
                let logical_is_arrow = matches!(
                    logical_code,
                    Some(KeyCode::ArrowUp | KeyCode::ArrowDown | KeyCode::ArrowLeft | KeyCode::ArrowRight)
                );
                let physical_is_arrow = matches!(
                    c,
                    KeyCode::ArrowUp | KeyCode::ArrowDown | KeyCode::ArrowLeft | KeyCode::ArrowRight
                );
                if logical_is_arrow && !physical_is_arrow {
                    logical_code.unwrap()
                } else {
                    c
                }
            }
            _ => match logical_code {
                Some(c) => c,
                None => return,
            },
        };
        let pressed = event.state == ElementState::Pressed;
        if std::env::var("RUSTFC_KEYLOG").is_ok() { eprintln!("[key] code={:?} logical={:?} pressed={}", code, event.logical_key, pressed); }

        if self.nes.is_none() {
            if !pressed {
                return;
            }
            match code {
                KeyCode::Escape => event_loop.exit(),
                KeyCode::ArrowUp | KeyCode::KeyW => {
                    if self.sel > 0 {
                        self.sel -= 1;
                        if let Some(w) = &self.window {
                            w.request_redraw();
                        }
                    }
                }
                KeyCode::ArrowDown | KeyCode::KeyS => {
                    if self.sel + 1 < self.rom_list.len() {
                        self.sel += 1;
                        if let Some(w) = &self.window {
                            w.request_redraw();
                        }
                    }
                }
                KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space => {
                    if let Some((_, path)) = self.rom_list.get(self.sel).cloned() {
                        self.load_rom(&path);
                        if let Some(w) = &self.window {
                            w.request_redraw();
                        }
                    }
                }
                _ => {}
            }
            return;
        }

        // 游戏按键（十字键/功能键）
        let game_key = matches!(
            code,
            KeyCode::KeyJ
                | KeyCode::KeyZ
                | KeyCode::KeyK
                | KeyCode::KeyX
                | KeyCode::Enter
                | KeyCode::NumpadEnter
                | KeyCode::ShiftRight
                | KeyCode::KeyC
                | KeyCode::KeyW
                | KeyCode::KeyS
                | KeyCode::KeyA
                | KeyCode::KeyD
                | KeyCode::ArrowUp
                | KeyCode::ArrowDown
                | KeyCode::ArrowLeft
                | KeyCode::ArrowRight
        );
        if game_key {
            if pressed {
                if !self.held.contains(&code) {
                    self.held.push(code);
                }
            } else {
                self.held.retain(|k| *k != code);
            }
            self.set_buttons();
            return;
        }
        if !pressed {
            return;
        }
        match code {
            KeyCode::Escape => event_loop.exit(),
            KeyCode::KeyP => {
                self.paused = !self.paused;
                if !self.paused {
                    self.last_time = Instant::now();
                }
                self.set_osd(if self.paused { "PAUSED" } else { "RESUMED" });
                self.update_title();
            }
            KeyCode::F1 => {
                self.show_help = !self.show_help;
            }
            KeyCode::F2 => self.reset_game(),
            KeyCode::F3 | KeyCode::F4 => {
                if let Some(nes) = &mut self.nes {
                    let step = 0.1f32;
                    let v = if code == KeyCode::F4 {
                        (nes.bus.apu.volume + step).min(1.5)
                    } else {
                        (nes.bus.apu.volume - step).max(0.0)
                    };
                    nes.bus.apu.volume = v;
                    self.set_osd(format!("VOL {}%", (v * 100.0).round() as i32));
                }
            }
            KeyCode::F5 => self.save_snapshot(),
            KeyCode::F9 => self.load_snapshot(),
            KeyCode::F6 => {
                if let Some(nes) = &mut self.nes {
                    nes.bus.apu.muted = !nes.bus.apu.muted;
                    let m = nes.bus.apu.muted;
                    self.set_osd(if m { "MUTED" } else { "SOUND ON" });
                }
            }
            KeyCode::F7 => {
                if self.speed_idx > 0 {
                    self.speed_idx -= 1;
                }
                self.set_osd(format!("SPEED {}", SPEED_NAMES[self.speed_idx]));
            }
            KeyCode::F8 => {
                if self.speed_idx + 1 < SPEEDS.len() {
                    self.speed_idx += 1;
                }
                self.set_osd(format!("SPEED {}", SPEED_NAMES[self.speed_idx]));
            }
            KeyCode::F11 => self.toggle_fullscreen(),
            KeyCode::F12 => self.screenshot(),
            KeyCode::KeyO => self.open_chooser(),
            _ => {}
        }
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }
}

fn logical_to_keycode(k: &winit::keyboard::Key) -> Option<KeyCode> {
    use winit::keyboard::{Key, NamedKey};
    match k {
        Key::Named(NamedKey::ArrowUp) => Some(KeyCode::ArrowUp),
        Key::Named(NamedKey::ArrowDown) => Some(KeyCode::ArrowDown),
        Key::Named(NamedKey::ArrowLeft) => Some(KeyCode::ArrowLeft),
        Key::Named(NamedKey::ArrowRight) => Some(KeyCode::ArrowRight),
        Key::Named(NamedKey::Enter) => Some(KeyCode::Enter),
        Key::Named(NamedKey::Space) => Some(KeyCode::Space),
        Key::Named(NamedKey::Escape) => Some(KeyCode::Escape),
        Key::Named(NamedKey::Shift) => Some(KeyCode::ShiftRight),
        Key::Character(s) => {
            let c = s.chars().next()?;
            Some(match c.to_ascii_lowercase() {
                'w' => KeyCode::KeyW,
                'a' => KeyCode::KeyA,
                's' => KeyCode::KeyS,
                'd' => KeyCode::KeyD,
                'j' => KeyCode::KeyJ,
                'k' => KeyCode::KeyK,
                'z' => KeyCode::KeyZ,
                'x' => KeyCode::KeyX,
                'c' => KeyCode::KeyC,
                'p' => KeyCode::KeyP,
                'o' => KeyCode::KeyO,
                _ => return None,
            })
        }
        _ => None,
    }
}

/// 解码内嵌的 64×64 应用图标（assets/icon_64.png），用作窗口标题栏 / 任务栏图标。
fn load_window_icon() -> Option<winit::window::Icon> {
    let bytes = include_bytes!("../assets/icon_64.png");
    let decoder = png::Decoder::new(std::io::Cursor::new(&bytes[..]));
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    if info.color_type != png::ColorType::Rgba {
        return None;
    }
    buf.truncate(info.buffer_size());
    winit::window::Icon::from_rgba(buf, info.width, info.height).ok()
}

/// 自动续存存档槽路径：`<ROM>.resume`（与手动 F5 的 `<ROM>.state` 分开）
fn resume_path(rom_path: &str) -> String {
    format!("{}.resume", rom_path)
}

/// 判断两个 ROM 路径是否指向同一个文件（兼容 `roms/games/x.nes` 与 `roms\games\x.nes` 等写法差异）
fn same_rom(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

fn truncate_ascii(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max_chars.saturating_sub(2)).collect();
        t.push_str("..");
        t
    }
}

fn save_png_rgba(path: &str, frame: &[u32], width: u32, height: u32) -> std::io::Result<()> {
    let file = std::fs::File::create(path)?;
    let w = std::io::BufWriter::new(file);
    let mut encoder = png::Encoder::new(w, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder
        .write_header()
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))?;
    let mut data = Vec::with_capacity((width * height * 4) as usize);
    for &px in frame.iter().take((width * height) as usize) {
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

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title(APP_TITLE)
            .with_window_icon(load_window_icon())
            .with_inner_size(LogicalSize::new(W as u32 * self.opts.scale, H as u32 * self.opts.scale))
            .with_resizable(true);
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                eprintln!("[RustFC] 创建窗口失败: {}", e);
                event_loop.exit();
                return;
            }
        };
        if self.opts.fullscreen {
            window.set_fullscreen(Some(Fullscreen::Borderless(None)));
        }
        let ctx = match Context::new(window.clone()) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("[RustFC] 初始化软件渲染上下文失败: {}", e);
                event_loop.exit();
                return;
            }
        };
        let surf = match Surface::new(&ctx, window.clone()) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("[RustFC] 创建渲染表面失败: {}", e);
                event_loop.exit();
                return;
            }
        };
        self.window = Some(window.clone());
        self._ctx = Some(ctx);
        self.surf = Some(surf);

        // 音频
        if self.audio.is_none() {
            self.audio = AudioOutput::start();
            if self.audio.is_none() {
                eprintln!("[RustFC] 未找到可用音频输出设备，将静音运行");
            }
        }
        // ROM
        if let Some(path) = self.opts.rom.clone() {
            if !path.is_empty() {
                self.load_rom(&path);
            }
        }
        if self.nes.is_none() {
            self.scan_roms();
            if self.rom_list.is_empty() {
                self.update_title();
            }
        }
        window.request_redraw();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(_) => {
                if let Some(w) = &self.window {
                    w.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => self.redraw(),
            WindowEvent::KeyboardInput { event, .. } => self.on_key(&event, event_loop),
            WindowEvent::DroppedFile(path) => {
                let is_nes = path
                    .extension()
                    .map(|x| x.to_string_lossy().eq_ignore_ascii_case("nes"))
                    .unwrap_or(false);
                if is_nes {
                    let s = path.to_string_lossy().to_string();
                    self.load_rom(&s);
                    if let Some(w) = &self.window {
                        w.request_redraw();
                    }
                } else {
                    self.set_osd("ONLY .NES FILES SUPPORTED");
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = (position.x, position.y);
            }
            WindowEvent::MouseInput { state: ElementState::Pressed, button: winit::event::MouseButton::Left, .. } => {
                if self.nes.is_none() {
                    let l = &self.layout;
                    if l.scale > 0 {
                        let cx = ((self.cursor.0 as i32 - l.x0) / l.scale) as f32;
                        let cy = ((self.cursor.1 as i32 - l.y0) / l.scale) as f32;
                        if cx >= 0.0 && cx < W as f32 && cy >= 44.0 && cy < 44.0 + 13.0 * 12.0 {
                            let row = ((cy - 44.0) / 12.0).floor() as usize;
                            let idx = self.list_start + row;
                            if idx < self.rom_list.len() {
                                let now = Instant::now();
                                let double = matches!(self.last_click, Some((last, t)) if last == idx && now.duration_since(t) < Duration::from_millis(450));
                                self.sel = idx;
                                self.last_click = Some((idx, now));
                                if double {
                                    let path = self.rom_list[idx].1.clone();
                                    self.load_rom(&path);
                                }
                                if let Some(w) = &self.window {
                                    w.request_redraw();
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // 每帧轮询手柄：热插拔、ROM 选择界面导航、游戏中组合键都在这里处理
        self.poll_gamepad();
        if self.nes.is_some() {
            let period = Duration::from_secs_f64(1.0 / (60.0988 * self.speed() as f64));
            let now = Instant::now();
            let mut ran = 0u32;
            if !self.paused {
                while now.duration_since(self.last_time) >= period && ran < 4 {
                    if let Some(nes) = &mut self.nes {
                        nes.run_frame();
                        if let Some(a) = &self.audio {
                            a.push(&nes.bus.apu.samples);
                        }
                        nes.bus.apu.samples.clear();
                    }
                    self.last_time += period;
                    ran += 1;
                }
                // 严重落后（例如窗口被拖动挂起）则丢弃积压
                if now.duration_since(self.last_time) > Duration::from_millis(300) {
                    self.last_time = now;
                }
            }
            // OSD 过期
            let mut expire = false;
            if let Some((_, t)) = &self.osd {
                if t.elapsed() > Duration::from_millis(1800) {
                    expire = true;
                }
            }
            if expire {
                self.osd = None;
                ran += 1;
            }
            if ran > 0 {
                if let Some(w) = &self.window {
                    w.request_redraw();
                }
            }
            if self.paused {
                // 暂停时仍保持 60Hz 轮询，保证手柄 Start+Select 复位 / 热插拔能及时响应
                event_loop.set_control_flow(ControlFlow::WaitUntil(
                    Instant::now() + Duration::from_millis(16),
                ));
            } else {
                let deadline = self.last_time + period;
                event_loop.set_control_flow(ControlFlow::WaitUntil(deadline));
            }
        } else {
            // ROM 选择界面：OSD 过期检查 + 有手柄子系统时约 60Hz 轮询（热插拔 / 菜单导航）
            if let Some((_, t)) = &self.osd {
                if t.elapsed() > Duration::from_millis(1800) {
                    self.osd = None;
                    if let Some(w) = &self.window {
                        w.request_redraw();
                    }
                }
            }
            if self.pad.available() {
                event_loop.set_control_flow(ControlFlow::WaitUntil(
                    Instant::now() + Duration::from_millis(16),
                ));
            } else {
                event_loop.set_control_flow(ControlFlow::Wait);
            }
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        // 窗口关闭、按 Esc 或事件循环退出时统一落盘电池存档
        self.persist_battery();
    }
}

/// 启动图形界面（阻塞直到窗口关闭）。
pub fn run(opts: GuiOptions) -> Result<(), String> {
    let event_loop = EventLoop::new().map_err(|e| format!("创建事件循环失败: {}", e))?;
    let mut app = App::new(opts);
    event_loop.run_app(&mut app).map_err(|e| format!("事件循环错误: {}", e))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 端到端验证"手柄断开 → 回退 ROM 列表 → 重选同一 ROM 自动续存恢复"。
    ///
    /// 不需要窗口：App 的 ROM 载入 / 退回列表 / 续存恢复逻辑都不依赖 winit。
    /// ROM 未入库（.gitignore），缺少时直接跳过。
    #[test]
    fn pad_lost_fallback_returns_to_rom_list_and_resumes() {
        let rom = "roms/games/super-tilt-bro.nes";
        let other = "roms/games/croom.nes";
        if !std::path::Path::new(rom).exists() || !std::path::Path::new(other).exists() {
            eprintln!("跳过：缺少 roms/games 下的测试 ROM");
            return;
        }
        let sav = format!("{}.sav", rom);
        let sav_existed = std::path::Path::new(&sav).exists();
        let rp = resume_path(rom);
        let _ = std::fs::remove_file(&rp);

        let mut app = App::new(GuiOptions {
            rom: None,
            scale: 2,
            fullscreen: false,
            mute: true,
        });
        app.load_rom(rom);
        {
            let nes = app.nes.as_mut().expect("ROM 应已载入");
            for _ in 0..180 {
                nes.run_frame();
            }
        }
        let cycles_before = app.nes.as_ref().unwrap().total_cycles;
        let pc_before = app.nes.as_ref().unwrap().cpu.pc;
        assert!(cycles_before > 0);

        // 1) 模拟"最后一支手柄断开"：GUI 调 back_to_roms()
        app.back_to_roms();
        assert!(app.nes.is_none(), "应退回 ROM 选择界面");
        assert_eq!(app.rom_path, None);
        assert!(std::path::Path::new(&rp).exists(), "应写入自动续存存档");
        assert!(
            app.pending_resume
                .as_deref()
                .map_or(false, |p| same_rom(p, rom)),
            "应记录待续存的 ROM"
        );
        assert!(
            app.rom_list
                .get(app.sel)
                .map_or(false, |(_, p)| same_rom(p, rom)),
            "光标应停在刚才的 ROM 上"
        );

        // 2) 手柄重新接入后按 A（菜单确认）：载入同一 ROM → 自动恢复进度
        let path = app.rom_list[app.sel].1.clone();
        app.load_rom(&path);
        let nes = app.nes.as_ref().expect("应重新载入游戏");
        assert_eq!(nes.total_cycles, cycles_before, "应从续存点继续");
        assert_eq!(nes.cpu.pc, pc_before);
        assert!(app.pending_resume.is_none());
        assert!(!std::path::Path::new(&rp).exists(), "续存槽用后应清理");

        // 3) 再次退回后改选其它 ROM：续存槽被丢弃，不套用到别的游戏
        app.back_to_roms();
        assert!(std::path::Path::new(&rp).exists());
        app.load_rom(other);
        assert!(app.pending_resume.is_none());
        assert!(!std::path::Path::new(&rp).exists(), "改选其它 ROM 时应清理旧续存槽");
        drop(app);

        if !sav_existed {
            let _ = std::fs::remove_file(&sav);
        }
    }
}