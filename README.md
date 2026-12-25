# RustFC —— 纯 Rust + CPU 软件渲染的 FC/NES 模拟器

RustFC 是一款用 **Rust** 从零实现的 FC（NES / Famicom）模拟器：CPU、PPU、APU、卡带 Mapper 全部手写，
画面由 **CPU 逐像素软件渲染**（winit 0.30 窗口 + softbuffer 0.4 帧缓冲上屏，不依赖 GPU / OpenGL / 着色器），
音频通过 cpal 输出到默认声卡。项目位于 `D:\sgames\fc-emulator`，成品在 `dist\RustFC\`。

## 快速开始

```powershell
# 直接运行成品（双击也行）
cd D:\sgames\fc-emulator\dist\RustFC
.\rustfc.exe                              # 不带参数：进入内置 ROM 选择界面
.\rustfc.exe roms\games\thwaite.nes       # 直接载入指定 ROM
.\rustfc.exe roms\games\super-tilt-bro.nes --scale 4 --fullscreen
```

从源码构建（依赖已缓存在项目内 `.cargo-home`，不写 C 盘）：

```powershell
cd D:\sgames\fc-emulator
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
$env:CARGO_HOME = "D:\sgames\fc-emulator\.cargo-home"
$env:TMP = "D:\sgames\fc-emulator\.tmp"; $env:TEMP = $env:TMP
cargo build --release        # 产物：target\release\rustfc.exe
cargo test --release         # 单元测试（即时存档往返、NES2.0 头解析）
```

## 功能特性

### CPU（Ricoh 2A03，6502 内核）
- 全部官方指令 + 常用非官方指令（SLO/RLA/SRE/RRA/SAX/LAX/DCP/ISC/ANC/ALR/ARR/AXS/USB/AHB 等）
- 指令级周期精确：页跨越、分支跳转、RMW 读-改-写、栈操作等额外周期均按总线访问顺序计入
- NMI / IRQ / BRK / RESET 中断序列；中断轮询（poll）逐周期采样，NMI/IRQ 边沿延迟、CLI/SEI/PLP 延迟与分支延迟对 IRQ 的影响、BRK 与 NMI 抢占均与真机一致
- OAM DMA（513/514 周期暂停）、DMC DMA、控制器移位寄存器读取（0x4016/0x4017 两路；GUI 仅映射 1P）
- **nestest 黄金日志逐指令比对：8991 / 8991 条全部一致（PC/A/X/Y/P/SP/CYC）**

### PPU（2C02，逐点 dot 级仿真）
- 完整寄存器与 Loopy 滚动（v/t/x/w、粗/细 X 滚动、粗/细 Y 滚动）、背景取指移位管线
- 8×8 与 8×16 精灵、精灵水平/垂直翻转、优先级、左 8 像素裁剪、调色板镜像
- **逐点（dot 1..256）精灵求值状态机**：含第二 OAM 清零、Y 范围比较、满 8 个后的溢出 bug（错位 Y 字节）与溢出标志置位时机
- Sprite 0 命中（含 x=255 屏蔽）、精灵溢出、VBlank/NMI 逐点竞争（读 $2002 取消、写 $2000/$2001 逐点生效、NMI 上升沿延迟锁存）、奇数帧跳点（含渲染开关在 CPU 周期中途生效的时序）
- $2002 开放总线衰减、$2007 读缓冲、上电调色板按真机实测表初始化（`09 01 00 01 …`，blargg `power_up_palette` 通过）、灰度/强调色位、PPU 调色板
- 背景与精灵逐点优先级混合，输出 256×240 RGBA 帧缓冲

### APU（2A03 音频）与音频输出
- 脉冲波 ×2（占空比、包络、扫频、长度计数）、三角波、噪声（短/长模式）、DMC（采样播放）
- 帧计数器（4/5 步模式、IRQ 标志、$4017 写复位延迟的奇偶相位）、长度表与长度计数、扫频静音
- 帧 IRQ 输出相对 CPU 采样延后 1 个周期（φ2 内 APU 晚于 CPU 采样置位）
- 逐 CPU 周期推进，线性插值重采样到 44.1 kHz 立体声，cpal 环形缓冲输出；支持音量调节与静音

### 卡带与 Mapper
- iNES 与 NES 2.0 头部解析（含 512 字节 trainer、PRG/CHR RAM 大小扩展）
- Mapper：**NROM(0)、MMC1(1)、UxROM(2)、CNROM(3)、MMC3(4)、AxROM(7)、Action 53(28)、UNROM-512(30)**
- Action 53：$5000 寄存器选择（$00 CHR / $01 内层 / $80 模式 / $81 外层）、BNROM/UNROM 两种 PRG 模式与 32/64/128/256K 外层粒度、单屏/横/竖镜像切换、32KB CHR RAM 切换
- 水平/垂直/单屏/四屏镜像；PRG RAM + 电池存档（带电池标志的卡带在退出/切换 ROM 时写回 `<ROM>.sav`，下次载入自动读回）
- MMC3 扫描线 IRQ、PRG/CHR bank 切换、寄存器写序列（MMC1 移位寄存器）

### 图形界面（CPU 软件渲染）
- 256×240 帧缓冲按整数倍最近邻放大、居中显示，四周黑边；`--scale 1..8` 可调
- 无参数启动显示内置 ROM 选择界面（`roms\games` 下的 `.nes` 列表，↑↓ 选择，Enter 开始）
- 鼠标拖放 `.nes` 文件到窗口即可载入；窗口标题显示当前 ROM 名
- 快捷键 OSD 提示（F1 开关）、暂停/复位/全屏/变速/音量/静音/截图
- **即时存档 / 读档**（F5 存为 `<ROM>.state`，F9 读取，包含 CPU/RAM/PPU/APU/卡带 Mapper/PRG RAM 全量状态）
- **自动续存槽** `<ROM>.resume`：手柄 B+Select 退回 ROM 列表、或最后一支手柄断开自动退回时写入（不覆盖 F5 存档），重选同一 ROM 自动恢复后删除
- F12 截图保存 PNG 到 `shots\` 目录
- **应用图标**：`assets/icon.ico`（16/24/32/48/64/128/256 多尺寸）由 `build.rs` + `winresource` 嵌入 exe（资源管理器/任务栏显示），窗口用 `assets/icon_64.png` 设置标题栏图标

### 手柄输入（gilrs 0.11，热插拔）
- Windows 下走 Windows.Gaming.Input 后端：Xbox 360 / Xbox One / Xbox Series 手柄、以及工作在 XInput 模式的第三方手柄即插即用
- 十字键（D-Pad）与左摇杆都能操作方向（左摇杆带 0.45 死区，支持斜向；Y 轴正值为上、负值为下）；`A(South)→A`、`B(East)→B`、`Start→START`、`Select/Back→SELECT`
- **热插拔**：游戏中 / ROM 选择界面随时可接入或拔出，每帧轮询 `Connected / Disconnected` 事件，并用 `gilrs.gamepads()` 枚举结果对账一次（事件丢失也能识别接入 / 断开）
  - 第一支接入的手柄成为活动手柄（启动时已接好的手柄只写日志、不弹 OSD）；之后接入的只进在线列表，不抢焦点
  - 活动手柄断开 → 自动切换到仍在连接的另一支（OSD `PAD: <新柄名>`）
  - **最后一支手柄断开且正在游戏中 → 自动退回 ROM 选择界面**：先把当前进度写入 `<ROM>.resume` 自动续存槽（不覆盖手动 F5 的 `<ROM>.state`），光标停在刚才的 ROM 上；重新接上手柄后按 A / Start 载入同一 ROM 即自动续玩（OSD `RESUMED LAST GAME`），改选别的 ROM 则丢弃续存槽
  - 断开时若已在 ROM 选择界面，只提示 `PAD DISCONNECTED`，键盘照常可用
- 可与键盘同时使用（两路输入按位或合并）
- ROM 选择界面同样支持手柄：十字键/左摇杆上下选择，A 或 Start 载入；有续存时该 ROM 下方显示 `ENTER / PAD A: RESUME LAST GAME`
- 游戏中 **Start + Select 同时按下 = 复位**（单按 Start 不会误触发）
- 游戏中 **B + Select 同时按下 = 退回 ROM 列表**（同样自动续存，重选该 ROM 自动续玩）
- 手柄子系统初始化失败或没有接手柄时静默退回键盘操作，不影响启动

### 命令行（调试与自动化）
```
rustfc [rom.nes] [选项]            启动窗口运行游戏
rustfc --headless rom.nes --frames N --shot out.png --scale 3
rustfc --nestest roms/test/nestest.nes roms/test/nestest.log
rustfc --test rom.nes              运行 blargg 风格测试 ROM 并按 $6000 状态字判定
rustfc --trace N rom.nes           逐指令打印 N 条执行轨迹（PC/A/X/Y/P/SP/CYC）
rustfc --debug rom.nes             无头运行后转储调色板、VRAM、CHR、Mapper 寄存器
```
其他选项：`--fullscreen`、`--mute`、`--frames`、`--scale`、`-h`、`-V`。

## 键位说明

**键盘键位**

| 功能 | 按键 |
| --- | --- |
| 十字键 | W A S D / 方向键 |
| A 键 | J 或 Z |
| B 键 | K 或 X |
| Start | Enter |
| Select | 右 Shift 或 C |
| 暂停 / 继续 | P |
| 复位 | F2 |
| 显示 / 隐藏按键提示 | F1 |
| 音量 - / + | F3 / F4 |
| 静音 | F6 |
| 减速 / 加速 | F7 / F8 |
| 即时存档 / 读档 | F5 / F9 |
| 全屏切换 | F11 |
| 截图（存 shots\） | F12 |
| 退出 | Esc |

**手柄键位**

| 功能 | 手柄按键 |
| --- | --- |
| 十字键 | 十字键 / 左摇杆 |
| A 键 | A（South，Xbox 的 A 键） |
| B 键 | B（East，Xbox 的 B 键） |
| Start | Start / Menu |
| Select | Select / Back / View |
| 复位 | Start + Select 同时按下 |
| 退回 ROM 列表（自动续存） | B + Select 同时按下 |
| ROM 选择界面 | 十字键/左摇杆上下选择，A 或 Start 载入 |
| 热插拔 | 随时接入 / 拔出；最后一支断开时自动退回 ROM 列表，重新接上按 A 即可续玩 |

注：手柄输入基于 gilrs，Windows 后端为 Windows.Gaming.Input；仅支持 DInput 的老手柄或未经 XInput 封装的 PS 手柄可能识别不到。退回 ROM 列表产生的自动续存文件为 `<ROM>.resume`（一次性，读回后自动删除），与手动 F5 的 `<ROM>.state` 互不影响。

## 项目结构

```
D:\sgames\fc-emulator
├─ Cargo.toml / Cargo.lock
├─ build.rs                 Windows 下用 winresource 把 assets/icon.ico 与版本信息嵌入 exe
├─ assets\
│  ├─ icon.ico              应用图标（16/24/32/48/64/128/256 多尺寸，嵌入 exe）
│  ├─ icon.png              256×256 图标（预览 / 分发用）
│  ├─ icon_64.png           64×64 图标（窗口标题栏 / 任务栏图标，include_bytes! 内嵌）
│  └─ icon_32.png           32×32 图标
├─ src\
│  ├─ cpu.rs                6502 CPU：指令译码、周期计数、NMI/IRQ
│  ├─ ppu.rs                2C02 PPU：dot 级渲染管线
│  ├─ apu.rs                2A03 APU：声道、帧计数器、重采样
│  ├─ cart.rs               iNES/NES2.0 解析与 Mapper
│  ├─ nes.rs                主机总线：内存映射、DMA、控制器、整帧运行
│  ├─ state.rs              即时存档序列化/反序列化
│  ├─ pad.rs                手柄输入（gilrs）：热插拔、按键/摇杆映射、界面动作
│  ├─ audio.rs              cpal 音频输出
│  ├─ gui.rs                winit + softbuffer 窗口、ROM 选择界面、输入与 OSD
│  ├─ main.rs               CLI 入口、无头运行、nestest/blargg 测试模式、截图
│  └─ lib.rs
├─ roms\games\              16 款开源 FC 游戏（来自 retrobrews/nes-games）
├─ roms\test\               blargg 系列 + nestest 测试 ROM 与 nestest.log（来自 christopherpow/nes-test-roms）
├─ scripts\                 capture.ps1（窗口截图）、key.ps1（向窗口发送按键，GUI 冒烟测试用）
├─ shots\                   实机渲染截图与 GUI 窗口截图
├─ docs\测试报告.md          详细测试结果
└─ dist\RustFC\             可直接运行的成品目录（rustfc.exe + README + roms + shots + 测试报告），
   dist\RustFC-0.1.0-win64.zip  打包压缩版
