//! 手柄输入（基于 gilrs，Windows 下走 Windows.Gaming.Input：Xbox / XInput 兼容手柄开箱即用）。
//!
//! - 方向：十字键（D-Pad）或左摇杆（带死区，支持斜向）
//! - 按键：A(South)=A、B(East)=B、Start=START、Select/Back=SELECT
//! - **热插拔**：游戏中 / ROM 选择界面随时接入或拔出；多手柄时自动切换活动手柄并给出 OSD 提示
//! - 热插拔逻辑拆成不依赖 gilrs 的纯状态机 [`PadCore`]（可单测），gilrs 只负责产生事件与读按键
//! - 输出与 [`crate::nes::Controller`] 相同的按键位，可与键盘同时使用（按位或合并）

use gilrs::{Axis, Button, EventType, Gamepad, GamepadId, Gilrs};

use crate::nes::Controller;

/// 左摇杆死区：分量绝对值达到该值即视为方向按下
pub const STICK_DEADZONE: f32 = 0.45;

/// 手柄热插拔提示（由 [`PadCore`] 产生，[`Gamepads`] 转成 OSD 文本）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PadNotice {
    /// 第一支手柄接入并成为活动手柄
    Connected(String),
    /// 活动手柄断开后自动切换到另一支仍在连接的手柄（参数为新活动手柄名）
    Switched(String),
    /// 最后一支手柄断开，当前已无可用手柄
    Disconnected,
}

/// 纯逻辑的手柄热插拔状态机（不依赖 gilrs，可单测）。
///
/// 规则：
/// - 按接入顺序记录所有在线手柄；当前没有活动手柄时，新接入的（或最早接入的）成为 **活动手柄**，
///   游戏只读活动手柄的按键；
/// - 活动手柄断开 → 自动切换到剩余手柄中最早接入的一支（[`PadNotice::Switched`]），
///   若已无剩余手柄则产生 [`PadNotice::Disconnected`] 并置位 `lost_all`；
/// - 非活动手柄的接入 / 断开只更新在线列表，不打扰游戏、不产生提示。
#[derive(Debug, Default)]
pub struct PadCore<Id: Copy + Eq> {
    /// 已连接手柄：(id, 名称)，按接入顺序
    pads: Vec<(Id, String)>,
    /// 当前活动手柄
    active: Option<Id>,
    /// 尚未被消费的提示
    notices: Vec<PadNotice>,
    /// 自上次消费以来是否发生过"最后一支手柄断开"
    lost_all: bool,
}

impl<Id: Copy + Eq> PadCore<Id> {
    pub fn new() -> Self {
        Self {
            pads: Vec::new(),
            active: None,
            notices: Vec::new(),
            lost_all: false,
        }
    }

    /// 手柄接入；当它成为活动手柄时返回对应提示。
    pub fn on_connected(&mut self, id: Id, name: String) -> Option<PadNotice> {
        if self.pads.iter().any(|(i, _)| *i == id) {
            return None; // 重复的 Connected 事件
        }
        self.pads.push((id, name.clone()));
        if self.active.is_none() {
            self.active = Some(id);
            let n = PadNotice::Connected(name);
            self.notices.push(n.clone());
            Some(n)
        } else {
            None
        }
    }

    /// 手柄断开；当断开的是活动手柄时返回对应提示。
    pub fn on_disconnected(&mut self, id: Id) -> Option<PadNotice> {
        let before = self.pads.len();
        self.pads.retain(|(i, _)| *i != id);
        if before == self.pads.len() || self.active != Some(id) {
            return None; // 未知手柄，或断开的不是活动手柄
        }
        let n = match self.pads.first() {
            Some((next, name)) => {
                self.active = Some(*next);
                PadNotice::Switched(name.clone())
            }
            None => {
                self.active = None;
                self.lost_all = true;
                PadNotice::Disconnected
            }
        };
        self.notices.push(n.clone());
        Some(n)
    }

