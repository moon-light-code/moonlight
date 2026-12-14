//! Simplified Chinese localization for the F10 in-game settings overlay.
//! Keeps `settings.ini` and `bindings.ini` keys/values in canonical English so
//! the launcher and existing user configs remain 100% compatible.

use larp_game::settings::{Setting, When};
use larp_gpu::overlay;

/// Wraps mixed CJK/ASCII text to `max_cols` overlay grid columns.
pub(super) fn wrap(text: &str, max_cols: usize) -> Vec<String> {
    if max_cols == 0 {
        return vec![String::new()];
    }
    let mut lines: Vec<String> = vec![String::new()];
    let mut col: usize = 0;

    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\n' {
            lines.push(String::new());
            col = 0;
            i += 1;
            continue;
        }
        if c.is_whitespace() {
            if col > 0 && col < max_cols {
                lines.last_mut().unwrap().push(' ');
                col += 1;
            }
            i += 1;
            continue;
        }
        // Keep contiguous ASCII non-whitespace tokens together when possible.
        if c.is_ascii() {
            let start = i;
            let mut token_w = 0;
            while i < chars.len() && chars[i].is_ascii() && !chars[i].is_whitespace() {
                token_w += overlay::char_columns(chars[i]) as usize;
                i += 1;
            }
            if col > 0 && col + token_w > max_cols && token_w <= max_cols {
                // Trim trailing space on previous line.
                let last = lines.last_mut().unwrap();
                if last.ends_with(' ') {
                    last.pop();
                }
                lines.push(String::new());
                col = 0;
            }
            for &tc in &chars[start..i] {
                let w = overlay::char_columns(tc) as usize;
                if col > 0 && col + w > max_cols {
                    lines.push(String::new());
                    col = 0;
                }
                lines.last_mut().unwrap().push(tc);
                col += w;
            }
        } else {
            let w = overlay::char_columns(c) as usize;
            if col > 0 && col + w > max_cols {
                let last = lines.last_mut().unwrap();
                if last.ends_with(' ') {
                    last.pop();
                }
                lines.push(String::new());
                col = 0;
            }
            lines.last_mut().unwrap().push(c);
            col += w;
            i += 1;
        }
    }
    lines
}

/// Truncates `text` from the left with `...` if its visual width exceeds `max_cols`.
pub(super) fn truncate_left(text: &str, max_cols: usize) -> String {
    if overlay::display_width(text) <= max_cols {
        return text.to_owned();
    }
    let budget = max_cols.saturating_sub(3);
    let mut used = 0usize;
    let mut rev_chars = Vec::new();
    for c in text.chars().rev() {
        let w = overlay::char_columns(c) as usize;
        if used + w > budget {
            break;
        }
        used += w;
        rev_chars.push(c);
    }
    rev_chars.reverse();
    let tail: String = rev_chars.into_iter().collect();
    format!("...{tail}")
}