```

## 测试结果摘要（详见 docs\测试报告.md）

- `cargo test --release`：11 / 11 通过（即时存档往返一致、NES 2.0 头解析、手柄摇杆死区/方向映射、手柄名 ASCII 安全、选择界面边沿触发、Start+Select 复位组合键、B+Select 退回 ROM 列表组合键、热插拔状态机 3 项、断开回退 ROM 列表并自动续存恢复的端到端测试）
- nestest：**8991 / 8991 条指令完全一致**
- blargg / 社区测试 ROM：**协议型测试 45 / 45 全部通过，旧版屏幕输出型测试 28 / 28 全部通过**
  - 协议型（`--test` 判定 `$6000` 状态字）：instr_test-v5 16、instr_timing 2、apu_test 8、cpu_dummy_writes_oam 1、cpu_interrupts_v2 5、oam_read 1、ppu_open_bus 1、ppu_read_buffer 1、ppu_vbl_nmi 10
  - 屏幕输出型（截图判读）：blargg_ppu_tests 5、branch_timing_tests 3、cpu_dummy_reads 1、sprite_hit_tests 11、sprite_overflow_tests 5、vbl_nmi_timing 3
- 实机画面：16 款开源游戏 **16 / 16** 在无头模式下渲染出正常可辨的画面（见 `shots\g_*.png`）；其中 `filthykitchen.nes` 使用 Action 53（Mapper 28），已支持并验证标题画面与关卡内 HUD/精灵/滚动
- GUI：debug 与 release 版均验证了 ROM 选择界面、Enter 载入、游戏画面与标题界面（`shots\screen*.png`、`shots\release_gui.png`）；F1 帮助浮层 15 行手柄键位说明排版完整（`shots\pad_help.png`）
- 应用图标：`ExtractAssociatedIcon` 从 release exe 读出 32×32 手柄图标、资源内 ProductName/FileDescription 正常；窗口标题栏截图可见新图标（`shots\icon_window.png`）
- 手柄：gilrs 0.11（Windows.Gaming.Input）后端；本机接入的 `HID-compliant game controller` 实测可识别（启动日志 `已连接手柄: HID-compliant game controller`，`shots\pad_smoke.png`）。热插拔状态机（接入 / 抢占 / 切换 / 断开 / 事件丢失对账）、B+Select 退回 ROM 列表、断开自动退回并自动续存恢复均有单元测试与无窗口端到端测试；拔插动作本身需人工操作实体手柄，未做自动化物理拔插（见测试报告 5.1）

> 仓库说明：`.gitignore` 已排除 `target/`、`.cargo-home/`、`.tmp/`、`dist/` 以及 `roms/` 下的 `.nes` / 测试日志 / 存档，克隆后请按下面来源自行下载 ROM 到 `roms\games` 与 `roms\test`。

## ROM 来源与版权说明

- 测试 ROM（`roms\test\`）：[christopherpow/nes-test-roms](https://github.com/christopherpow/nes-test-roms)（blargg 的 CPU/PPU/APU 测试、nestest 等；仅用于本地测试）。
- 游戏 ROM（`roms\games\`）：[retrobrews/nes-games](https://github.com/retrobrews/nes-games) 收录的开源/免费自制 FC 游戏（thwaite、croom、driar、super-tilt-bro、nomolos、twindragons、miedow、lunarlimit、rhde、flappybird、owlia、robotfindskitten、novathesquirrel、babelblox、assimilate、filthykitchen）。
  各游戏版权归各自作者所有，仅供学习与个人使用，请勿用于商业分发。
- 模拟器本身不包含任何任天堂商业 ROM 或 BIOS。

## 已知局限

- 已覆盖全部 blargg 时序/协议类测试；剩余差异为非时序精度类：SYA/SXA/SHY/SHX 等不稳定指令的总线行为按常见实现近似。
- Mapper 仅覆盖 NROM/MMC1/UxROM/CNROM/MMC3/AxROM/Action 53/UNROM-512，不含 VRC/FME-7 等日系扩展音源芯片；APU 未模拟扩展音源与非线性混音。
- 即时存档格式版本为 `RFC3`（包含 PPU 逐点精灵求值状态与渲染开关历史），旧版 `RFC2` 存档不再兼容。
- 未实现联网、金手指、录像回放。
- 手柄仅映射 1P（NES 的 2P 手柄寄存器已实现但未开放映射）；仅支持 Windows.Gaming.Input 能识别的手柄（Xbox / XInput 兼容），DInput 老手柄与直连 PS 手柄可能识别不到；暂无震动与摇杆灵敏度设置。
- 音频输出依赖默认输出设备，无声卡设备时会自动以静音方式运行（画面不受影响）。