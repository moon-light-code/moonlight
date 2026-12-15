//! The overlay's Chinese: the English the menu and the panels draw, and
//! what it reads as in Chinese. Looked up by the exact English string, so a
//! string not here is drawn as it is.

/// Whether the overlay draws Chinese at all. The launcher passes its own
/// language as `LARP_UI_LANG`; only Simplified Chinese turns this on, every
/// other language keeps the English the title and the layer draw. Read once
/// and kept, since it cannot change while the game runs.
pub(crate) fn enabled() -> bool {
    use std::sync::atomic::{AtomicU8, Ordering};
    static ON: AtomicU8 = AtomicU8::new(0);
    match ON.load(Ordering::Relaxed) {
        1 => true,
        2 => false,
        _ => {
            let on = std::env::var("LARP_UI_LANG").is_ok_and(|v| {
                let v = v.trim().to_ascii_lowercase();
                v == "zh-cn" || v == "zh_cn" || v == "zh-hans"
            });
            ON.store(if on { 1 } else { 2 }, Ordering::Relaxed);
            on
        }
    }
}

/// The Chinese of `text`, where it is here.
pub(crate) fn tr(text: &str) -> Option<&'static str> {
    if !enabled() {
        return None;
    }
    Some(match text {
        // ---- Lines the settings system composes: default (value), title (value), now: value ----
        "title" => "游戏默认",
        "environment" => "环境固定",
        "borderless fullscreen" => "无边框全屏",
        "Takes effect at once." => "立即生效。",
        "Takes effect at once, by the layer." => "立即生效（由本层执行）。",
        "Takes effect at the next start." => "下次启动时生效。",
        "Read in the title's code." => "取自游戏代码。",
        "Read in the title's code, once at start." => "取自游戏代码，启动时读取一次。",
        // ---- the menu's frame ----
        "Settings" => "设置",
        "Picture" => "画面",
        "Untested" => "未测试",
        "Controls" => "控制",
        "[Picture]" => "[画面]",
        "[Untested]" => "[未测试]",
        "[Controls]" => "[控制]",
        " Picture " => " 画面 ",
        " Untested " => " 未测试 ",
        " Controls " => " 控制 ",
        "Untested settings" => "未测试设置",
        "Up/Down move   Left/Right page   A/Enter change   B/Esc close   F10 hide" => {
            "上/下移动   左/右翻页   A/Enter 修改   B/Esc 关闭   F10 隐藏"
        }
        "Left/Right choose   A/Enter set   B/Esc cancel" => "左/右选择   A/Enter 确认   B/Esc 取消",
        "now" => "立即",
        "now, resets" => "立即（重置）",
        "next start" => "下次启动",
        "at once" => "立即生效。",
        "at once, by the layer" => "立即生效（由本层执行）",
        "at once, by the title's frame reset" => "立即生效（由游戏帧重置执行）",
        "at the title's frame reset, which the layer asks for" => "在游戏帧重置时生效（由本层触发）",
        "at the next start ({why})" => "下次启动时生效（{why}）",
        "default" => "默认",
        "This run: {}." => "本次运行：{}。",
        "No hooks for this build: the title's settings are not changed." => {
            "当前版本无挂钩：不会更改游戏设置。"
        }
        "Fixed by {var}={text} in the environment; the file's value is not used." => {
            "已由环境变量 {var}={text} 固定；配置文件中的值不生效。"
        }
        "Fixed by {var} in the environment: not changed here." => "已由环境变量 {var} 固定：此处不可更改。",

        // ---- the options ----
        "off" => "关闭",
        "on" => "开启",
        "borderless" => "无边框",
        "windowed" => "窗口化",
        "native" => "原生",
        "quality" => "质量",
        "balanced" => "平衡",
        "performance" => "性能",
        "ultra quality" => "极高质量",
        "ultra performance" => "极高性能",
        "ultra" => "极高",
        "high" => "高",
        "medium" => "中",
        "low" => "低",
        "full" => "完整",
        "boost" => "增强",
        "1 level down" => "降 1 级",
        "2 levels down" => "降 2 级",
        "DLSS where the card has it, else FSR" => "显卡支持则用 DLSS，否则 FSR",

        // ---- page one: the picture ----
        "Resolution" => "分辨率",
        "Output size the title renders at: its window, its back buffers and the targets sized from the output (the render size is a part of it)." => {
            "游戏渲染的输出尺寸：窗口、后台缓冲区以及按输出尺寸创建的目标（渲染尺寸是它的一部分）。"
        }
        "Window mode" => "窗口模式",
        "Borderless: fills the whole monitor with Direct Flip and instant Alt+Tab (default). Windowed: standard movable window with a frame. Alt+Enter toggles while playing." => {
            "无边框：铺满整个显示器，支持 Direct Flip 与秒级 Alt+Tab（默认）。窗口化：带边框的普通可移动窗口。游戏中按 Alt+Enter 切换。"
        }
        "HDR10" => "HDR10",
        "HDR10 output (BT.2020 PQ). Requires Windows HDR turned on for your display; falls back cleanly to SDR otherwise." => {
            "HDR10 输出（BT.2020 PQ）。需要在 Windows 中为显示器开启 HDR，否则会平稳回退到 SDR。"
        }
        "Frame-rate cap" => "帧率上限",
        "Frames a second the title aims for: the frame interval it asks for and the least step of its game clock." => {
            "游戏目标帧率：决定它请求的帧间隔和游戏时钟的最小步长。"
        }
        "Upscaler" => "超分辨率",
        "What upscales the picture: NVIDIA DLSS, or AMD FSR (FSR 4 on the AMD cards that have it, else FSR 3.1), in place of the title's own, which renders at two thirds of the output size (off)." => {
            "用哪种技术放大画面：NVIDIA DLSS 或 AMD FSR（支持的 A 卡用 FSR 4，否则 FSR 3.1），替代游戏自带的超分——自带超分按输出尺寸的三分之二渲染（关闭）。"
        }
        "Upscaler mode" => "超分模式",
        "Render size while DLSS or FSR upscales, each side as a part of the output's: native 1.0 (DLAA under DLSS, Native AA under FSR; Series X only, needs the most VRAM), ultra quality 0.77, quality 0.667, balanced 0.58, performance 0.5, ultra performance 0.333, to the nearest multiple of 16 pixels." => {
            "DLSS 或 FSR 放大时的渲染尺寸，每边占输出尺寸的比例：原生 1.0（DLSS 下为 DLAA，FSR 下为 Native AA；仅 Series X，最耗显存）、极高质量 0.77、质量 0.667、平衡 0.58、性能 0.5、极高性能 0.333，按 16 像素对齐。"
        }
        "Upscaler sharpening" => "超分锐化",
        "Sharpening strength for the upscaled picture (off to 1.0): runs AMD RCAS or CAS under DLSS, FSR's own RCAS under FSR, none with the title's own upscaler." => {
            "放大后画面的锐化强度（关闭到 1.0）：DLSS 下使用 AMD RCAS 或 CAS，FSR 下使用其自带 RCAS，游戏自带超分下不启用。"
        }
        "DLSS sharpener" => "DLSS 锐化滤镜",
        "Sharpening filter used with DLSS: AMD RCAS (anti-ringing + denoise, default) or AMD CAS (contrast-adaptive micro-contrast). Switches live." => {
            "DLSS 使用的锐化滤镜：AMD RCAS（抗振铃 + 降噪，默认）或 AMD CAS（对比度自适应微对比）。实时切换。"
        }
        "Ray Reconstruction" => "光线重建",
        "Use DLSS to denoise ray-traced reflections and shadows. Requires nvngx_dlssd.dll. The title's spatial filters are configured at startup." => {
            "用 DLSS 为光线追踪的反射与阴影降噪。需要 nvngx_dlssd.dll。游戏的空域滤波在启动时配置。"
        }
        "Frame generation" => "帧生成",
        "Pictures generated between the title's frames: one, two or three to each (2x to 4x; FSR is 2x; XeSS is 2x on NVIDIA/AMD and up to 4x on Intel Arc). Needs DLSS, FSR or XeSS upscaling." => {
            "在游戏帧之间生成的画面：每帧 1、2 或 3 张（2x 到 4x；FSR 为 2x；XeSS 在 NVIDIA/AMD 上为 2x，Intel Arc 上最高 4x）。需要开启 DLSS、FSR 或 XeSS 超分。"
        }
        "Frame generator" => "帧生成器",
        "What generates the pictures between the title's frames: NVIDIA DLSS frame generation (Streamline; RTX 40/50 or MFG-Unlocker), AMD FSR (2x on any card), or Intel XeSS (2x on NVIDIA/AMD, 2x-4x on Intel Arc; libxess_fg.dll + libxell.dll in xess\\ beside vodka.exe; takes effect on restart)." => {
            "由谁在游戏帧之间生成画面：NVIDIA DLSS 帧生成（Streamline；RTX 40/50 或 MFG-Unlocker）、AMD FSR（任意显卡 2x）或 Intel XeSS（NVIDIA/AMD 上 2x，Intel Arc 上 2x-4x；需把 libxess_fg.dll 与 libxell.dll 放在 vodka.exe 旁的 xess\\ 目录；重启后生效）。"
        }
        "NVIDIA Reflex" => "NVIDIA Reflex",
        "The driver starts each frame's game tick as late as the card can take the frame, so what the pad does shows sooner. Boost also holds the card at its highest clock. NVIDIA cards." => {
            "驱动把每帧的游戏逻辑尽量推迟到显卡能接收该帧的时刻，手柄操作因此更快显现。增强模式还会让显卡保持最高频率。仅限 NVIDIA 显卡。"
        }
        "Reflex 2 Frame Warp (Experimental)" => "Reflex 2 帧扭曲（实验性）",
        "Experimental NVIDIA Reflex 2 Frame Warp (requires nvngx_latewarp.dll in dlss/ or streamline/). Warps each HUDless 3D frame to your latest camera aim right before display while keeping the HUD unwarped. Best in 1st-person at high FPS without Frame Gen. Off by default." => {
            "实验性 NVIDIA Reflex 2 帧扭曲（需把 nvngx_latewarp.dll 放在 dlss/ 或 streamline/）。在显示前把每个无 HUD 的 3D 帧按最新视角重投影，HUD 保持不变。最适合高帧率、未开帧生成的第一人称。默认关闭。"
        }
        "Texture detail" => "纹理细节",
        "Streamed textures one or two levels coarser than the title asks for, at every distance: each level down takes about three quarters off the nearest textures' memory on the card. For a card whose memory fills (the VRAM row of the panel, F9)." => {
            "把流式纹理整体降低 1 到 2 级：每降 1 级可省下约四分之三的近景显存。适合显存吃紧的显卡（见 F9 面板的显存行）。"
        }
        "Depth of field" => "景深",
        "Experimental. Off: no depth-of-field blur, everything stays in focus." => {
            "实验性。关闭：不做景深模糊，画面全部保持清晰。"
        }
        "First-person view" => "第一人称视角",
        "Switches to the character's view on foot and while driving. F7 also toggles it. Game build 1.0.2.1 only." => {
            "切换到角色视角，步行和驾驶时均可用。也可按 F7 切换。仅限游戏版本 1.0.2.1。"
        }
        "Vignette" => "暗角",
        "Experimental. Off: the corners of the picture are not darkened (the final pass runs a little slower)." => {
            "实验性。关闭：画面四角不再压暗（最终后处理会稍慢）。"
        }
        "Aim and speed vignette" => "瞄准与高速暗角",
        "Experimental, game build 1.0.2.1 only. Off: no dark vignette when aiming or moving fast; the exposure then stays as it is too." => {
            "实验性，仅限游戏版本 1.0.2.1。关闭：瞄准或高速移动时不再出现暗角，此时曝光也不再变化。"
        }
        "Dark screen edges" => "屏幕边缘压暗",
        "Experimental, partial: if square blocks show, turn it back on. Off: the top, bottom and sides are not darkened." => {
            "实验性，部分生效：若出现方块状色块请重新开启。关闭：上、下与两侧不再压暗。"
        }
        "Heat haze" => "热浪扭曲",
        "Experimental. Off: skips heat shimmer distortion while keeping sky and atmosphere intact." => {
            "实验性。关闭：跳过热浪 shimmer 扭曲，天空与大气保持原样。"
        }
        "Draw distance scale" => "绘制距离缩放",
        "Scales object and grass detail distances and raises small-object culling below 100% to cut CPU draw calls live." => {
            "缩放物体与草地的细节距离，并在低于 100% 时提高小物体剔除，实时减少 CPU 绘制调用。"
        }
        "Crowd density" => "行人密度",
        "Scales ambient pedestrian and scenario spawn density live (0% to 150%) to cut CPU AI and draw load (1.0.2.1)." => {
            "实时缩放环境行人与剧情生成密度（0% 到 150%），降低 CPU 的 AI 与绘制负载（1.0.2.1）。"
        }
        "Traffic density" => "车流密度",
        "Scales road and parked vehicle spawn density live (0% to 150%) to cut CPU simulation and draw load (1.0.2.1)." => {
            "实时缩放路上与停放车辆的生成密度（0% 到 150%），降低 CPU 模拟与绘制负载（1.0.2.1）。"
        }
        "Render scale (title's)" => "渲染比例（游戏）",
        "The title's own render size as a part of the output size; while DLSS or FSR upscales its size is used instead." => {
            "游戏自带渲染尺寸占输出尺寸的比例；开启 DLSS 或 FSR 时改用其渲染尺寸。"
        }
        "Temporal anti-aliasing" => "时间性抗锯齿",
        "The title's temporal anti-aliasing: 0 turns it off, above 0 on (1 is the title's default)." => {
            "游戏的时间性抗锯齿：0 关闭，大于 0 开启（1 为游戏默认）。"
        }
        "Motion blur" => "动态模糊",
        "The title's motion blur." => "游戏自带的动态模糊。",
        "Motion blur limit" => "动态模糊上限",
        "Longest blur, the limit of the motion blur's length (the title's default is 16)." => {
            "最长模糊距离，限制动态模糊的最大长度（游戏默认 16）。"
        }
        "Motion blur scale" => "动态模糊强度",
        "Strength of the motion blur, a factor on its length (the title's default is 1)." => {
            "动态模糊强度，为长度的倍率（游戏默认 1）。"
        }
        "Gamma" => "伽马值",
        "The picture's gamma, 2.4 at the title's default of 15 (gamma x 0.0533 + 1.6)." => {
            "画面伽马值，游戏默认 15 对应 2.4（伽马 × 0.0533 + 1.6）。"
        }
        "Sync interval" => "垂直同步间隔",
        "Display refreshes a frame; it sets the frame rate only while the frame-rate cap is 0." => {
            "每帧等待显示器刷新的次数；仅在帧率上限为 0 时决定帧率。"
        }

        // ---- the controls page ----
        "Live Mouse & Keyboard (set in-game Controls preset to Classic)." => {
            "键鼠实时接管（请把游戏内控制预设设为 Classic）。"
        }
        "[ Press key... ]" => "[ 请按键… ]",
        "listening" => "等待输入",
        "Aim sensitivity" => "瞄准灵敏度",
        "1:1 native mouse sensitivity (rad/count). Hotkeys: [ / ] adjust live." => {
            "1:1 原生鼠标灵敏度（弧度/计数）。热键：[ / ] 实时调整。"
        }
        "Stick sensitivity" => "摇杆灵敏度",
        "Mouse-to-right-stick speed (used on weapon wheel and Alt RightStickMouse)." => {
            "鼠标映射到右摇杆的速度（用于武器轮盘与 Alt RightStickMouse）。"
        }
        "Invert Y" => "反转 Y 轴",
        "Invert vertical 1:1 mouse aiming." => "反转垂直方向的 1:1 鼠标瞄准。",
        "Sprint mode" => "冲刺模式",
        "Optional Auto-Sprint mode: tap (auto-tap A), holda (hold A), click/hold (LS for Standard FPS)." => {
            "可选自动冲刺模式：轻点（自动点按 A）、按住（按住 A）、点按/按住（标准 FPS 用 LS）。"
        }
        "Keyboard driving" => "键盘驾驶",
        "W/S gas/brake or throttle, Shift/Ctrl lean or pitch, Space handbrake/boat jump, Q/E yaw, G gear. F5 toggles." => {
            "W/S 油门/刹车或推力，Shift/Ctrl 倾斜或俯仰，Space 手刹/船只跳跃，Q/E 偏航，G 起落架。F5 切换。"
        }
        "Vehicle auto-center" => "载具镜头自动回正",
        "Vehicle follow camera: auto (1.5s mouse hold), off (never), or on (stock). F8 cycles live." => {
            "载具跟随镜头：自动（鼠标静止 1.5 秒）、关闭（不回正）或开启（原版）。F8 实时切换。"
        }
        "Native PC actions" => "原生 PC 操作",
        "Direct PC native controls: wheel weapon switch, H headlights, G quick-throw, X shoulder, Ctrl dive, RMB car aim." => {
            "直接调用 PC 原生操作：滚轮切换武器、H 车灯、G 快速投掷、X 肩视、Ctrl 下潜、右键车内瞄准。"
        }
        "Wheel weapon switch" => "滚轮切换武器",
        "Scroll wheel cycles weapons on foot and items inside Weapon Wheel (Map zoom and Menus unaffected)." => {
            "滚轮在步行时切换武器，在武器轮盘内切换物品（地图缩放与菜单不受影响）。"
        }
        "Button prompts" => "按键图标",
        "On-screen icon style: auto (PC key caps with bindings.ini), keys, xbox, or playstation." => {
            "屏幕图标风格：自动（PC 键帽，读取 bindings.ini）、键盘、Xbox 或 PlayStation。"
        }
        "Reset controls to defaults" => "恢复控制默认值",
        "press Enter" => "按 Enter",
        "Restore all default Mouse & Keyboard settings and bindings in bindings.ini." => {
            "恢复所有键鼠默认设置，并重置 bindings.ini 中的绑定。"
        }
        "Press any keyboard key or Mouse1..Mouse5 to bind. Esc cancels; Delete clears." => {
            "按下任意键盘按键或 Mouse1..Mouse5 进行绑定。Esc 取消，Delete 清除。"
        }
        "Default: {}. Applies immediately and saves to bindings.ini." => {
            "默认：{}。立即生效并保存到 bindings.ini。"
        }
        "Applies immediately and saves to bindings.ini. Hotkeys: F5 on-foot, F6 cursor, F8 auto-center, [/] sens." => {
            "立即生效并保存到 bindings.ini。热键：F5 步行、F6 光标、F8 自动回正、[/] 灵敏度。"
        }
        "Mouse & Keyboard inactive (check Enabled=1 or bindings.ini syntax)." => {
            "键鼠未启用（请检查 bindings.ini 中的 Enabled=1 或语法）。"
        }
        "Rebind cancelled." => "已取消重新绑定。",
        // ---- Untested page: its title and page blurb ----
        "Read by the title; their effect on this host is not known." => "由游戏读取；它们在本机上的效果未知。",
        "Takes effect at once: the title makes its renderer's resources again." => {
            "立即生效：游戏会重新创建渲染器资源。"
        }
        "the title makes its window and back buffers at this size once, at start" => {
            "游戏在启动时按该尺寸创建一次窗口与后台缓冲区"
        }
        "the title queries HDR capability once at startup" => "游戏在启动时查询一次 HDR 能力",
        "the title's code is patched for it once, before it runs" => "游戏代码在运行前被修补一次",
        "the title's shaders are translated with it once, at start" => {
            "游戏着色器在启动时随之翻译一次"
        }
        "a crash was reported after changing reflections during play" => {
            "有报告称游戏中修改反射后会崩溃"
        }

        // ---- Untested page: picture and geometry ----
        "Desired frame rate" => "期望帧率",
        "A frame rate the title keeps beside the cap; no reader of it was found." => {
            "游戏在帧率上限之外另设的帧率；未找到读取它的代码。"
        }
        "Sun shadow quality" => "太阳阴影质量",
        "Quality of the sun's shadows." => "太阳投射阴影的质量。",
        "Global illumination quality" => "全局光照质量",
        "Quality of the global illumination." => "全局光照的质量。",
        "Graphics quality preset" => "画质预设",
        "The title's graphics preset number; no reader of it was found." => {
            "游戏的画质预设编号；未找到读取它的代码。"
        }
        "Lighting quality" => "光照质量",
        "Quality of the lighting." => "光照的质量。",
        "Local shadow quality" => "局部阴影质量",
        "Quality of the shadows of local lights." => "局部光源阴影的质量。",
        "Mirror quality" => "镜面反射质量",
        "Quality of mirror reflections." => "镜面反射的质量。",
        "Particle quality" => "粒子质量",
        "Quality of particles." => "粒子的质量。",
        "Reflection quality" => "反射质量",
        "Quality of reflections." => "反射的质量。",
        "Subsurface scattering" => "次表面散射",
        "Quality of subsurface scattering (skin and the like)." => "次表面散射的质量（皮肤等材质）。",
        "Tessellation" => "曲面细分",
        "Tessellation level." => "曲面细分的级别。",
        "Texture quality" => "纹理质量",
        "Texture quality; no reader of it was found." => "纹理质量；未找到读取它的代码。",
        "Volumetrics quality" => "体积效果质量",
        "Quality of volumetric effects (fog, light shafts)." => "体积效果的质量（雾、体积光）。",
        "Water quality" => "水面质量",
        "Quality of water." => "水面的质量。",
        "Asynchronous compute" => "异步计算",
        "Lets the title run work on its asynchronous compute queue." => "允许游戏在异步计算队列上执行工作。",
        "Light through thin surfaces" => "薄面透光",
        "Quality of light through thin surfaces (leaves, cloth)." => "薄面透光的质量（树叶、布料）。",
        "Ray-tracing structure quality" => "光追结构质量",
        "Quality of the ray-tracing structures." => "光线追踪加速结构的质量。",
        "Damage models" => "损毁模型",
        "Damage models of vehicles and objects." => "载具与物体的损毁模型。",
        "Decal quality" => "贴花质量",
        "Quality of decals." => "贴花的质量。",
        "Decoration texture shift" => "装饰纹理降级级数",
        "Resolution of decoration textures, as a power-of-two shift down." => {
            "装饰纹理的分辨率，按 2 的幂次下调。"
        }
        "Deep surface quality" => "深度表层质量",
        "Quality of deep surfaces (snow, mud, sand that deforms)." => {
            "可变形表层的质量（雪、泥、沙）。"
        }
        "Sun screen-space shadows" => "太阳屏幕空间阴影",
        "Quality of the sun's screen-space shadows." => "太阳屏幕空间阴影的质量。",
        "Fur display quality" => "毛发显示质量",
        "Quality of fur." => "毛发的质量。",
        "Grass detail distance" => "草地细节距离",
        "Distance scale of grass detail." => "草地细节的距离缩放。",
        "Hair memory budget" => "头发显存预算",
        "Memory budget of hair on the card." => "头发在显卡上占用的显存预算。",
        "Hair simulation quality" => "头发模拟质量",
        "Quality of the hair simulation." => "头发模拟的质量。",
        "Object detail distance" => "物体细节距离",
        "Distance scale of object detail." => "物体细节的距离缩放。",
        "Texture distance, all" => "纹理距离（全部）",
        "Texture detail distance scale, all textures." => "全部纹理的细节距离缩放。",
        "Texture distance, high mat." => "纹理距离（高精度材质）",
        "Texture detail distance scale, high-detail materials." => "高精度材质的细节距离缩放。",
        "Texture distance, medium mat." => "纹理距离（中精度材质）",
        "Texture detail distance scale, medium-detail materials." => "中等精度材质的细节距离缩放。",
        "Texture distance, low mat." => "纹理距离（低精度材质）",
        "Texture detail distance scale, low-detail materials." => "低精度材质的细节距离缩放。",
        "Texture distance, buildings" => "纹理距离（建筑）",
        "Texture detail distance scale, buildings." => "建筑的细节距离缩放。",
        "Texture distance, objects" => "纹理距离（物体）",
        "Texture detail distance scale, objects." => "物体的细节距离缩放。",
        "Texture distance, HD models" => "纹理距离（高清模型）",
        "Texture detail distance scale, high-detail models." => "高清模型的细节距离缩放。",
        "Texture distance, lone HD" => "纹理距离（独立高清模型）",
        "Texture detail distance scale, high-detail models without a parent." => {
            "无父级的高清模型的细节距离缩放。"
        }
        "Texture distance, distant" => "纹理距离（远景）",
        "Texture detail distance scale, distant models." => "远景模型的细节距离缩放。",
        "Texture distance, far 1" => "纹理距离（远 1 级）",
        "Texture detail distance scale, far models, level 1." => "远景模型第 1 级的细节距离缩放。",
        "Texture distance, far 2" => "纹理距离（远 2 级）",
        "Texture detail distance scale, far models, level 2." => "远景模型第 2 级的细节距离缩放。",
        "Texture distance, far 3" => "纹理距离（远 3 级）",
        "Texture detail distance scale, far models, level 3." => "远景模型第 3 级的细节距离缩放。",
        "Texture distance, far 4" => "纹理距离（远 4 级）",
        "Texture detail distance scale, far models, level 4." => "远景模型第 4 级的细节距离缩放。",
        "Small object cull size" => "小物体剔除尺寸",
        "Size under which small objects are not drawn." => "小于该尺寸的小物体不再绘制。",
        "Texture upgrades a frame" => "每帧纹理升级数",
        "Texture detail upgrades the streamer makes a frame at most." => {
            "纹理流送器每帧最多提升的细节数。"
        }
        "Texture streaming quality" => "纹理流送质量",
        "Quality of texture streaming." => "纹理流送的质量。",
        "Lens flare resolution shift" => "镜头光晕降采样级数",
        "Resolution of lens flares, as a power-of-two division of the screen." => {
            "镜头光晕的分辨率，按 2 的幂次相对屏幕降采样。"
        }
        "People texture limit" => "人物纹理上限",
        "Highest texture quality of people." => "人物可用的最高纹理质量。",
        "People props texture limit" => "人物道具纹理上限",
        "Highest texture quality of people's props." => "人物道具可用的最高纹理质量。",
        "Parallax occlusion quality" => "视差遮蔽质量",
        "Quality of parallax occlusion mapping." => "视差遮蔽贴图的质量。",

        // ---- Untested page: rays and shadows ----
        "Ray-traced sun shadows" => "光追太阳阴影",
        "Ray-traced shadows of the sun." => "太阳的光线追踪阴影。",
        "Ray-traced local shadows" => "光追局部光源阴影",
        "Ray-traced shadows of local lights." => "局部光源的光线追踪阴影。",
        "Ray-traced distant lights" => "光追远处灯光阴影",
        "Ray-traced shadows of distant lights." => "远处灯光的光线追踪阴影。",
        "Ray-traced moving shadows" => "光追动态物体阴影",
        "Ray-traced shadows of moving objects." => "动态物体的光线追踪阴影。",
        "See-through shadow quality" => "半透明阴影质量",
        "Quality of shadows of see-through surfaces." => "半透明表面阴影的质量。",
        "Tinted see-through shadows" => "着色半透明阴影",
        "Tinted shadows of see-through surfaces." => "半透明表面的着色阴影。",
        "Grass shadows" => "草地阴影",
        "Quality of grass shadows." => "草地阴影的质量。",
        "Long shadows" => "长阴影",
        "Long shadows." => "远距离投影的长阴影。",
        "Particle shadows" => "粒子阴影",
        "Shadows of particles." => "粒子投射的阴影。",
        "Soft shadows" => "软阴影",
        "Soft shadows." => "边缘柔和的阴影。",
        "Sharpening strength (adv.)" => "锐化强度（进阶）",
        "A second sharpening strength, of the advanced part; no reader of it was found." => {
            "进阶部分的第二个锐化强度；未找到读取它的代码。"
        }
        "Screen-space samples" => "屏幕空间采样数",
        "Samples of the screen-space reflection and occlusion." => "屏幕空间反射与环境光遮蔽的采样数。",
        "Transfer queues" => "传输队列",
        "Lets the title use its transfer queues." => "允许游戏使用其传输队列。",

        // ---- Untested page: foliage, vehicles and water ----
        "Tree quality" => "树木质量",
        "Quality of trees." => "树木的质量。",
        "Tree tessellation" => "树木曲面细分",
        "Tessellation of trees." => "树木的曲面细分。",
        "Imposter quality" => "远景替身质量",
        "Quality of imposters (flat stand-ins for distant objects)." => {
            "远景替身（远处物体的平面替代品）的质量。"
        }
        "Vehicle detail bias" => "载具细节偏移",
        "Detail bias of vehicles." => "载具的细节偏移量。",
        "Vehicle texture limit" => "载具纹理上限",
        "Highest texture quality of vehicles." => "载具可用的最高纹理质量。",
        "High-detail vehicles" => "高清载具数量",
        "Vehicles in high detail at once." => "同时以高细节显示的载具数量。",
        "Volumetric lighting quality" => "体积光照质量",
        "Quality of the lighting of volumetric effects." => "体积效果光照的质量。",
        "Volumetric full resolution" => "体积效果全分辨率",
        "Ray marching of volumetric effects at an unclamped resolution." => {
            "体积效果以不受限制的分辨率进行光线步进。"
        }
        "Water lighting quality" => "水面光照质量",
        "Quality of the lighting of water." => "水面光照的质量。",
        "Water reflection width" => "水面反射宽度",
        "Width of the water reflection." => "水面反射贴图的宽度。",
        "Water reflection height" => "水面反射高度",
        "Height of the water reflection." => "水面反射贴图的高度。",
        "Water screen-space reflection" => "水面屏幕空间反射",
        "Screen-space reflections on water." => "水面上的屏幕空间反射。",
        "Water simulation quality" => "水面模拟质量",
        "Quality of the water simulation." => "水面模拟的质量。",
        "Water wave simulation" => "水面波浪模拟",
        "Quality of the water surface wave simulation." => "水面波浪模拟的质量。",
        "Water tessellation" => "水面曲面细分",
        "Tessellation of water." => "水面的曲面细分。",
        "Weapon texture limit" => "武器纹理上限",
        "Highest texture quality of weapons." => "武器可用的最高纹理质量。",
        "Height-map shadow quality" => "高度图阴影质量",
        "Quality of the world height-map shadows." => "世界高度图阴影的质量。",
        "Map multisampling" => "地图多重采样",
        "Multisampling of the map." => "地图的多重采样。",
        "Variable-rate shading" => "可变速率着色",
        "Variable-rate shading." => "可变速率着色。",
        "Time-of-day quality" => "昼夜时间质量",
        "Quality of the time-of-day effects." => "昼夜时间效果的质量。",
        "Texture level bias" => "纹理层级偏移",
        "Texture level bias added by hand (below 0 sharper, above 0 blurrier)." => {
            "手动添加的纹理层级偏移（小于 0 更锐利，大于 0 更模糊）。"
        }
        // ---- Controls page ----
        "Up/Down move  Left/Right tab  Enter edit/rebind  Esc close  F10 hide" => {
            "上/下移动  左/右切换  Enter 编辑/改键  Esc 关闭  F10 隐藏"
        }
        "Needs the layer's upscaler (DLSS or FSR) on." => "需要先开启本层的超分（DLSS 或 FSR）。",
        "Waits for the title's frame reset." => "等待游戏帧重置。",
        "Taken at the next start." => "下次启动时生效。",
        "DLSS answers." => "由 DLSS 提供。",
        "FSR answers." => "由 FSR 提供。",
        "XeSS answers." => "由 XeSS 提供。",        "Unavailable (NGX SuperSamplingDenoising missing; check bin/dlss/nvngx_dlssd.dll)." => {
            "不可用（缺少 NGX SuperSamplingDenoising；请检查 bin/dlss/nvngx_dlssd.dll）。"
        }
        "Fell back to DLSS SR after driver refusals." => "驱动多次拒绝后已回退到 DLSS 超分。",
        "Off (DLSS Super Resolution active)." => "关闭（DLSS 超分已启用）。",
        "On (waiting for G-buffer pass)." => "开启（等待 G-buffer 阶段）。",
        "rebind" => "改键",
        "(unbound)" => "（未绑定）",
        "auto" => "自动",
        "tap" => "轻点",
        "holda" => "按住",
        "click/hold" => "点按/按住",
        "auto (1.5s)" => "自动（1.5 秒）",
        "keys" => "键盘",
        "xbox" => "Xbox",
        "playstation" => "PlayStation",
        "classic" => "经典",
        "standard fps" => "标准 FPS",
        "Move / Gas (LS Up)" => "前进 / 油门（LS 上）",
        "Move forward on foot, accelerate in vehicles when KeyboardDriving=1." => {
            "步行时前进；KeyboardDriving=1 时在载具中加速。"
        }
        "Back / Brake (LS Down)" => "后退 / 刹车（LS 下）",
        "Move backward on foot, brake/reverse in vehicles when KeyboardDriving=1." => {
            "步行时后退；KeyboardDriving=1 时在载具中刹车/倒车。"
        }
        "Strafe / Steer Left" => "左移 / 左转",
        "Left stick left." => "左摇杆向左。",
        "Strafe / Steer Right" => "右移 / 右转",
        "Left stick right." => "左摇杆向右。",
        "Auto-Sprint (Optional)" => "自动冲刺（可选）",
        "Optional dedicated sprint key while moving (uses SprintMode: tap/holda/click/hold). Default none since A = Shift, Enter." => {
            "移动时可选专用的冲刺键（遵循 SprintMode：轻点/按住/点按按住）。因 A 已是 Shift 与 Enter，默认未绑定。"
        }
        "Shoot / Right Trigger" => "射击 / 右扳机",
        "Right trigger (shoot on foot, throttle up in aircraft)." => {
            "右扳机（步战射击，飞机加速）。"
        }
        "Aim / Left Trigger" => "瞄准 / 左扳机",
        "Left trigger (aim on foot, throttle down in aircraft)." => {
            "左扳机（步战瞄准，飞机减速）。"
        }
        "Sprint / Confirm (A)" => "冲刺 / 确认（A）",
        "Xbox A button: sprint/run, swim faster, confirm in menus (Shift + Enter by default)." => {
            "Xbox A 键：冲刺/奔跑、加速游泳、菜单确认（默认 Shift + Enter）。"
        }
        "Reload / Cancel (B)" => "换弹 / 取消（B）",
        "Xbox B button (reload, cancel/back)." => "Xbox B 键（换弹、取消/返回）。",
        "Jump / Melee (X)" => "跳跃 / 近战（X）",
        "Xbox X button (jump, climb, boat jump, Auto Drive, Camera 1/2/3 on Hold Down, drive-by weapon switch)." => {
            "Xbox X 键（跳跃、攀爬、乘船跳跃、自动行驶、按住时切换镜头 1/2/3、车内换武器）。"
        }
        "Enter / Exit Vehicle (Y)" => "上下载具（Y）",
        "Xbox Y button." => "Xbox Y 键。",
        "Weapon Wheel / Loadout (LB)" => "武器轮盘 / 配装（LB）",
        "Xbox Left Bumper." => "Xbox 左肩键。",
        "Cover / Car Fire (RB)" => "掩体 / 车内射击（RB）",
        "Xbox Right Bumper." => "Xbox 右肩键。",
        "Crouch / Gear (LS)" => "蹲下 / 起落架（LS）",
        "Crouch on foot. Driving uses Shift/Ctrl to lean. In flight dedicated pitch keys take priority." => {
            "步行时蹲下。驾驶时改用 Shift/Ctrl 倾斜。飞行中专用俯仰键优先。"
        }
        "Look Behind (RS)" => "向后看（RS）",
        "Xbox Right Stick click." => "按下 Xbox 右摇杆。",
        "Focus / Special (LS+RS)" => "专注 / 特殊（LS+RS）",
        "1-button LS + RS press simultaneously." => "同时按下 LS 与 RS（单键模式）。",
        "Pause / Menu (Start)" => "暂停 / 菜单（Start）",
        "Open pause menu." => "打开暂停菜单。",
        "Camera / Map (View)" => "镜头 / 地图（View）",
        "Cycle camera distance or open map in aircraft." => "循环镜头距离，或在飞机中打开地图。",
        "D-Pad Up (Phone)" => "方向键上（手机）",
        "D-Pad Up / Cellphone." => "方向键上 / 手机。",
        "D-Pad Down" => "方向键下",
        "D-Pad Down / Quick Navigation." => "方向键下 / 快捷导航。",
        "D-Pad Left" => "方向键左",
        "D-Pad Left / Vehicle Menu." => "方向键左 / 载具菜单。",
        "D-Pad Right / Interact" => "方向键右 / 交互",
        "D-Pad Right / Context Interact / Partner Menu." => "方向键右 / 情境交互 / 伙伴菜单。",
        "Driving Handbrake (A)" => "驾驶手刹（A）",
        "Land-vehicle handbrake when KeyboardDriving=1 (boats keep Space=X to jump)." => {
            "KeyboardDriving=1 时陆地载具手刹（船只仍保留 Space=X 跳跃）。"
        }
        "Aircraft Yaw Left (X)" => "飞机左偏航（X）",
        "Yaw left in aircraft when KeyboardDriving=1 (Space fires RB when Q is yaw)." => {
            "KeyboardDriving=1 时飞机左偏航（Q 为偏航时 Space 触发 RB）。"
        }
        "Aircraft Yaw Right (B)" => "飞机右偏航（B）",
        "Yaw right in aircraft when KeyboardDriving=1 (default E; Delete disables)." => {
            "KeyboardDriving=1 时飞机右偏航（默认 E；Delete 可解除）。"
        }
        "Vehicle Headlights (Native)" => "车灯开关（原生）",
        "Native PC headlights toggle in cars without ducking (requires NativeActions=1)." => {
            "原生 PC 车灯开关，不会让人物低头（需 NativeActions=1）。"
        }
        "Quick Throw / Detonate" => "快速投掷 / 引爆",
        "Native PC quick-throw while aiming and detonate explosives (requires NativeActions=1)." => {
            "原生 PC 瞄准时快速投掷并引爆爆炸物（需 NativeActions=1）。"
        }
        "Switch Shoulder (Aiming)" => "切换肩视（瞄准时）",
        "Native PC camera shoulder swap while aiming on foot without jumping (requires NativeActions=1)." => {
            "原生 PC 步战瞄准时切换左右肩视角，不会跳跃（需 NativeActions=1）。"
        }
        "Swim Dive (Native)" => "游泳下潜（原生）",
        "Native PC underwater dive key while swimming (requires NativeActions=1)." => {
            "原生 PC 游泳时下潜键（需 NativeActions=1）。"
        }
        "Vehicle Drive-By Aim" => "车内扫射瞄准",
        "Native PC car/boat drive-by aim without braking or opening Weapon Wheel (requires NativeActions=1)." => {
            "原生 PC 车/船内扫射瞄准，不会刹车或弹出武器轮盘（需 NativeActions=1）。"
        }
        "Mouse -> Right Stick" => "鼠标 → 右摇杆",
        "Hold under NativeAim=1 for a steady 360-degree Right Stick with mouse (hotwiring/lockpicking/fishing)." => {
            "NativeAim=1 时按住可用鼠标稳定控制 360 度右摇杆（接电线/撬锁/钓鱼）。"
        }
        "Right Stick Up (Minigame)" => "右摇杆上（小游戏）",
        "Keyboard Right Stick up fallback. Hold the mouse right-stick modifier (default Alt) for full WASD in vehicles." => {
            "键盘右摇杆上备选键。按住鼠标右摇杆修饰键（默认 Alt）可在载具中完整使用 WASD。"
        }
        "Right Stick Down (Minigame)" => "右摇杆下（小游戏）",
        "Keyboard Right Stick down fallback (hotwiring/lockpicking)." => {
            "键盘右摇杆下备选键（接电线/撬锁）。"
        }
        "Right Stick Left (Minigame)" => "右摇杆左（小游戏）",
        "Keyboard Right Stick left fallback (hotwiring/lockpicking)." => {
            "键盘右摇杆左备选键（接电线/撬锁）。"
        }
        "Right Stick Right (Minigame)" => "右摇杆右（小游戏）",
        "Keyboard Right Stick right fallback (hotwiring/lockpicking)." => {
            "键盘右摇杆右备选键（接电线/撬锁）。"
        }
        // ---- 0.7.0 settings the table did not have yet ----
        "First-person FOV" => "第一人称视野",
        "Base horizontal field of view at 16:9. Zoom still works." => {
            "16:9 下的基础水平视野角，缩放依然有效。"
        }
        "Performance overlay size" => "性能浮层大小",
        "Resize the F9 performance overlay and its text. Large sizes shrink to fit the screen." => {
            "调整 F9 性能浮层及其文字的大小。尺寸过大时会自动缩小以适配屏幕。"
        }
        "Game Default (TAAU) uses the game's upscaler. At 1920x1080 it renders at 1280x720. Select DLSS, FSR or XeSS to change the render scale." => {
            "游戏默认（TAAU）使用游戏自带的超分。1920x1080 下按 1280x720 渲染。选择 DLSS、FSR 或 XeSS 可改变渲染比例。"
        }
        "Native uses DLAA with DLSS. Series S supports up to 2560x1440 (experimental). At 1920x1080, Quality renders at 1280x720." => {
            "原生模式在 DLSS 下使用 DLAA。Series S 最高支持 2560x1440（实验性）。1920x1080 下「质量」按 1280x720 渲染。"
        }
        "Game default" => "游戏默认",
        "[Reset]" => "[重置]",

        "XeSS frame generation is unavailable. Enable it at startup with libxess_fg.dll and libxell.dll installed." => {
            "XeSS 帧生成不可用。请在装好 libxess_fg.dll 与 libxell.dll 后于启动时开启。"
        }
        "Paused while XeSS frame generation uses Intel XeLL." => "XeSS 帧生成使用 Intel XeLL 期间已暂停。",
        // ---- Performance panel (F9) and the pipeline banner ----
        "Compiling pipelines" => "正在编译管线",
        "1% low" => "1% low 帧",
        "0.1% low" => "0.1% low 帧",
        "longest" => "最长帧",
        "busiest thread" => "最忙线程",
        "RAM" => "内存",
        "VRAM" => "显存",
        "DXGI budget" => "DXGI 预算",
        "pipelines" => "管线",
        "compiling" => "编译中",
        "Render" => "渲染",
        "shared" => "共享",
        "alias pool, shared" => "别名池（共享）",
        "named by no pool" => "未归池命名",
        "fed graphics heap" => "已灌入图形堆",
        "texture objects" => "纹理对象",
        "streamed textures" => "流式纹理",
        "heaps' free space" => "堆空闲空间",
        "the smaller ones" => "其余小块",
        "frame warp" => "帧变形",
        "no latewarp DLL" => "无 latewarp DLL",
        "calibrating" => "校准中",
        "Reflex 2 ready" => "Reflex 2 就绪",
        "input age" => "输入延迟",
        "warp gpu" => "几何 GPU",
        // ---- 0.7.1 rewrote these; the English above changed with it ----
        "Automatic controller layout" => "自动手柄布局",
        "Adapt on-foot keys to the controller layout. Turn off to send the buttons you mapped." => {
            "按手柄布局调整步行按键。关闭后直接发送你映射的按键。"
        }
        "Hold O for half RT. Add Alt (RightStickMouse) outside paired prompts or in vehicles. Top-row 9/0 lower/raise. Release O to reset. Free keys only." => {
            "按住 O 为半程 RT。在配对提示之外或载具中可再加 Alt（RightStickMouse）。顶排 9/0 降低/升高。松开 O 即还原。仅限空闲按键。"
        }
        "Hold U for half LT. Add Alt (RightStickMouse) outside paired prompts or in vehicles. Top-row 7/8 lower/raise. Release U to reset. Free keys only." => {
            "按住 U 为半程 LT。在配对提示之外或载具中可再加 Alt（RightStickMouse）。顶排 7/8 降低/升高。松开 U 即还原。仅限空闲按键。"
        }
        "Horn" => "喇叭",
        "Sound the horn while driving. Ctrl and Shift are reserved for leaning by default." => {
            "驾驶时鸣笛。默认 Ctrl 与 Shift 预留给倾斜。"
        }
        "Aircraft Pitch Forward" => "飞机压机头（俯冲）",
        "Lower the nose. Bind both pitch directions to use forward/back for throttle." => {
            "压低机头。两个俯仰方向都绑定后，前进/后退键改用于推力。"
        }
        "Aircraft Pitch Back" => "飞机抬机头（拉升）",
        "Raise the nose. Clear either pitch direction to restore forward/back for pitch." => {
            "抬起机头。清除任一俯仰方向即可让前进/后退恢复俯仰用途。"
        }
        "Aircraft Landing Gear (LS)" => "飞机起落架（LS）",
        "Toggle landing gear while piloting. This key takes priority over Quick Throw." => {
            "驾驶飞机时切换起落架。该键优先于快速投掷。"
        }
        "Left/Right adjust   Down reset   A/Enter save   B/Esc cancel" => {
            "左/右调整   ↓ 重置   A/Enter 保存   B/Esc 取消"
        }
        "Press key or Mouse1-5   Esc cancel   Delete clear" => {
            "按下按键或 Mouse1-5   Esc 取消   Delete 清除"
        }
        "Inactive: Mouse & Keyboard disabled (LARP_MNK=0, Enabled=0, or invalid bindings.ini)." => {
            "未启用：键鼠已禁用（LARP_MNK=0、Enabled=0 或 bindings.ini 格式错误）。"
        }
        "Could not save settings.ini. Check file access and try again." => {
            "无法保存 settings.ini。请检查文件权限后重试。"
        }
        // ---- 0.7.3: neural rendering, its two settings and its status notes ----
        "Neural Rendering (DLSS 5)" => "神经渲染（DLSS 5）",
        "Off by default. Native Windows + upscaler. Get Runtimes in System. RTX 50 uses NVIDIA-signed NGX. RTX 20/30/40 uses hash-pinned openNR." => {
            "默认关闭。需原生 Windows + 超分，运行库在「系统」页获取。RTX 50 用 NVIDIA 签名的 NGX，RTX 20/30/40 用哈希校验的 openNR。"
        }
        "Neural Rendering resolution" => "神经渲染分辨率",
        "Sets the model resolution. Lower settings reduce GPU work and fine detail. The display resolution stays the same." => {
            "设置模型的分辨率。调低可减少 GPU 负担，但细节会变少。显示分辨率不变。"
        }
        "Unavailable. See local log for details. Restart to retry." => {
            "不可用。详情见本地日志，重启后重试。"
        }
        "Enable DLSS, FSR or XeSS upscaling to use Neural Rendering." => {
            "需启用 DLSS、FSR 或 XeSS 超分才能使用神经渲染。"
        }
        "Waiting for depth and motion vectors from DLSS, FSR or XeSS." => {
            "正在等待来自 DLSS、FSR 或 XeSS 的深度与运动矢量。"
        }
        "Install DLSS 5 NR via Get Runtimes" => "请通过「获取运行库」安装 DLSS 5 NR",
        "Cannot load openNR. Check Get Runtimes" => "无法加载 openNR，请检查「获取运行库」",
        "Invalid openNR DLL. Reinstall via Get Runtimes" => {
            "openNR DLL 无效，请通过「获取运行库」重新安装"
        }
        "Update the NVIDIA driver to 610.88 or newer" => {
            "请把 NVIDIA 驱动更新到 610.88 或更高版本"
        }
        "The NVIDIA NGX core is unavailable" => "NVIDIA NGX 核心不可用",
        "Invalid NVIDIA signature on nvngx_dlssnr.dll" => "nvngx_dlssnr.dll 的 NVIDIA 签名无效",
        "Cannot verify all local copies of nvngx_dlssnr.dll" => {
            "无法校验本地全部 nvngx_dlssnr.dll 副本"
        }
        _ => return None,
    })
}
/// The Chinese as drawn: the table first, then the few shapes the settings
/// system composes (default (value), title (value), now: value).
pub(crate) fn render(text: &str) -> std::borrow::Cow<'_, str> {
    use std::borrow::Cow;
    if !enabled() {
        return Cow::Borrowed(text);
    }
    if let Some(hit) = tr(text) {
        return Cow::Borrowed(hit);
    }
    fn inner(s: &str) -> &str {
        tr(s).unwrap_or(s)
    }
    // The "< option >" of an edit: what is inside is translated the same way.
    if let Some(rest) = text.strip_prefix("< ").and_then(|r| r.strip_suffix(" >")) {
        return Cow::Owned(format!("< {} >", render(rest)));
    }
    // Degrees, as the first-person FOV shows them.
    if let Some(head) = text.strip_suffix(" deg") {
        if !head.is_empty() {
            return Cow::Owned(format!("{head} 度"));
        }
    }
    // The performance panel's numbers that carry English words.
    if let Some(head) = text.strip_suffix(" MB/frame") {
        return Cow::Owned(format!("{head} MB/帧"));
    }
    if let Some(rest) = text.strip_prefix("used ") {
        if let Some((used, target)) = rest.split_once("  target ") {
            if let Some(target) = target.strip_suffix(" GB") {
                return Cow::Owned(format!("已用 {used} 上限 {target} GB"));
            }
        }
        return Cow::Owned(format!("已用 {rest}"));
    }
    if let Some((now, tail)) = text.split_once(" now, ") {
        if let Some(queued) = tail.strip_suffix(" queued") {
            return Cow::Owned(format!("{now} 进行，{queued} 待"));
        }
    }
    // Trailing notes the frame-generation status appends.
    if let Some((head, tail)) = text.rsplit_once(" Its most is ") {
        if let Some(n) = tail.strip_suffix("x.") {
            return Cow::Owned(format!("{} 其上限为 {n}x。", render(head)));
        }
    }
    if let Some((head, tail)) = text.rsplit_once(" requested, cap ") {
        if let Some(cap) = tail.strip_suffix("x.") {
            if let Some((main, asked)) = head.rsplit_once(' ') {
                return Cow::Owned(format!("{} 请求 {asked}，上限 {cap}x。", render(main)));
            }
        }
    }
    // XeSS frame generation: the startup choice and the cap note.
    fn capnote(note: &str) -> std::borrow::Cow<'_, str> {
        use std::borrow::Cow;
        let note = note.trim();
        if note.is_empty() {
            return Cow::Borrowed("");
        }
        if let Some(inner) = note.strip_prefix('(').and_then(|r| r.strip_suffix(')')) {
            if let Some((req, rest)) = inner.split_once("x requested") {
                let cap = rest
                    .split_once("caps XeSS FG at ")
                    .and_then(|(_, r)| r.split_once('x'))
                    .or_else(|| rest.split_once("capped at ").and_then(|(_, r)| r.split_once('x')))
                    .map(|(n, _)| n);
                if let Some(cap) = cap {
                    return Cow::Owned(format!(
                        "（请求 {req}x；非 Intel 显卡上 XeSS 帧生成上限 {cap}x）"
                    ));
                }
            }
        }
        Cow::Borrowed(note)
    }
    if let Some(rest) = text.strip_prefix("Intel XeSS frame generation is on (chosen at startup)") {
        let note = rest.split(',').next().unwrap_or("");
        return Cow::Owned(format!(
            "Intel XeSS 帧生成已开启（启动时选择）{}，等待超分器出帧；这些条目统计的是未开启时的运行。",
            capnote(note)
        ));
    }
    if let Some(rest) = text.strip_prefix("Intel XeSS ") {
        if let Some((head, tail)) = rest.split_once("x generates (chosen at startup)") {
            let (version, shown) = head.rsplit_once(' ').unwrap_or(("", head));
            let note = tail.split(';').next().unwrap_or("");
            return Cow::Owned(format!(
                "Intel XeSS {version} 每帧生成 {shown} 张（启动时选择）{}；这些条目统计的是未开启时的运行。",
                capnote(note)
            ));
        }
    }
    // DLSS's own sentence, with the note that may follow it.
    if let Some(rest) = text.strip_prefix("DLSS ") {
        if let Some(n) = rest.strip_suffix("x configured, waiting for samples.") {
            return Cow::Owned(format!("DLSS 已配置 {n}x，等待采样。"));
        }
        if let Some(body) = rest.strip_suffix('.') {
            if let Some((n, tail)) = body.split_once("x configured, recent average ") {
                if let Some(a) = tail.strip_suffix('x') {
                    return Cow::Owned(format!("DLSS 已配置 {n}x，近期平均 {a}x。"));
                }
            }
        }
        if let Some(reason) = rest.strip_prefix("error ") {
            return Cow::Owned(format!("DLSS 错误 {reason}"));
        }
    }
    // FSR's, with the version it runs by.
    if let Some(rest) = text.strip_prefix("FSR generates ") {
        if let Some((count, tail)) = rest.split_once(" to each frame (") {
            if let Some((times, more)) = tail.split_once("x), by ") {
                let ver = more.trim_end_matches('.');
                return Cow::Owned(format!("FSR 每帧生成 {count} 张（{times}x），由 {ver} 生成。"));
            }
        }
    }
    for (head, led) in [("default (", "默认（"), ("title (", "游戏（")] {
        if let Some(rest) = text.strip_prefix(head).and_then(|r| r.strip_suffix(')')) {
            return Cow::Owned(format!("{led}{}）", inner(rest)));
        }
    }
    if let Some(rest) = text.strip_prefix("now: ") {
        return Cow::Owned(format!("当前：{}", inner(rest)));
    }
    if let Some(rest) = text.strip_prefix("File: ") {
        return Cow::Owned(format!("文件：{rest}"));
    }
    if let Some(rest) = text.strip_prefix("Active (").and_then(|r| r.strip_suffix(").")) {
        if let Some((used, fell)) = rest.split_once(" upscalings, ") {
            if let Some(fell) = fell.strip_suffix(" SR fallbacks") {
                return Cow::Owned(format!("运行中（{used} 次超分，{fell} 次 SR 回退）。"));
            }
        }
    }
    if let Some(rest) = text
        .strip_prefix("Default: ")
        .and_then(|r| r.strip_suffix(". Applies immediately and saves to bindings.ini."))
    {
        return Cow::Owned(format!("默认：{}。立即生效并保存到 bindings.ini。", inner(rest)));
    }
    if let Some(rest) = text.strip_prefix("Takes effect at the next start (") {
        if let Some(why) = rest.strip_suffix(").") {
            return Cow::Owned(format!("下次启动时生效（{}）。", inner(why)));
        }
    }
    // ---- Status lines: DLSS, FSR, XeSS and frame generation ----
    if let Some(head) = text.strip_suffix(" answers.") {
        return Cow::Owned(format!("由 {head} 提供。"));
    }
    if let Some(why) = text.strip_prefix("Not there: ").and_then(|r| r.strip_suffix('.')) {
        return Cow::Owned(format!("不可用：{why}。"));
    }
    if let Some((head, why)) = text
        .strip_suffix('.')
        .and_then(|t| t.split_once(" not there: "))
    {
        return Cow::Owned(format!("{head} 不可用：{why}。"));
    }
    if let Some(head) = text
        .strip_suffix(": taken at the title's next present.")
    {
        return Cow::Owned(format!("{head}：在游戏下次呈现画面时生效。"));
    }
    if let Some(head) = text.strip_suffix(" on DLSS's picture.") {
        return Cow::Owned(format!("{head}，作用于 DLSS 画面。"));
    }
    if let Some(head) = text.strip_suffix(" on FSR's picture.") {
        return Cow::Owned(format!("{head}，作用于 FSR 画面。"));
    }
    if let Some(head) = text.strip_suffix(" on the title's picture.") {
        return Cow::Owned(format!("{head}，作用于游戏原画面。"));
    }
    for name in ["DLSS", "FSR"] {
        if let Some(rest) = text.strip_prefix(name).and_then(|r| r.strip_prefix(" generates ")) {
            if let Some((count, tail)) = rest.split_once(" to each frame (") {
                if let Some((times, more)) = tail.split_once("x); ") {
                    let pace = if more.starts_with("Streamline shows") {
                        "由 Streamline 呈现并控制节奏。"
                    } else {
                        ""
                    };
                    return Cow::Owned(format!(
                        "{name} 每帧生成 {count} 张（{times}x）。{pace}"
                    ));
                }
            }
        }
    }
    // The note the controls page leaves after a change: key -> value (file).
    if let Some((key, rest)) = text.split_once(" -> ") {
        if let Some((value, file)) = rest.rsplit_once(" (") {
            if let Some(file) = file.strip_suffix(')') {
                return Cow::Owned(format!("{key} → {}（{file}）", inner(value)));
            }
        }
    }
    if let Some(rest) = text.strip_prefix("Reset controls to defaults (").and_then(|r| r.strip_suffix(").")) {
        return Cow::Owned(format!("已恢复控制默认值（{rest}）。"));
    }
    if let Some(why) = text
        .strip_prefix("Could not save bindings.ini (")
        .and_then(|r| r.strip_suffix(")."))
    {
        return Cow::Owned(format!("无法保存 bindings.ini（{why}）。"));
    }
    if let Some(why) = text
        .strip_prefix("Could not reset bindings.ini (")
        .and_then(|r| r.strip_suffix(")."))
    {
        return Cow::Owned(format!("无法重置 bindings.ini（{why}）。"));
    }
    // "This run: default (on)." above the option's line.
    if let Some(rest) = text.strip_prefix("This run: ").and_then(|r| r.strip_suffix('.')) {
        return Cow::Owned(format!("本次运行：{}。", render(rest)));
    }
    // ---- 0.7.3: neural rendering's status, a scale and a reason ----
    if let Some(head) = text.strip_suffix(". Restart to retry.") {
        return Cow::Owned(format!("{}。重启后重试。", render(head)));
    }
    if let Some(rest) = text.strip_prefix("Active at ") {
        return Cow::Owned(format!("已启用：{}", render(rest)));
    }
    if let Some((head, tail)) = text.split_once(" Pending ") {
        return Cow::Owned(format!("{} 待生效：{}", render(head), render(tail)));
    }
    if let Some(head) = text.strip_suffix("% resolution.") {
        return Cow::Owned(format!("{head}% 分辨率。"));
    }
    if let Some(head) = text.strip_suffix("% resolution") {
        return Cow::Owned(format!("{head}% 分辨率"));
    }
    Cow::Borrowed(text)
}