/// Translates a `Setting`'s display label.
pub(super) fn setting_label(def: &Setting) -> &'static str {
    match def.key {
        "resolution" => "输出分辨率",
        "display_mode" => "窗口模式",
        "hdr" => "HDR10 高动态范围",
        "frame_rate" => "帧率上限",
        "upscaler" => "超分辨率方案",
        "upscaler_mode" => "超分辨率档位",
        "upscaler_sharpening" => "超分锐化强度",
        "upscaler_sharpener" => "DLSS 锐化滤镜",
        "ray_reconstruction" => "DLSS 光线重构 (RR)",
        "neural_rendering" => "DLSS 5 神经渲染",
        "neural_rendering_scale" => "DLSS 5 渲染精度",
        "frame_generation" => "帧生成倍率",
        "frame_generator" => "帧生成后端",
        "reflex" => "NVIDIA Reflex 低延迟",
        "frame_warp" => "Reflex 2 帧扭曲 (实验)",
        "texture_detail" => "流式纹理精度",
        "depth_of_field" => "景深模糊",
        "first_person" => "第一人称视角",
        "first_person_fov" => "第一人称视野",
        "vignette" => "画面暗角",
        "aim_vignette" => "瞄准与高速暗角",
        "dark_edges" => "屏幕边缘压暗",
        "heat_haze" => "空气热浪扭曲",
        "draw_scale" => "绘制距离缩放",
        "crowd_density" => "行人密度",
        "traffic_density" => "车辆交通密度",
        "scaling_mode" => "游戏内置渲染比例",
        "taa" => "游戏内置 TAA",
        "motion_blur" => "动态模糊",
        "motion_blur_limit" => "动态模糊上限",
        "motion_blur_scale" => "动态模糊强度",
        "gamma" => "伽马值 (Gamma)",
        "sync_interval" => "垂直同步间隔",
        "panel_scale" => "F9 性能面板缩放",
        // Untested / Advanced
        "desired_fps" => "目标帧率 (未实测)",
        "directional_shadow_quality" => "太阳阴影质量",
        "global_illumination_quality" => "全局光照质量",
        "graphics_quality_preset" => "画面质量预设",
        "lighting_quality" => "光照质量",
        "local_shadow_quality" => "局部光源阴影",
        "mirror_quality" => "镜面反射质量",
        "particle_quality" => "粒子特效质量",
        "reflection_quality" => "反射质量",
        "subsurface_scatter_quality" => "次表面散射 (皮肤)",
        "tessellation" => "曲面细分",
        "texture_quality" => "纹理质量",
        "volumetrics_quality" => "体积光与体积雾",
        "water_quality" => "水面质量",
        "async_compute_enabled" => "异步计算队列",
        "alpha_transmission" => "半透明透光质量",
        "bvh_quality" => "光追加速结构 (BVH)",
        "damage_models_enabled" => "载具与物体战损",
        "decal_quality" => "贴花质量",
        "decoration_resolution_shift" => "装饰贴图降级偏移",
        "deepsurface_quality" => "可形变地表 (雪/泥/沙)",
        "directional_screen_space_shadow_quality" => "太阳屏幕空间阴影",
        "fur_display_quality" => "毛发显示质量",
        "grass_lod" => "草地细节距离",
        "hair_gpu_memory_budget" => "毛发显存预算",
        "hair_simulation_quality" => "毛发物理模拟",
        "lod_scale" => "物体细节距离 (LOD)",
        "tex_lod_scale_global" => "全局贴图距离",
        "tex_lod_scale_mat_high" => "高精材质贴图距离",
        "tex_lod_scale_mat_med" => "中精材质贴图距离",
        "tex_lod_scale_mat_low" => "低精材质贴图距离",
        "tex_lod_scale_buildings" => "建筑贴图距离",
        "tex_lod_scale_objects" => "物件贴图距离",
        "tex_lod_scale_hd" => "高模贴图距离",
        "tex_lod_scale_orphan_hd" => "独立高模贴图距离",
        "tex_lod_scale_lod" => "远景贴图距离",
        "tex_lod_scale_slod1" => "超远景贴图 1 级",
        "tex_lod_scale_slod2" => "超远景贴图 2 级",
        "tex_lod_scale_slod3" => "超远景贴图 3 级",
        "tex_lod_scale_slod4" => "超远景贴图 4 级",
        "small_cull_threshold" => "小物体剔除阈值",
        "max_tex_upgrades_per_frame" => "每帧贴图升级上限",
        "texture_streaming_quality" => "纹理流式加载质量",
        "lens_flares_screen_res_div_exponent" => "镜头光晕分辨率降级",
        "ped_max_texture_quality" => "行人贴图上限",
        "ped_prop_max_texture_quality" => "行人配饰贴图上限",
        "pom_quality" => "视差遮挡贴图 (POM)",
        "rt_directional_shadows" => "光追太阳阴影",
        "rt_local_shadows" => "光追局部阴影",
        "rt_lod_light_shadows" => "光追远景光源阴影",
        "rt_dynamic_shadows" => "光追动态物体阴影",
        "shadow_alpha_shadow_quality" => "透光物体阴影质量",
        "shadow_alpha_tinted_shadows" => "透光彩色阴影",
        "shadow_grass_shadows" => "草地阴影质量",
        "shadow_long_shadows" => "长阴影效果",
        "shadow_particle_shadows" => "粒子阴影",
        "shadow_soft_shadows" => "柔和阴影",
        "sharpen_intensity" => "进阶锐化强度",
        "ssro_sample_count" => "屏幕空间反射采样",
        "transfer_queues_enabled" => "DMA 传输队列",
        "tree_quality" => "树木细节质量",
        "tree_tessellation_enabled" => "树木曲面细分",
        "imposter_quality" => "远景替身模型质量",
        "vehicle_lod_bias" => "载具细节距离偏移",
        "vehicle_max_texture_quality" => "载具贴图上限",
        "vehicle_hd_count" => "同屏高模载具上限",
        "volumetrics_lighting_quality" => "体积光照质量",
        "volumetrics_raymarch_resolution_unclamped" => "体积光全分辨率步进",
        "water_lighting_quality" => "水面光照质量",
        "water_reflection_res_x" => "水面反射宽度",
        "water_reflection_res_y" => "水面反射高度",
        "water_reflection_ssr" => "水面屏幕空间反射",
        "water_simulation_quality" => "水流模拟质量",
        "water_surface_wave_sim_quality" => "水面波浪模拟",
        "water_tessellation_quality" => "水面曲面细分",
        "weapon_max_texture_quality" => "武器贴图上限",
        "world_height_shadow_quality" => "地形高度图阴影",
        "map_msaa" => "小地图多重采样",
        "vrs_enabled" => "可变速率着色 (VRS)",
        "timecycle_quality" => "昼夜天气光影质量",
        "manual_mip_bias" => "手动贴图 MIP 偏移",
        _ => def.label,
    }
}