    /// 用当前枚举到的在线手柄列表校正状态机（兜底：事件丢失时仍能识别接入 / 断开）。
    ///
    /// 先处理新接入、再处理掉线：同一轮里"活动手柄拔掉 + 另一支已插上"会得到一条
    /// [`PadNotice::Switched`]，而不是先 Disconnected 再 Connected。
    pub fn sync(&mut self, online: &[(Id, String)]) {
        for (id, name) in online {
            if !self.is_connected(*id) {
                self.on_connected(*id, name.clone());
            }
        }
        let gone: Vec<Id> = self
            .pads
            .iter()
            .map(|(i, _)| *i)
            .filter(|i| !online.iter().any(|(j, _)| j == i))
            .collect();
        for id in gone {
            self.on_disconnected(id);
        }
    }

    pub fn active(&self) -> Option<Id> {
        self.active
    }

    /// 当前活动手柄的名称
    pub fn active_name(&self) -> Option<&str> {
        let a = self.active?;
        self.pads.iter().find(|(i, _)| *i == a).map(|(_, n)| n.as_str())
    }

    pub fn is_connected(&self, id: Id) -> bool {
        self.pads.iter().any(|(i, _)| *i == id)
    }

    /// 取走全部待展示提示
    pub fn take_notices(&mut self) -> Vec<PadNotice> {
        std::mem::take(&mut self.notices)
    }

    /// 取走"最后一支手柄已断开"标志（自上次调用以来是否发生）
    pub fn take_lost_all(&mut self) -> bool {
        std::mem::replace(&mut self.lost_all, false)
    }
}

/// 手柄子系统：gilrs 事件循环 + [`PadCore`] 状态机
pub struct Gamepads {
    /// 初始化失败时为 None（仅键盘运行）
    gilrs: Option<Gilrs>,
    core: PadCore<GamepadId>,
    /// 最近一次 poll 得到的按键位
    buttons: u8,
    /// 待展示给 OSD 的连接/断开提示（仅 ASCII）
    pending: Vec<String>,
    /// 自上次 take_lost_all 以来是否发生过"最后一支手柄断开"
    lost_all: bool,
}

impl Gamepads {
    pub fn new() -> Self {
        let mut s = Self {
            gilrs: None,
            core: PadCore::new(),
            buttons: 0,
            pending: Vec::new(),
            lost_all: false,
        };
        match Gilrs::new() {
            Ok(mut gilrs) => {
                // 先把初始化期间积压的事件灌进状态机
                let mut events = Vec::new();
                while let Some(ev) = gilrs.next_event() {
                    events.push(ev);
                }
                for ev in events {
                    match ev.event {
                        EventType::Connected => {
                            let name = pad_name(&gilrs, ev.id);
                            s.core.on_connected(ev.id, name);
                        }
                        EventType::Disconnected => {
                            s.core.on_disconnected(ev.id);
                        }
                        _ => {}
                    }
                }
                // 再枚举一次已连接手柄做对账（部分后端不会为启动前已接入的手柄补发 Connected）
                let online = online_pads(&gilrs);
                s.core.sync(&online);
                // 启动时已接好的手柄不弹 OSD（只在启动日志里说明）
                for n in s.core.take_notices() {
                    if let PadNotice::Connected(name) = n {
                        eprintln!("[RustFC] 已连接手柄: {}", name);
                    }
                }
                s.core.take_lost_all();
                s.gilrs = Some(gilrs);
            }
            Err(e) => {
                eprintln!("[RustFC] 手柄子系统初始化失败，仅使用键盘: {}", e);
            }
        }
        s
    }

