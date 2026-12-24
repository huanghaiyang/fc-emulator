//! 手柄输入（基于 gilrs，Windows 下走 Windows.Gaming.Input：Xbox / XInput 兼容手柄开箱即用）。
//!
//! - 方向：十字键（D-Pad）或左摇杆（带死区，支持斜向）
//! - 按键：A(South)=A、B(East)=B、Start=START、Select/Back=SELECT
//! - 支持热插拔：接入/拔出时更新当前活动手柄并返回一条 OSD 提示
//! - 输出与 [`crate::nes::Controller`] 相同的按键位，可与键盘同时使用（按位或合并）

use gilrs::{Axis, Button, EventType, Gamepad, GamepadId, Gilrs};

use crate::nes::Controller;

/// 左摇杆死区：分量绝对值达到该值即视为方向按下
pub const STICK_DEADZONE: f32 = 0.45;

/// 手柄子系统状态
pub struct Gamepads {
    /// 初始化失败时为 None（仅键盘运行）
    gilrs: Option<Gilrs>,
    /// 当前活动手柄（多手柄时取第一个接入的）
    active: Option<GamepadId>,
    /// 最近一次 poll 得到的按键位
    buttons: u8,
    /// 待展示给 OSD 的连接/断开提示（仅 ASCII）
    notice: Option<String>,
}

impl Gamepads {
    pub fn new() -> Self {
        let mut s = Self {
            gilrs: None,
            active: None,
            buttons: 0,
            notice: None,
        };
        match Gilrs::new() {
            Ok(mut gilrs) => {
                // 先排空初始化期间积压的事件（已连接的手柄会在这里产生 Connected）
                while let Some(ev) = gilrs.next_event() {
                    match ev.event {
                        EventType::Connected => {
                            if s.active.is_none() {
                                s.active = Some(ev.id);
                            }
                        }
                        EventType::Disconnected => {
                            if s.active == Some(ev.id) {
                                s.active = None;
                            }
                        }
                        _ => {}
                    }
                }
                if s.active.is_none() {
                    s.active = gilrs.gamepads().next().map(|(id, _)| id);
                }
                if let Some(id) = s.active {
                    if let Some(gp) = gilrs.connected_gamepad(id) {
                        let msg = format!("PAD: {}", sanitize_name(gp.name()));
                        eprintln!("[RustFC] 已连接手柄: {}", gp.name());
                        s.notice = Some(msg);
                    }
                }
                s.gilrs = Some(gilrs);
            }
            Err(e) => {
                eprintln!("[RustFC] 手柄子系统初始化失败，仅使用键盘: {}", e);
            }
        }
        s
    }

    /// 每帧调用：处理连接/断开事件并刷新按键位，返回本帧手柄按键（Controller::* 组合）。
    pub fn poll(&mut self) -> u8 {
        let Some(gilrs) = self.gilrs.as_mut() else {
            self.buttons = 0;
            return 0;
        };
        while let Some(ev) = gilrs.next_event() {
            match ev.event {
                EventType::Connected => {
                    let cur_valid = self
                        .active
                        .map(|id| gilrs.connected_gamepad(id).is_some())
                        .unwrap_or(false);
                    if !cur_valid {
                        self.active = Some(ev.id);
                    }
                    // 只有"成为活动手柄"时才提示，避免多手柄同时接入时刷屏
                    if self.active == Some(ev.id) {
                        if let Some(gp) = gilrs.connected_gamepad(ev.id) {
                            eprintln!("[RustFC] 已连接手柄: {}", gp.name());
                            self.notice = Some(format!("PAD: {}", sanitize_name(gp.name())));
                        }
                    }
                }
                EventType::Disconnected => {
                    if self.active == Some(ev.id) {
                        // 当前手柄断开：自动切换到其它仍在连接的手柄
                        self.active = gilrs.gamepads().next().map(|(id, _)| id);
                        self.notice = Some(match self.active {
                            Some(_) => "PAD SWITCHED".to_string(),
                            None => "PAD DISCONNECTED".to_string(),
                        });
                        eprintln!(
                            "[RustFC] 手柄已断开: {}",
                            if self.active.is_some() { "已切换到其它手柄" } else { "无剩余手柄" }
                        );
                    }
                }
                _ => {}
            }
        }
        // 兜底：active 失效或为空时，从当前已连接列表里挑一个
        let active_valid = self
            .active
            .map(|id| gilrs.connected_gamepad(id).is_some())
            .unwrap_or(false);
        if !active_valid {
            self.active = gilrs.gamepads().next().map(|(id, _)| id);
        }
        self.buttons = self
            .active
            .and_then(|id| gilrs.connected_gamepad(id))
            .map(|gp| read_buttons(&gp))
            .unwrap_or(0);
        self.buttons
    }