/// Translates a `Setting`'s description (`about`).
pub(super) fn setting_about(def: &Setting) -> &'static str {
    match def.key {
        "resolution" => "游戏输出分辨率（窗口与后台缓冲尺寸，超分渲染尺寸以此为基准）。",
        "display_mode" => {
            "无边框全屏：铺满屏幕、支持 Direct Flip 且秒切 Alt+Tab（默认）。窗口化：带边框可拖动窗口。游戏内可按 Alt+Enter 切换。"
        }
        "hdr" => "HDR10 输出（BT.2020 PQ）。需先在 Windows 显示设置中开启 HDR，否则自动回退 SDR。",
        "frame_rate" => "游戏原生目标帧率上限（影响游戏帧间隔与物理时钟步长）。",
        "upscaler" => {
            "关闭则使用游戏自带 TAAU。选择 DLSS、FSR 或 XeSS 可启用高质量超分辨率并自由调节渲染比例。"
        }
        "upscaler_mode" => {
            "原生即 DLAA 抗锯齿（DLSS）。Series S 实验性支持最高 2560x1440。1080P 下质量档内部渲染为 1280x720。"
        }
        "upscaler_sharpening" => {
            "超分画面锐化强度（关闭至 1.0）：DLSS 下使用 AMD RCAS/CAS，FSR 下使用内置 RCAS。"
        }
        "upscaler_sharpener" => {
            "DLSS 配套锐化滤镜：AMD RCAS（抗振铃+降噪，默认）或 AMD CAS（对比度自适应微细节），实时切换。"
        }
        "ray_reconstruction" => {
            "使用 DLSS 光线重构对光追反射与阴影进行 AI 降噪，需要 nvngx_dlssd.dll。"
        }
        "neural_rendering" => {
            "实验性 DLSS 5 神经渲染（默认关闭）。需原生 Windows + 超分，RTX 50 用官方签名版，RTX 20/30/40 用 openNR 版。"
        }
        "neural_rendering_scale" => {
            "设置 DLSS 5 神经渲染模型分辨率。降低可减轻 GPU 负载，显示输出分辨率保持不变。"
        }
        "frame_generation" => {
            "在每帧原生画面间插帧（2x~4x；FSR 为 2x；XeSS 在 N/A 卡为 2x）。需同时开启 DLSS/FSR/XeSS 超分。"
        }
        "frame_generator" => {
            "选择帧生成引擎：NVIDIA DLSS（Streamline / MFG-Unlocker）、AMD FSR（全卡 2x）或 Intel XeSS（重启生效）。"
        }
        "reflex" => {
            "NVIDIA 低延迟模式，尽量推迟每帧采样以降低操作延迟；开启+增强还会锁定显卡高频。"
        }
        "frame_warp" => {
            "实验性 NVIDIA Reflex 2 帧扭曲（需 nvngx_latewarp.dll），显示前按最新视角重投影 3D 画面且不扭曲 HUD。"
        }
        "texture_detail" => {
            "将流式贴图全局降级 1~2 档以大幅节省显存（每降 1 级约省 75% 近景贴图显存），显存爆满时使用。"
        }
        "depth_of_field" => "实验性。关闭后去除景深背景虚化，画面远近全部清晰锐利。",
        "first_person" => {
            "在步行与驾驶时切换至第一人称视角，游戏内也可按 F7 快捷切换（仅 1.0.2.1）。"
        }
        "first_person_fov" => "第一人称 16:9 基准水平视野角度（70~120 度），不影响瞄准缩放。",
        "vignette" => "实验性。关闭后不再对画面四角压暗。",
        "aim_vignette" => {
            "实验性（仅 1.0.2.1）。关闭后瞄准与高速移动时不再叠加四周黑边暗角与曝光偏移。"
        }
        "dark_edges" => "实验性。关闭后去除屏幕上下及两侧的暗边渐变；若出现方块异常请重新开启。",
        "heat_haze" => "实验性。关闭后跳过空气热浪扭曲失真，保留天空与大气散射效果。",
        "draw_scale" => {
            "实时缩放物体/草地细节距离与小物体剔除，低于 100% 可显著降低 CPU 绘制开销。"
        }
        "crowd_density" => "实时调节环境行人生成密度（0%~150%），降低可减轻 CPU AI 与绘制压力。",
        "traffic_density" => {
            "实时调节道路与停放车辆密度（0%~150%），降低可减轻 CPU 物理与绘制压力。"
        }
        "scaling_mode" => "游戏自带的内部渲染比例；开启 DLSS/FSR/XeSS 时由超分档位接管。",
        "taa" => "游戏内置时间抗锯齿（0 关闭，1 游戏默认，2 增强）。",
        "motion_blur" => "开关游戏自带的镜头与物体动态模糊效果。",
        "motion_blur_limit" => "限制动态模糊的最大拖影长度（游戏默认为 16）。",
        "motion_blur_scale" => "动态模糊强度系数（游戏默认为 1）。",
        "gamma" => "画面伽马亮度曲线，游戏默认值 15 对应 2.4。",
        "sync_interval" => "垂直同步刷新间隔，仅在帧率上限为 0 时决定帧率。",
        "panel_scale" => "调整左上角 F9 性能监控面板及文字大小（75%~200%）。",
        "desired_fps" => "游戏内保留的目标帧率字段（未确认有读取点）。",
        "directional_shadow_quality" => "太阳平行光阴影质量。",
        "global_illumination_quality" => "全局光照（GI）质量。",
        "graphics_quality_preset" => "游戏内画质预设编号（未确认有读取点）。",
        "lighting_quality" => "场景光照质量。",
        "local_shadow_quality" => "路灯/车灯等局部光源阴影质量。",
        "mirror_quality" => "镜面反射渲染质量。",
        "particle_quality" => "烟雾、火花等粒子特效质量。",
        "reflection_quality" => "环境反射质量（游戏中实时修改曾有崩溃报告，需下次启动生效）。",
        "subsurface_scatter_quality" => "人物皮肤等材质的次表面散射质量。",
        "tessellation" => "几何表面曲面细分等级。",
        "texture_quality" => "纹理质量字段（未确认有读取点）。",
        "volumetrics_quality" => "体积雾、丁达尔光束等体积特效质量。",
        "water_quality" => "水面整体渲染质量。",
        "async_compute_enabled" => "允许游戏使用异步计算队列并行处理着色器。",
        "alpha_transmission" => "树叶、布料等半透明薄表面的透光质量。",
        "bvh_quality" => "光线追踪 BVH 加速结构细节质量。",
        "damage_models_enabled" => "载具与场景物体的实时战损变形模型。",
        "decal_quality" => "弹孔、胎痕等表面贴花质量。",
        "decoration_resolution_shift" => "装饰性贴图的分辨率降级位移（数值越大越低）。",
        "deepsurface_quality" => "雪地、泥地、沙地等可形变地表细节质量。",
        "directional_screen_space_shadow_quality" => "太阳屏幕空间接触阴影质量。",
        "fur_display_quality" => "动物与衣物毛发显示质量。",
        "grass_lod" => "草地植被细节渲染距离倍率。",
        "hair_gpu_memory_budget" => "毛发渲染的显存预算等级。",
        "hair_simulation_quality" => "人物头发物理模拟质量。",
        "lod_scale" => "场景物体几何细节距离倍率。",
        "tex_lod_scale_global" => "全部贴图的细节加载距离倍率。",
        "tex_lod_scale_mat_high" => "高精度材质的贴图细节距离倍率。",
        "tex_lod_scale_mat_med" => "中精度材质的贴图细节距离倍率。",
        "tex_lod_scale_mat_low" => "低精度材质的贴图细节距离倍率。",
        "tex_lod_scale_buildings" => "建筑贴图的细节加载距离倍率。",
        "tex_lod_scale_objects" => "场景物件贴图的细节加载距离倍率。",
        "tex_lod_scale_hd" => "高精度模型的贴图细节距离倍率。",
        "tex_lod_scale_orphan_hd" => "独立高模的贴图细节距离倍率。",
        "tex_lod_scale_lod" => "远景模型的贴图细节距离倍率。",
        "tex_lod_scale_slod1" => "超远景 1 级贴图距离倍率。",
        "tex_lod_scale_slod2" => "超远景 2 级贴图距离倍率。",
        "tex_lod_scale_slod3" => "超远景 3 级贴图距离倍率。",
        "tex_lod_scale_slod4" => "超远景 4 级贴图距离倍率。",
        "small_cull_threshold" => "小于该尺寸的小物体将被剔除不绘制。",
        "max_tex_upgrades_per_frame" => "每帧最多允许流式升级的贴图数量。",
        "texture_streaming_quality" => "贴图流式加载策略质量。",
        "lens_flares_screen_res_div_exponent" => "镜头光晕分辨率降级倍数（2 的幂次）。",
        "ped_max_texture_quality" => "行人模型的最高贴图质量限制。",
        "ped_prop_max_texture_quality" => "行人配饰的最高贴图质量限制。",
        "pom_quality" => "视差遮挡贴图（凹凸立体感）质量。",
        "rt_directional_shadows" => "光线追踪太阳阴影质量。",
        "rt_local_shadows" => "光线追踪局部光源阴影质量。",
        "rt_lod_light_shadows" => "光线追踪远景光源阴影开关。",
        "rt_dynamic_shadows" => "光线追踪动态移动物体阴影开关。",
        "shadow_alpha_shadow_quality" => "树叶等半透明物体投射阴影的质量。",
        "shadow_alpha_tinted_shadows" => "透光物体投射带色彩阴影的开关。",
        "shadow_grass_shadows" => "草地投射与接收阴影的质量。",
        "shadow_long_shadows" => "日出日落长阴影效果开关。",
        "shadow_particle_shadows" => "粒子特效投射阴影开关。",
        "shadow_soft_shadows" => "柔和阴影滤波质量。",
        "sharpen_intensity" => "进阶图形段中的第二组锐化强度（未确认有读取点）。",
        "ssro_sample_count" => "屏幕空间反射与遮蔽的采样次数。",
        "transfer_queues_enabled" => "允许游戏使用独立传输队列搬运数据。",
        "tree_quality" => "树木枝叶与模型细节质量。",
        "tree_tessellation_enabled" => "树木几何曲面细分开关。",
        "imposter_quality" => "极远景平面替身模型质量。",
        "vehicle_lod_bias" => "载具细节切换距离偏移。",
        "vehicle_max_texture_quality" => "载具最高贴图质量限制。",
        "vehicle_hd_count" => "同屏高精度载具模型数量上限。",
        "volumetrics_lighting_quality" => "体积雾与体积云的光照计算质量。",
        "volumetrics_raymarch_resolution_unclamped" => {
            "不限制体积光光线步进分辨率（画质更高但开销大）。"
        }
        "water_lighting_quality" => "水面光照与折射质量。",
        "water_reflection_res_x" => "水面反射纹理水平分辨率。",
        "water_reflection_res_y" => "水面反射纹理垂直分辨率。",
        "water_reflection_ssr" => "水面屏幕空间反射开关。",
        "water_simulation_quality" => "水流物理模拟质量。",
        "water_surface_wave_sim_quality" => "水面波浪起伏模拟质量。",
        "water_tessellation_quality" => "水面网格曲面细分质量。",
        "weapon_max_texture_quality" => "武器最高贴图质量限制。",
        "world_height_shadow_quality" => "大世界地形高度图阴影质量。",
        "map_msaa" => "暂停地图与小地图抗锯齿开关。",
        "vrs_enabled" => "可变速率着色（VRS）开关。",
        "timecycle_quality" => "昼夜循环与天气氛围效果质量。",
        "manual_mip_bias" => "手动贴图 MIP 清晰度偏移（负值更锐利如 -0.5，正值更柔和）。",
        _ => def.about,
    }
}