    /// 每帧调用：处理连接/断开事件、对账在线手柄并刷新按键位，返回本帧手柄按键（Controller::* 组合）。
    pub fn poll(&mut self) -> u8 {
        let Some(gilrs) = self.gilrs.as_mut() else {
            self.buttons = 0;
            return 0;
        };
        // 1) 消费 gilrs 事件
        while let Some(ev) = gilrs.next_event() {
            match ev.event {
                EventType::Connected => {
                    let name = pad_name(gilrs, ev.id);
                    self.core.on_connected(ev.id, name);
                }
                EventType::Disconnected => {
                    self.core.on_disconnected(ev.id);
                }
                _ => {}
            }
        }
        // 2) 枚举在线手柄对账（事件丢失时也能识别接入 / 断开；重复事件由状态机去重）
        let online = online_pads(gilrs);
        self.core.sync(&online);

        // 3) 提示转 OSD 文本 + 日志
        for n in self.core.take_notices() {
            match n {
                PadNotice::Connected(name) => {
                    eprintln!("[RustFC] 已连接手柄: {}", name);
                    self.pending.push(format!("PAD: {}", sanitize_name(&name)));
                }
                PadNotice::Switched(name) => {
                    eprintln!("[RustFC] 活动手柄已切换: {}", name);
                    self.pending.push(format!("PAD: {}", sanitize_name(&name)));
                }
                PadNotice::Disconnected => {
                    eprintln!("[RustFC] 最后一支手柄已断开，回退键盘");
                    self.pending.push("PAD DISCONNECTED".to_string());
                }
            }
        }
        if self.core.take_lost_all() {
            self.lost_all = true;
        }

        // 4) 读取活动手柄按键
        self.buttons = self
            .core
            .active()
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
        self.core.active_name().map(|s| s.to_string())
    }

    /// 取走一条连接/断开提示（供 OSD 展示），按发生顺序返回
    pub fn take_notice(&mut self) -> Option<String> {
        if self.pending.is_empty() {
            None
        } else {
            Some(self.pending.remove(0))
        }
    }

    /// 自上次调用以来是否发生过"最后一支手柄断开"（GUI 据此回退到 ROM 列表）
    pub fn take_lost_all(&mut self) -> bool {
        std::mem::replace(&mut self.lost_all, false)
    }
}

fn pad_name(gilrs: &Gilrs, id: GamepadId) -> String {
    gilrs
        .connected_gamepad(id)
        .map(|g| g.name().to_string())
        .unwrap_or_else(|| "GAMEPAD".to_string())
}

/// 当前 gilrs 认为在线的全部手柄（按接入顺序）
fn online_pads(gilrs: &Gilrs) -> Vec<(GamepadId, String)> {
    gilrs
        .gamepads()
        .map(|(id, gp)| (id, gp.name().to_string()))
        .collect()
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
    /// 游戏中：B + Select 组合键 → 退回 ROM 选择界面（自动续存当前进度）
    BackToRoms,
}