    /// 最近一次 poll 的按键位
    pub fn buttons(&self) -> u8 {
        self.buttons
    }

    /// 是否有手柄子系统（gilrs 初始化成功）
    pub fn available(&self) -> bool {
        self.gilrs.is_some()
    }

    /// 当前活动手柄名称
    pub fn active_name(&self) -> Option<String> {
        let gilrs = self.gilrs.as_ref()?;
        let id = self.active?;
        gilrs.connected_gamepad(id).map(|gp| gp.name().to_string())
    }

    /// 取走连接/断开提示（供 OSD 展示）
    pub fn take_notice(&mut self) -> Option<String> {
        self.notice.take()
    }
}

/// 读取一个 gilrs 手柄的当前状态，映射为 FC 手柄按键位。
fn read_buttons(gp: &Gamepad<'_>) -> u8 {
    let mut b = 0u8;
    // 十字键
    if gp.is_pressed(Button::DPadUp) {
        b |= Controller::UP;
    }
    if gp.is_pressed(Button::DPadDown) {
        b |= Controller::DOWN;
    }
    if gp.is_pressed(Button::DPadLeft) {
        b |= Controller::LEFT;
    }
    if gp.is_pressed(Button::DPadRight) {
        b |= Controller::RIGHT;
    }
    // 左摇杆（实测约定：Y 正值为上、负值为下；X 正值为右）
    b |= stick_to_dirs(gp.value(Axis::LeftStickX), gp.value(Axis::LeftStickY));
    // 功能键
    if gp.is_pressed(Button::South) {
        b |= Controller::A;
    }
    if gp.is_pressed(Button::East) {
        b |= Controller::B;
    }
    if gp.is_pressed(Button::Start) {
        b |= Controller::START;
    }
    if gp.is_pressed(Button::Select) {
        b |= Controller::SELECT;
    }
    b
}

/// 把左摇杆 (x, y) 映射为方向键位（支持斜向）；未超出死区返回 0。
///
/// 坐标约定（按实机手柄验证）：x 向右为正，y **向上为正**（即下 = 负）。
pub fn stick_to_dirs(x: f32, y: f32) -> u8 {
    let mut b = 0u8;
    if x <= -STICK_DEADZONE {
        b |= Controller::LEFT;
    }
    if x >= STICK_DEADZONE {
        b |= Controller::RIGHT;
    }
    if y >= STICK_DEADZONE {
        b |= Controller::UP;
    }
    if y <= -STICK_DEADZONE {
        b |= Controller::DOWN;
    }
    b
}

/// 手柄在界面层触发的动作（与游戏内按键位分开处理）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadAction {
    None,
    /// ROM 选择界面：上一项
    MenuUp,
    /// ROM 选择界面：下一项
    MenuDown,
    /// ROM 选择界面：载入当前项
    MenuConfirm,
    /// 游戏中：Start + Select 组合键 → 复位
    Reset,
}

/// 根据本帧/上一帧按键位推导手柄应触发的界面动作。
///
/// - 选择界面：全部边沿触发（防止按住连发）；上/下移动，A 或 Start 确认
/// - 游戏中：仅 Start+Select "同时按下"的瞬间触发一次复位
pub fn pad_action(menu: bool, cur: u8, prev: u8) -> PadAction {
    if menu {
        let pressed = cur & !prev;
        if pressed & Controller::UP != 0 {
            PadAction::MenuUp
        } else if pressed & Controller::DOWN != 0 {
            PadAction::MenuDown
        } else if pressed & (Controller::A | Controller::START) != 0 {
            PadAction::MenuConfirm
        } else {
            PadAction::None
        }
    } else {
        let mask = Controller::START | Controller::SELECT;
        if cur & mask == mask && prev & mask != mask {
            PadAction::Reset
        } else {
            PadAction::None
        }
    }
}