/// Translates a displayed value text (e.g., `off`, `quality`, `default (off)`, `title (high)`)
/// into Chinese.
pub(super) fn display_value(text: &str) -> String {
    if let Some(inner) = text
        .strip_prefix("default (")
        .and_then(|s| s.strip_suffix(')'))
    {
        return format!("默认 ({})", translate_token(inner));
    }
    if let Some(inner) = text
        .strip_prefix("title (")
        .and_then(|s| s.strip_suffix(')'))
    {
        return format!("游戏 ({})", translate_token(inner));
    }
    if let Some(deg) = text.strip_suffix(" deg") {
        return format!("{deg}°");
    }
    translate_token(text)
}

fn translate_token(s: &str) -> String {
    match s {
        "title" => "游戏默认".into(),
        "Game default" => "游戏默认".into(),
        "Game Default (TAAU)" => "游戏默认 (TAAU)".into(),
        "default" => "默认".into(),
        "off" => "关闭".into(),
        "on" => "开启".into(),
        "boost" => "开启+增强".into(),
        "auto" => "自动".into(),
        "auto (1.5s)" => "自动 (1.5秒)".into(),
        "borderless" => "无边框全屏".into(),
        "windowed" => "窗口化".into(),
        "native" => "原生 (DLAA)".into(),
        "ultra quality" => "超高画质".into(),
        "quality" => "质量".into(),
        "balanced" => "均衡".into(),
        "performance" => "性能".into(),
        "ultra performance" => "超高性能".into(),
        "full" => "最高".into(),
        "1 level down" => "降 1 级".into(),
        "2 levels down" => "降 2 级".into(),
        "low" => "低".into(),
        "medium" => "中".into(),
        "high" => "高".into(),
        "ultra" => "极高".into(),
        "game" => "游戏默认".into(),
        "rcas" => "AMD RCAS".into(),
        "cas" => "AMD CAS".into(),
        "dlss" => "DLSS".into(),
        "fsr" => "FSR".into(),
        "xess" => "XeSS".into(),
        "tap" => "自动连点 A".into(),
        "holda" => "长按 A".into(),
        "click" => "点按 LS".into(),
        "hold" => "长按 LS".into(),
        "keys" => "键盘图标".into(),
        "xbox" => "Xbox 手柄".into(),
        "playstation" => "PS 手柄".into(),
        "DLSS where the card has it, else FSR" => "DLSS/FSR自动".into(),
        other => other.to_owned(),
    }
}