/// 根据本帧/上一帧按键位推导手柄应触发的界面动作。
///
/// - 选择界面：全部边沿触发（防止按住连发）；上/下移动，A 或 Start 确认
/// - 游戏中：仅组合键"同时按下"的瞬间触发一次——Start+Select 复位、B+Select 退回 ROM 列表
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
        let reset_mask = Controller::START | Controller::SELECT;
        if cur & reset_mask == reset_mask && prev & reset_mask != reset_mask {
            return PadAction::Reset;
        }
        let back_mask = Controller::B | Controller::SELECT;
        if cur & back_mask == back_mask && prev & back_mask != back_mask {
            return PadAction::BackToRoms;
        }
        PadAction::None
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
        // B / B+Select 在选择界面不触发任何动作
        assert_eq!(pad_action(true, Controller::B, 0), PadAction::None);
        assert_eq!(
            pad_action(true, Controller::B | Controller::SELECT, 0),
            PadAction::None
        );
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

    #[test]
    fn b_plus_select_returns_to_rom_list_once() {
        let combo = Controller::B | Controller::SELECT;
        // 单按 B / Select 不触发
        assert_eq!(pad_action(false, Controller::B, 0), PadAction::None);
        assert_eq!(pad_action(false, Controller::SELECT, 0), PadAction::None);
        // 先 Select 后补 B → 进入组合态瞬间触发一次
        assert_eq!(
            pad_action(false, combo, Controller::SELECT),
            PadAction::BackToRoms
        );
        assert_eq!(
            pad_action(false, combo, Controller::B),
            PadAction::BackToRoms
        );
        // 按住不放不重复触发
        assert_eq!(pad_action(false, combo, combo), PadAction::None);
        // Start+Select 仍是复位，不会被当成返回
        assert_eq!(
            pad_action(false, Controller::START | Controller::SELECT, 0),
            PadAction::Reset
        );
    }

    #[test]
    fn hotplug_first_pad_becomes_active_and_others_wait() {
        let mut c = PadCore::<u32>::new();
        assert_eq!(
            c.on_connected(1, "XBOX PAD".into()),
            Some(PadNotice::Connected("XBOX PAD".into()))
        );
        assert_eq!(c.active(), Some(1));
        assert_eq!(c.active_name(), Some("XBOX PAD"));
        // 重复的 Connected 事件被忽略
        assert_eq!(c.on_connected(1, "XBOX PAD".into()), None);
        // 第二支接入：只进在线列表，不抢活动手柄、不产生提示
        assert_eq!(c.on_connected(2, "PS PAD".into()), None);
        assert_eq!(c.active(), Some(1));
        assert!(c.is_connected(2));
        assert_eq!(c.take_notices().len(), 1);
        // 非活动手柄断开：不影响游戏
        assert_eq!(c.on_disconnected(2), None);
        assert_eq!(c.active(), Some(1));
        assert!(!c.take_lost_all());
    }

    #[test]
    fn hotplug_disconnect_switches_then_lost_all() {
        let mut c = PadCore::<u32>::new();
        c.on_connected(1, "PAD A".into());
        c.on_connected(2, "PAD B".into());
        c.on_connected(3, "PAD C".into());
        let _ = c.take_notices();
        // 活动手柄 1 断开 → 切到最早接入的剩余手柄 2
        assert_eq!(
            c.on_disconnected(1),
            Some(PadNotice::Switched("PAD B".into()))
        );
        assert_eq!(c.active(), Some(2));
        assert!(!c.take_lost_all());
        // 再断开 2 → 切到 3
        assert_eq!(
            c.on_disconnected(2),
            Some(PadNotice::Switched("PAD C".into()))
        );
        assert_eq!(c.active(), Some(3));
        // 最后一支断开 → Disconnected，并置位 lost_all
        assert_eq!(c.on_disconnected(3), Some(PadNotice::Disconnected));
        assert_eq!(c.active(), None);
        assert!(c.take_lost_all());
        assert!(!c.take_lost_all());
        // 断开后重新接入 → 重新成为活动手柄
        assert_eq!(
            c.on_connected(7, "PAD NEW".into()),
            Some(PadNotice::Connected("PAD NEW".into()))
        );
        assert_eq!(c.active(), Some(7));
    }

    #[test]
    fn hotplug_sync_reconciles_missed_events() {
        let mut c = PadCore::<u32>::new();
        c.on_connected(1, "PAD A".into());
        let _ = c.take_notices();
        // 事件丢失：1 已拔掉、2 已插上，但状态机只见过 1
        c.sync(&[(2, "PAD B".into())]);
        assert_eq!(c.active(), Some(2));
        assert!(!c.is_connected(1));
        assert_eq!(c.take_notices(), vec![PadNotice::Switched("PAD B".into())]);
        // 对账结果与状态一致时不再产生任何提示
        c.sync(&[(2, "PAD B".into())]);
        assert!(c.take_notices().is_empty());
        assert!(!c.take_lost_all());
        // 全部掉线也能由对账发现
        c.sync(&[]);
        assert_eq!(c.active(), None);
        assert!(c.take_lost_all());
    }
}