/// 手柄名转成 OSD 点阵字体可显示的 ASCII（大写，截断到 26 字符）。
pub fn sanitize_name(name: &str) -> String {
    let mut s: String = name
        .chars()
        .map(|c| {
            let u = c.to_ascii_uppercase();
            if (' '..='~').contains(&u) {
                u
            } else {
                ' '
            }
        })
        .collect();
    while s.contains("  ") {
        s = s.replace("  ", " ");
    }
    let s = s.trim();
    if s.chars().count() > 26 {
        let mut t: String = s.chars().take(24).collect();
        t.push_str("..");
        t
    } else {
        s.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stick_deadzone_and_directions() {
        // 死区内不产生方向
        assert_eq!(stick_to_dirs(0.0, 0.0), 0);
        assert_eq!(stick_to_dirs(0.3, -0.3), 0);
        // 单方向（Y 正值为上、负值为下）
        assert_eq!(stick_to_dirs(0.0, 1.0), Controller::UP);
        assert_eq!(stick_to_dirs(0.0, -1.0), Controller::DOWN);
        assert_eq!(stick_to_dirs(-1.0, 0.0), Controller::LEFT);
        assert_eq!(stick_to_dirs(1.0, 0.0), Controller::RIGHT);
        // 斜向：右 + 上
        assert_eq!(
            stick_to_dirs(0.8, 0.8),
            Controller::RIGHT | Controller::UP
        );
        // 临界值
        assert_eq!(stick_to_dirs(STICK_DEADZONE, 0.0), Controller::RIGHT);
        assert_eq!(stick_to_dirs(STICK_DEADZONE - 0.01, 0.0), 0);
        assert_eq!(stick_to_dirs(0.0, -STICK_DEADZONE), Controller::DOWN);
        assert_eq!(stick_to_dirs(0.0, STICK_DEADZONE), Controller::UP);
    }

    #[test]
    fn pad_name_is_ascii_safe() {
        assert_eq!(sanitize_name("Xbox 360 Controller"), "XBOX 360 CONTROLLER");
        assert_eq!(sanitize_name("  Xbox  无线手柄  "), "XBOX");
        assert_eq!(sanitize_name("abcdefghijklmnopqrstuvwxyz0123456789").len(), 26);
    }

    #[test]
    fn menu_actions_are_edge_triggered() {
        // 选择界面：按下沿触发
        assert_eq!(pad_action(true, Controller::DOWN, 0), PadAction::MenuDown);
        assert_eq!(
            pad_action(true, Controller::DOWN, Controller::DOWN),
            PadAction::None
        );
        assert_eq!(pad_action(true, Controller::UP, 0), PadAction::MenuUp);
        assert_eq!(
            pad_action(true, Controller::A, 0),
            PadAction::MenuConfirm
        );
        assert_eq!(
            pad_action(true, Controller::START, 0),
            PadAction::MenuConfirm
        );
        // B 键在选择界面不触发任何动作
        assert_eq!(pad_action(true, Controller::B, 0), PadAction::None);
    }

    #[test]
    fn start_select_combo_resets_once() {
        let combo = Controller::START | Controller::SELECT;
        // 单按 Start（游戏中最常见的暂停键）绝不触发复位
        assert_eq!(pad_action(false, Controller::START, 0), PadAction::None);
        assert_eq!(pad_action(false, Controller::SELECT, 0), PadAction::None);
        // 先 Select 后补 Start → 进入组合态的瞬间触发一次
        assert_eq!(
            pad_action(false, combo, Controller::SELECT),
            PadAction::Reset
        );
        // 按住不放不重复触发
        assert_eq!(pad_action(false, combo, combo), PadAction::None);
        // 松开后再次同时按下可再次触发
        assert_eq!(pad_action(false, combo, 0), PadAction::Reset);
    }
}