/// Translates `When` into a Chinese explanation for the F10 footer.
pub(super) fn when_desc(when: When) -> String {
    match when {
        When::Now => "立即生效。".into(),
        When::Reset => "立即生效：游戏将重建渲染器资源。".into(),
        When::Start(why) => {
            let reason = match why {
                "the title makes its window and back buffers at this size once, at start" => {
                    "窗口与后台缓冲仅在启动时按此尺寸创建一次"
                }
                "the title queries HDR capability once at startup" => {
                    "游戏仅在启动时检测一次 HDR 能力"
                }
                "the title's shaders are translated with it once, at start" => {
                    "着色器在启动时按此选项翻译一次"
                }
                "the title's code is patched for it once, before it runs" => {
                    "游戏代码在运行前按此选项修补一次"
                }
                "a crash was reported after changing reflections during play" => {
                    "游玩中切换反射质量曾导致崩溃"
                }
                "the title's settings are not changed live" => "此项不支持运行时热更新",
                "no hook of the condition of the settings manager's update" => {
                    "未挂钩游戏设置管理器更新条件"
                }
                "none of DLSS, FSR and XeSS is there, or no hook of the title's frame reset" => {
                    "未检测到 DLSS/FSR/XeSS 或未挂钩游戏帧重置"
                }
                other => other,
            };
            format!("下次启动生效（{reason}）。")
        }
    }
}

/// Translates keybind metadata in the F10 Controls tab.
pub(super) fn control_bind(
    key: &str,
    fallback_label: &'static str,
    fallback_about: &'static str,
) -> (&'static str, &'static str) {
    match key {
        "MoveUp" => (
            "前进 / 油门 (LS 上)",
            "步行前进，开启键盘驾驶时为载具油门。",
        ),
        "MoveDown" => (
            "后退 / 刹车 (LS 下)",
            "步行后退，开启键盘驾驶时为刹车/倒车。",
        ),
        "MoveLeft" => ("左移 / 左转", "左摇杆向左。"),
        "MoveRight" => ("右移 / 右转", "左摇杆向右。"),
        "Sprint" => (
            "自动冲刺 (可选)",
            "专用冲刺键（配合冲刺模式使用）；默认无，因 A 键已绑定 Shift/Enter。",
        ),
        "RT" => (
            "射击 / 右扳机 (RT)",
            "鼠标左键。按住 O 可半按 RT，搭配 9/0 调节力度。",
        ),
        "LT" => (
            "瞄准 / 左扳机 (LT)",
            "鼠标右键。按住 U 可半按 LT，搭配 7/8 调节力度。",
        ),
        "A" => (
            "奔跑 / 确认 (A)",
            "Xbox A 键：冲刺、加速游泳、菜单确认（默认 Shift, Enter）。",
        ),
        "B" => (
            "换弹 / 取消 (B)",
            "Xbox B 键：装弹、返回/取消（默认 R, Backspace）。",
        ),
        "X" => (
            "跳跃 / 近战 (X)",
            "Xbox X 键：跳跃、攀爬、船跳、自动驾驶、车内切枪。",
        ),
        "Y" => ("上下车 (Y)", "Xbox Y 键：进入/离开载具。"),
        "LB" => ("武器轮盘 (LB)", "Xbox 左肩键：呼出武器/装备轮盘。"),
        "RB" => ("掩体 / 车载开火 (RB)", "Xbox 右肩键：进入掩体或车载射击。"),
        "LS" => (
            "下蹲 / 压车 (LS)",
            "步行下蹲；驾驶时用 Shift/Ctrl 压车；飞行时优先使用俯仰键。",
        ),
        "RS" => ("向后看 (RS)", "Xbox 右摇杆按下。"),
        "Focus" => ("专注 / 特殊能力 (LS+RS)", "一键同时触发 LS + RS。"),
        "Menu" => ("暂停菜单 (Start)", "打开游戏暂停菜单。"),
        "View" => (
            "切换视角 / 地图 (View)",
            "切换视角距离，或在飞行器中打开地图。",
        ),
        "DpadUp" => ("十字键上 (手机)", "十字键上 / 掏出手机。"),
        "DpadDown" => ("十字键下 (快捷栏)", "十字键下 / 快捷导航与扩展小地图。"),
        "DpadLeft" => ("十字键左", "十字键左 / 载具菜单。"),
        "DpadRight" => ("十字键右 / 互动", "十字键右 / 情境交互与同伴菜单。"),
        "Horn" => ("鸣笛喇叭", "驾驶时按喇叭（Ctrl 和 Shift 默认留给压车）。"),
        "Handbrake" => (
            "驾驶手刹 (A)",
            "开启键盘驾驶时的陆地载具手刹（船只仍用 Space 跳跃）。",
        ),
        "AircraftYawLeft" => ("飞行器左偏航 (X)", "开启键盘驾驶时的飞行器左偏航。"),
        "AircraftYawRight" => ("飞行器右偏航 (B)", "开启键盘驾驶时的飞行器右偏航。"),
        "AircraftPitchForward" => (
            "飞行器俯冲 (机头向下)",
            "压低机头；同时绑定正反俯仰后 W/S 可专门控制油门。",
        ),
        "AircraftPitchBack" => (
            "飞行器拉升 (机头向上)",
            "抬高机头；清空任一俯仰键将恢复 W/S 控制俯仰。",
        ),
        "AircraftGear" => (
            "飞行器起落架 (LS)",
            "驾驶飞机时收放起落架，优先级高于快速投掷。",
        ),
        "Headlights" => (
            "车灯开关 (原生键鼠)",
            "车内直接开关大灯而不会低头躲避（需开启原生 PC 动作）。",
        ),
        "QuickThrow" => (
            "快速投掷 / 引爆",
            "瞄准时快速投掷与引爆炸药（需开启原生 PC 动作）。",
        ),
        "SwitchShoulder" => (
            "切换左右肩视角",
            "步行瞄准时直接切换左右肩且不会误跳（需开启原生 PC 动作）。",
        ),
        "Dive" => (
            "游泳下潜 (原生键鼠)",
            "游泳时直接下潜（需开启原生 PC 动作）。",
        ),
        "VehicleAim" => (
            "车载射击瞄准",
            "车内/船上右键瞄准而不误触刹车或武器轮盘（需开启原生 PC 动作）。",
        ),
        "RightStickMouse" => (
            "鼠标模拟右摇杆",
            "按住后可用鼠标 360 度平滑控制右摇杆（撬锁/钓鱼/接线小游戏）。",
        ),
        "LookUp" => ("右摇杆上 (小游戏)", "键盘模拟右摇杆上（撬锁/接线小游戏）。"),
        "LookDown" => ("右摇杆下 (小游戏)", "键盘模拟右摇杆下（撬锁/接线小游戏）。"),
        "LookLeft" => ("右摇杆左 (小游戏)", "键盘模拟右摇杆左（撬锁/接线小游戏）。"),
        "LookRight" => ("右摇杆右 (小游戏)", "键盘模拟右摇杆右（撬锁/接线小游戏）。"),
        _ => (fallback_label, fallback_about),
    }
}

/// Translates live status lines returned by `ours_status()` into concise Chinese.
pub(super) fn translate_status(status: String) -> String {
    if status.is_empty() {
        return status;
    }
    let s = status.as_str();
    if s.contains("Install DLSS 5 NR via Get Runtimes") {
        return "DLSS 5 未安装：请在启动器「获取运行库」中安装 DLSS 5 NR。".into();
    }
    if s.contains("Enable DLSS, FSR or XeSS upscaling to use Neural Rendering") {
        return "请先开启 DLSS、FSR 或 XeSS 超分辨率，再启用 DLSS 5 神经渲染。".into();
    }
    if s.contains("Requires GeForce RTX 20/30/40/50 on native Windows") {
        return "需要原生 Windows 与 GeForce RTX 20/30/40/50 显卡。".into();
    }
    if s.contains("Invalid openNR DLL") {
        return "openNR DLL 校验失败，请在启动器「获取运行库」中重新安装。".into();
    }
    if s.contains("Invalid NVIDIA signature on nvngx_dlssnr.dll") {
        return "nvngx_dlssnr.dll 的 NVIDIA 签名无效。".into();
    }
    if s.contains("Cannot load openNR") {
        return "无法加载 openNR，请检查「获取运行库」中的 DLSS 5 安装状态。".into();
    }
    if s.contains("NGX did not offer DLSS 5") {
        return "NGX 未提供 DLSS 5 支持，请检查显卡驱动 (610.88+) 与运行库。".into();
    }
    if s.starts_with("Active: HDR10 (paper white ") {
        return status
            .replace("Active: HDR10 (paper white ", "HDR10 已激活（纸白亮度 ")
            .replace(" nits).", " 尼特）。");
    }
    if s.starts_with("Requested, but Windows HDR is off") {
        return "已请求 HDR，但当前显示器未开启 Windows HDR（回退 SDR）。".into();
    }
    if s.contains("HDR10 active") {
        return status.replace("HDR10 active", "HDR10 已激活");
    }
    if s.contains("HDR10:") {
        return status.replace("off", "已关闭").replace(
            "display is SDR",
            "当前显示器未开启 Windows HDR (已回退 SDR)",
        );
    }
    if s == "Paused while XeSS frame generation uses Intel XeLL." {
        return "XeSS 帧生成正在使用 Intel XeLL，Reflex 已暂停。".into();
    }
    if s == "Given to the driver at the title's next frame." {
        return "将在游戏下一帧提交给显卡驱动。".into();
    }
    if s == "The driver refused the mode." {
        return "显卡驱动拒绝了该模式。".into();
    }
    if s.starts_with("nvngx_latewarp.dll not found") {
        return "未找到 nvngx_latewarp.dll（请放入 dlss/ 或 streamline/）。".into();
    }
    if s.starts_with("NVIDIA Reflex 2 (calibrating") {
        return "NVIDIA Reflex 2（正在校准视角...）".into();
    }
    if s.starts_with("NVIDIA Reflex 2 (NGX)") {
        return status.replace("input age", "输入延迟").replace(" deg", "°");
    }
    if s.starts_with("DLSS neural rendering:") || s.starts_with("DLSS 5:") {
        return status
            .replace("DLSS neural rendering:", "DLSS 5 神经渲染:")
            .replace("active", "运行中")
            .replace("off", "已关闭")
            .replace("waiting", "等待中")
            .replace("ready", "就绪");
    }
    if s.starts_with("DLSS")
        || s.starts_with("FSR")
        || s.starts_with("XeSS")
        || s.starts_with("Render")
    {
        return status
            .replace("Render:", "渲染:")
            .replace("running", "运行中")
            .replace("active", "运行中")
            .replace("ready", "就绪")
            .replace("waiting", "等待中")
            .replace("off", "已关闭");
    }
    status
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::gameinput::mnk;
    use larp_game::settings::SETTINGS;

    #[test]
    fn parse_overlay_lang_handles_zh_and_en_variants() {
        use overlay::OverlayLang;
        assert_eq!(
            overlay::parse_overlay_lang("zh-CN"),
            Some(OverlayLang::ZhCn)
        );
        assert_eq!(
            overlay::parse_overlay_lang("zh_cn"),
            Some(OverlayLang::ZhCn)
        );
        assert_eq!(
            overlay::parse_overlay_lang("zh-Hans"),
            Some(OverlayLang::ZhCn)
        );
        assert_eq!(overlay::parse_overlay_lang("zh"), Some(OverlayLang::ZhCn));
        assert_eq!(overlay::parse_overlay_lang("en"), Some(OverlayLang::En));
        assert_eq!(overlay::parse_overlay_lang("en-US"), Some(OverlayLang::En));
        assert_eq!(overlay::parse_overlay_lang("auto"), None);
        assert_eq!(overlay::parse_overlay_lang(""), None);
    }

    #[test]
    fn all_zh_labels_and_descriptions_fit_f10_grid() {
        const MAX_LABEL: usize = 31; // VALUE_AT (34) - LABEL_AT (2) - 1 gap
        const MAX_ABOUT_COLS: usize = 74; // COLUMNS (76) - 2
        for def in SETTINGS {
            let lbl = setting_label(def);
            assert!(
                overlay::display_width(lbl) <= MAX_LABEL,
                "label too wide for {}: '{}' ({})",
                def.key,
                lbl,
                overlay::display_width(lbl)
            );
            let lines = wrap(setting_about(def), MAX_ABOUT_COLS);
            assert!(
                lines.len() <= 2,
                "about exceeds 2 lines for {}: {:?}",
                def.key,
                lines
            );
            for line in &lines {
                assert!(
                    overlay::display_width(line) <= MAX_ABOUT_COLS,
                    "wrapped line too wide for {}: '{}'",
                    def.key,
                    line
                );
            }
        }
        for meta in mnk::CONTROLS {
            let (lbl, about) = control_bind(meta.key, meta.label, meta.about);
            assert!(
                overlay::display_width(lbl) <= MAX_LABEL,
                "control label too wide for {}: '{}'",
                meta.key,
                lbl
            );
            let lines = wrap(about, MAX_ABOUT_COLS);
            assert!(
                lines.len() <= 2,
                "control about exceeds 2 lines for {}: {:?}",
                meta.key,
                lines
            );
        }
    }

    #[test]
    fn display_value_translates_title_and_default_wrappers() {
        assert_eq!(display_value("title"), "游戏默认");
        assert_eq!(display_value("title (high)"), "游戏 (高)");
        assert_eq!(display_value("title (on)"), "游戏 (开启)");
        assert_eq!(display_value("title (off)"), "游戏 (关闭)");
        assert_eq!(display_value("title (100%)"), "游戏 (100%)");
        assert_eq!(display_value("default (off)"), "默认 (关闭)");
        assert_eq!(display_value("Game default"), "游戏默认");
        assert_eq!(display_value("Game Default (TAAU)"), "游戏默认 (TAAU)");
        assert_eq!(display_value("90 deg"), "90°");
    }

    #[test]
    fn truncate_left_respects_display_width() {
        let s =
            "配置文件: C:\\Users\\Administrator\\AppData\\Roaming\\app.skuza.vodka\\bindings.ini";
        let out = truncate_left(s, 40);
        assert!(overlay::display_width(&out) <= 40);
        assert!(out.starts_with("..."));
    }
}
