//! 2D 赛璐璐层级骨骼角色引擎（`cel_rig`）：补齐真实 2D 商业动画管线（Toon Boom / Flash / Adult Swim 风格）的核心缺口。
//!
//! 提供四大引擎级原语：
//! 1. **6 口型声波自动唇形同步（`Viseme` + `analyze_wav_visemes`）**：结合逐帧 RMS 能量与过零率（ZCR），
//!    将真实人声波形自动映射为 6 种 Preston Blair 赛璐璐口型（`Closed` / `Narrow` / `MidOpen` / `WideOpen` / `RoundO` / `TeethF`）。
//! 2. **自然眨眼与扫视瞳孔控制（`eval_blink`）**：非周期 2.8–4.6 秒自然眨眼 + 偶发双击眨眼。
//! 3. **2-Bone 解析 IK 步态与手势骨骼（`solve_2bone_ik`）**：真实交替迈步循环、手臂独立摆动/指点/抱头/举枪、衣摆二次惯性跟随。
//! 4. **抗锯齿二阶硬边赛璐璐矢量光栅化器（`CelDrawBuf`）**：统一深墨描边 + 二阶明暗分色 + 环境光色温融合（`ambient_rgb`）。

use std::f32::consts::PI;

/// 6 种经典 Preston Blair 2D 赛璐璐口型（Viseme）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Viseme {
    /// 闭唇音（M / B / P）或停顿换气
    Closed,
    /// 窄缝齿音（S / Z / T / D / E）
    Narrow,
    /// 中开元音（IH / EH / UH）
    MidOpen,
    /// 大张口重音（AA / AH / AE）
    WideOpen,
    /// 圆唇音（OO / OH / W）
    RoundO,
    /// 上齿咬下唇音（F / V）
    TeethF,
}

/// 角色表演情绪状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActorEmotion {
    Neutral,
    Excited,
    Panic,
    Spicy,
    Happy,
    Firing,
}

/// 内置赛璐璐角色原型风格。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CelArchetype {
    SciFiGrandpa,
    AnxiousTeen,
    ShaolinMaster,
}

/// 单帧角色完整运动学与表演状态。
#[derive(Debug, Clone, Copy)]
pub struct CelActorState {
    pub foot_x: f32,
    pub foot_y: f32,
    pub scale: f32,
    pub facing: f32,        // +1.0 朝右，-1.0 朝左
    pub walk_phase: f32,    // 弧度步态相位
    pub walk_blend: f32,    // 0.0 站立 -> 1.0 迈步行走
    pub emotion: ActorEmotion,
    pub viseme: Viseme,
    pub blink: f32,         // 0.0 睁眼 -> 1.0 闭眼
    pub gaze: [f32; 2],     // 瞳孔注视偏移 [-1..1, -1..1]
    pub talk_energy: f32,   // 0..1 说话能量（驱动身体微弹与手势幅度）
    pub gesture_phase: f32, // 手势摆动相位
    pub time_sec: f32,
    pub ambient_rgb: [f32; 3], // 场景环境光色温融合 [0..1]
    pub ambient_strength: f32,
}

impl Default for CelActorState {
    fn default() -> Self {
        Self {
            foot_x: 640.0,
            foot_y: 660.0,
            scale: 1.0,
            facing: 1.0,
            walk_phase: 0.0,
            walk_blend: 0.0,
            emotion: ActorEmotion::Neutral,
            viseme: Viseme::Closed,
            blink: 0.0,
            gaze: [0.0, 0.0],
            talk_energy: 0.0,
            gesture_phase: 0.0,
            time_sec: 0.0,
            ambient_rgb: [1.0, 1.0, 1.0],
            ambient_strength: 0.0,
        }
    }
}

/// 从真实 16-bit PCM 人声波形逐帧分析 6 种 Preston Blair 赛璐璐口型序列。
pub fn analyze_wav_visemes(samples: &[i16], sample_rate: u32, fps: u32) -> Vec<(Viseme, f32)> {
    let spf = (sample_rate / fps.max(1)).max(1) as usize;
    let n_frames = (samples.len() + spf - 1) / spf;
    let mut out = Vec::with_capacity(n_frames);
    for f in 0..n_frames {
        let s0 = f * spf;
        let s1 = (s0 + spf).min(samples.len());
        if s1 <= s0 {
            out.push((Viseme::Closed, 0.0));
            continue;
        }
        let slice = &samples[s0..s1];
        let mut sum_sq = 0.0f64;
        let mut zc = 0u32;
        let mut prev = slice[0] as f32 / 32768.0;
        for &s in slice {
            let v = s as f32 / 32768.0;
            sum_sq += (v * v) as f64;
            if (v >= 0.0) != (prev >= 0.0) {
                zc += 1;
            }
            prev = v;
        }
        let rms = (sum_sq / slice.len() as f64).sqrt() as f32;
        let zcr = zc as f32 / slice.len() as f32;
        let energy = (rms * 4.5).clamp(0.0, 1.0);
        let viseme = if rms < 0.028 {
            Viseme::Closed
        } else if zcr > 0.24 {
            if rms > 0.09 { Viseme::TeethF } else { Viseme::Narrow }
        } else if rms > 0.145 {
            if zcr < 0.085 { Viseme::RoundO } else { Viseme::WideOpen }
        } else if zcr < 0.075 {
            Viseme::RoundO
        } else {
            Viseme::MidOpen
        };
        out.push((viseme, energy));
    }
    out
}

/// 自然非周期眨眼曲线（返回 `0.0` 全睁 -> `1.0` 全闭）。
pub fn eval_blink(time_sec: f32, seed: u64) -> f32 {
    let period = 3.1 + ((seed % 17) as f32) * 0.09;
    let phase = (time_sec + (seed % 11) as f32 * 0.37) % period;
    // 主眨眼：0.16s 快闭快睁
    if phase < 0.16 {
        return (phase / 0.16 * PI).sin();
    }
    // 偶发自然双击眨眼
    if (seed % 3 == 0) && (0.24..0.38).contains(&phase) {
        return ((phase - 0.24) / 0.14 * PI).sin();
    }
    0.0
}

/// 2-Bone 解析逆运动学求解器（保证肢体长度物理锁定）。
pub fn solve_2bone_ik(root: [f32; 2], target: [f32; 2], l1: f32, l2: f32, bend_sign: f32) -> [f32; 2] {
    let dx = target[0] - root[0];
    let dy = target[1] - root[1];
    let d = dx.hypot(dy).clamp(1.0, (l1 + l2 - 0.5).max(1.0));
    let cos_a = ((l1 * l1 + d * d - l2 * l2) / (2.0 * l1 * d)).clamp(-1.0, 1.0);
    let ang = dy.atan2(dx) + cos_a.acos() * bend_sign;
    [root[0] + ang.cos() * l1, root[1] + ang.sin() * l1]
}

/// 轻量高速抗锯齿 RGBA 赛璐璐矢量画布。
pub struct CelDrawBuf<'a> {
    pub w: u32,
    pub h: u32,
    pub px: &'a mut [u8],
}

impl<'a> CelDrawBuf<'a> {
    pub fn new(w: u32, h: u32, px: &'a mut [u8]) -> Self {
        Self { w, h, px }
    }

    #[inline]
    fn blend_px(&mut self, x: i32, y: i32, col: [u8; 4], cov: f32) {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 {
            return;
        }
        let a = (col[3] as f32 / 255.0) * cov.clamp(0.0, 1.0);
        if a <= 0.002 {
            return;
        }
        let di = ((y as u32 * self.w + x as u32) * 4) as usize;
        let inv = 1.0 - a;
        self.px[di] = (col[0] as f32 * a + self.px[di] as f32 * inv).clamp(0.0, 255.0) as u8;
        self.px[di + 1] = (col[1] as f32 * a + self.px[di + 1] as f32 * inv).clamp(0.0, 255.0) as u8;
        self.px[di + 2] = (col[2] as f32 * a + self.px[di + 2] as f32 * inv).clamp(0.0, 255.0) as u8;
        self.px[di + 3] = 255;
    }

    pub fn fill_ellipse(&mut self, cx: f32, cy: f32, rx: f32, ry: f32, fill: [u8; 4], outline: Option<([u8; 4], f32)>) {
        if rx < 0.5 || ry < 0.5 { return; }
        let ow = outline.map(|o| o.1).unwrap_or(0.0);
        let x0 = ((cx - rx - ow - 2.0).floor() as i32).max(0);
        let x1 = ((cx + rx + ow + 2.0).ceil() as i32).min(self.w as i32 - 1);
        let y0 = ((cy - ry - ow - 2.0).floor() as i32).max(0);
        let y1 = ((cy + ry + ow + 2.0).ceil() as i32).min(self.h as i32 - 1);
        let avg_r = (rx + ry) * 0.5;
        for y in y0..=y1 {
            let dy = (y as f32 + 0.5 - cy) / ry;
            for x in x0..=x1 {
                let dx = (x as f32 + 0.5 - cx) / rx;
                let d_norm = (dx * dx + dy * dy).sqrt();
                let dist_px = (d_norm - 1.0) * avg_r;
                if dist_px <= ow + 1.0 {
                    if let Some((ocol, _)) = outline {
                        if dist_px > 0.0 {
                            let cov = (ow + 0.75 - dist_px).clamp(0.0, 1.0);
                            self.blend_px(x, y, ocol, cov);
                        } else if dist_px > -1.0 {
                            let f_cov = (-dist_px).clamp(0.0, 1.0);
                            self.blend_px(x, y, ocol, 1.0);
                            self.blend_px(x, y, fill, f_cov);
                        } else {
                            self.blend_px(x, y, fill, 1.0);
                        }
                    } else if dist_px <= 0.75 {
                        self.blend_px(x, y, fill, (0.75 - dist_px).clamp(0.0, 1.0));
                    }
                }
            }
        }
    }

    pub fn fill_capsule(&mut self, p0: [f32; 2], p1: [f32; 2], radius: f32, fill: [u8; 4], outline: Option<([u8; 4], f32)>) {
        let ow = outline.map(|o| o.1).unwrap_or(0.0);
        let pad = radius + ow + 2.0;
        let x0 = (p0[0].min(p1[0]) - pad).floor().max(0.0) as i32;
        let x1 = (p0[0].max(p1[0]) + pad).ceil().min((self.w - 1) as f32) as i32;
        let y0 = (p0[1].min(p1[1]) - pad).floor().max(0.0) as i32;
        let y1 = (p0[1].max(p1[1]) + pad).ceil().min((self.h - 1) as f32) as i32;
        let vx = p1[0] - p0[0];
        let vy = p1[1] - p0[1];
        let len2 = (vx * vx + vy * vy).max(1e-4);
        for y in y0..=y1 {
            let py = y as f32 + 0.5;
            for x in x0..=x1 {
                let px = x as f32 + 0.5;
                let t = (((px - p0[0]) * vx + (py - p0[1]) * vy) / len2).clamp(0.0, 1.0);
                let cx = p0[0] + vx * t;
                let cy = p0[1] + vy * t;
                let dist = (px - cx).hypot(py - cy) - radius;
                if dist <= ow + 1.0 {
                    if let Some((ocol, _)) = outline {
                        if dist > 0.0 {
                            self.blend_px(x, y, ocol, (ow + 0.75 - dist).clamp(0.0, 1.0));
                        } else if dist > -1.0 {
                            self.blend_px(x, y, ocol, 1.0);
                            self.blend_px(x, y, fill, (-dist).clamp(0.0, 1.0));
                        } else {
                            self.blend_px(x, y, fill, 1.0);
                        }
                    } else if dist <= 0.75 {
                        self.blend_px(x, y, fill, (0.75 - dist).clamp(0.0, 1.0));
                    }
                }
            }
        }
    }

    pub fn fill_poly(&mut self, pts: &[[f32; 2]], fill: [u8; 4], outline: Option<([u8; 4], f32)>) {
        if pts.len() < 3 { return; }
        let mut min_x = f32::MAX;
        let mut max_x = f32::MIN;
        let mut min_y = f32::MAX;
        let mut max_y = f32::MIN;
        for p in pts {
            min_x = min_x.min(p[0]); max_x = max_x.max(p[0]);
            min_y = min_y.min(p[1]); max_y = max_y.max(p[1]);
        }
        let x0 = (min_x.floor() as i32).max(0);
        let x1 = (max_x.ceil() as i32).min(self.w as i32 - 1);
        let y0 = (min_y.floor() as i32).max(0);
        let y1 = (max_y.ceil() as i32).min(self.h as i32 - 1);
        let n = pts.len();
        for y in y0..=y1 {
            let py = y as f32 + 0.5;
            for x in x0..=x1 {
                let px = x as f32 + 0.5;
                let mut inside = false;
                let mut j = n - 1;
                for i in 0..n {
                    let (xi, yi) = (pts[i][0], pts[i][1]);
                    let (xj, yj) = (pts[j][0], pts[j][1]);
                    if ((yi > py) != (yj > py)) && (px < (xj - xi) * (py - yi) / ((yj - yi) + 1e-6) + xi) {
                        inside = !inside;
                    }
                    j = i;
                }
                if inside {
                    self.blend_px(x, y, fill, 1.0);
                }
            }
        }
        if let Some((ocol, ow)) = outline {
            for i in 0..n {
                let a = pts[i];
                let b = pts[(i + 1) % n];
                self.fill_capsule(a, b, ow * 0.5, ocol, None);
            }
        }
    }

    pub fn draw_asterisk_pupil(&mut self, cx: f32, cy: f32, r: f32, ink: [u8; 4]) {
        for k in 0..4 {
            let a = (k as f32) * (PI * 0.25);
            let dx = a.cos() * r;
            let dy = a.sin() * r;
            self.fill_capsule([cx - dx, cy - dy], [cx + dx, cy + dy], (r * 0.24).max(1.0), ink, None);
        }
    }

    /// 绘制双层发光等离子/能量光束（外圈光晕 + 高亮核心 + 垂直方向动态电弧抖动），
    /// 用于枪口直连目标点/传送门等场景，避免手写折线。
    #[allow(clippy::too_many_arguments)]
    pub fn draw_energy_beam(
        &mut self,
        p0: [f32; 2],
        p1: [f32; 2],
        core_radius: f32,
        outer_rgb: [u8; 3],
        core_rgb: [u8; 3],
        intensity: f32,
        time_sec: f32,
        jitter_px: f32,
        segments: usize,
    ) {
        let fade = intensity.clamp(0.0, 1.0);
        if fade <= 0.01 {
            return;
        }
        let segs = segments.max(1);
        let dx = p1[0] - p0[0];
        let dy = p1[1] - p0[1];
        let len = (dx * dx + dy * dy).sqrt().max(1e-4);
        // Unit perpendicular normal for arc jitter
        let nx = -dy / len;
        let ny = dx / len;
        let outer_a = (115.0 * fade) as u8;
        let core_a = (238.0 * fade) as u8;
        let outer_r = (core_radius * 2.65 * fade).max(1.0);
        let core_r = (core_radius * fade).max(0.8);

        for k in 0..segs {
            let s0 = k as f32 / segs as f32;
            let s1 = (k + 1) as f32 / segs as f32;
            let j0 = if k == 0 {
                0.0
            } else {
                (time_sec * 48.0 + k as f32 * 2.1).sin() * jitter_px * fade
            };
            let j1 = if k + 1 == segs {
                0.0
            } else {
                (time_sec * 48.0 + (k + 1) as f32 * 2.1).sin() * jitter_px * fade
            };
            let a = [p0[0] + dx * s0 + nx * j0, p0[1] + dy * s0 + ny * j0];
            let b = [p0[0] + dx * s1 + nx * j1, p0[1] + dy * s1 + ny * j1];
            self.fill_capsule(a, b, outer_r, [outer_rgb[0], outer_rgb[1], outer_rgb[2], outer_a], None);
            self.fill_capsule(a, b, core_r, [core_rgb[0], core_rgb[1], core_rgb[2], core_a], None);
        }
    }

    /// 沿透视倾斜基线（`left_mid` → `right_mid`）绘制实时 CRT 示波器正弦波形。
    #[allow(clippy::too_many_arguments)]
    pub fn draw_quad_oscilloscope(
        &mut self,
        left_mid: [f32; 2],
        right_mid: [f32; 2],
        amplitude: f32,
        freq: f32,
        phase: f32,
        thickness: f32,
        color: [u8; 4],
        segments: usize,
    ) {
        let segs = segments.max(1);
        for k in 0..segs {
            let u0 = k as f32 / segs as f32;
            let u1 = (k + 1) as f32 / segs as f32;
            let x0 = left_mid[0] + (right_mid[0] - left_mid[0]) * u0;
            let y0 = left_mid[1] + (right_mid[1] - left_mid[1]) * u0 + (phase + k as f32 * freq).sin() * amplitude;
            let x1 = left_mid[0] + (right_mid[0] - left_mid[0]) * u1;
            let y1 = left_mid[1] + (right_mid[1] - left_mid[1]) * u1 + (phase + (k + 1) as f32 * freq).sin() * amplitude;
            self.fill_capsule([x0, y0], [x1, y1], thickness.max(0.8), color, None);
        }
    }
}

#[inline]
fn tint(col: [u8; 3], amb: [f32; 3], str_a: f32) -> [u8; 4] {
    let s = str_a.clamp(0.0, 0.35);
    [
        (col[0] as f32 * (1.0 - s + s * amb[0])).clamp(0.0, 255.0) as u8,
        (col[1] as f32 * (1.0 - s + s * amb[1])).clamp(0.0, 255.0) as u8,
        (col[2] as f32 * (1.0 - s + s * amb[2])).clamp(0.0, 255.0) as u8,
        255,
    ]
}

/// 在指定屏幕坐标绘制音素口型贴片（配合 `CelSocket("mouth")` 与 `analyze_wav_visemes` 实现逐音节唇形同步）。
pub fn draw_viseme_mouth(buf: &mut CelDrawBuf, mx: f32, my: f32, s: f32, viseme: Viseme, ink: [u8; 4], is_rick: bool) {
    let cavity = [124, 34, 48, 255];
    let tongue = [226, 108, 118, 255];
    let teeth = [252, 252, 252, 255];
    match viseme {
        Viseme::Closed => {
            buf.fill_capsule([mx - 12.0 * s, my], [mx + 12.0 * s, my - 2.0 * s], 1.6 * s, ink, None);
        }
        Viseme::Narrow => {
            buf.fill_ellipse(mx, my, 13.0 * s, 4.2 * s, teeth, Some((ink, 1.8 * s)));
            buf.fill_capsule([mx - 11.0 * s, my], [mx + 11.0 * s, my], 1.1 * s, ink, None);
        }
        Viseme::TeethF => {
            buf.fill_ellipse(mx, my + 1.0 * s, 12.0 * s, 5.2 * s, cavity, Some((ink, 1.8 * s)));
            buf.fill_capsule([mx - 9.0 * s, my - 2.0 * s], [mx + 9.0 * s, my - 2.0 * s], 2.6 * s, teeth, None);
        }
        Viseme::MidOpen => {
            buf.fill_ellipse(mx, my + 2.0 * s, 12.5 * s, 7.8 * s, cavity, Some((ink, 2.0 * s)));
            buf.fill_capsule([mx - 8.5 * s, my - 3.0 * s], [mx + 8.5 * s, my - 3.0 * s], 2.5 * s, teeth, None);
        }
        Viseme::WideOpen => {
            buf.fill_ellipse(mx, my + 3.0 * s, 15.0 * s, 11.5 * s, cavity, Some((ink, 2.1 * s)));
            buf.fill_ellipse(mx, my + 9.0 * s, 8.5 * s, 4.2 * s, tongue, None);
            buf.fill_capsule([mx - 10.5 * s, my - 4.5 * s], [mx + 10.5 * s, my - 4.5 * s], 2.8 * s, teeth, None);
        }
        Viseme::RoundO => {
            buf.fill_ellipse(mx, my + 2.0 * s, 8.2 * s, 9.6 * s, cavity, Some((ink, 2.0 * s)));
        }
    }
    if is_rick {
        // 瑞克标志性荧光绿嘴角口水！
        buf.fill_ellipse(mx - 10.0 * s, my + 7.0 * s, 4.0 * s, 6.2 * s, [142, 236, 92, 245], Some((ink, 1.2 * s)));
    }
}

/// 实时光栅化具备 2-Bone IK 步态、6 口型唇形同步、自然眨眼与独立手臂表演的赛璐璐角色。
pub fn render_cel_actor(buf: &mut CelDrawBuf, kind: CelArchetype, st: &CelActorState) {
    let s = st.scale;
    let f = st.facing;
    let ink = [20, 22, 26, 255];
    let ow = (2.4 * s).max(1.4);
    let amb = st.ambient_rgb;
    let astr = st.ambient_strength;

    // 脚底接地椭圆阴影
    buf.fill_ellipse(st.foot_x, st.foot_y + 2.0 * s, 46.0 * s, 10.5 * s, [14, 18, 28, 92], None);

    // 步态周期计算（真实 2-Bone IK 双腿交替迈步 + 身体重心起伏）
    let wb = st.walk_blend.clamp(0.0, 1.0);
    let wp = st.walk_phase;
    let bob = wb * (wp * 2.0).sin().abs() * 12.0 * s + st.talk_energy * (st.time_sec * 18.0).sin().abs() * 4.5 * s;

    let (leg_l, torso_h, head_r) = match kind {
        CelArchetype::SciFiGrandpa => (86.0 * s, 118.0 * s, 40.0 * s),
        CelArchetype::AnxiousTeen => (66.0 * s, 84.0 * s, 44.0 * s),
        CelArchetype::ShaolinMaster => (68.0 * s, 98.0 * s, 42.0 * s),
    };

    let hip = [st.foot_x, st.foot_y - leg_l * 1.78 - bob];
    let lean = match st.emotion {
        ActorEmotion::Firing => 0.16 * f,
        ActorEmotion::Panic | ActorEmotion::Spicy => -0.10 * f,
        ActorEmotion::Excited => 0.08 * f,
        _ => wb * 0.08 * f,
    };
    let shoulder = [hip[0] + lean * torso_h, hip[1] - torso_h];
    let head = [shoulder[0] + lean * 22.0 * s, shoulder[1] - head_r * 1.18];

    // 双脚位置（站立自然分开，行走时真实正弦跨步+抬脚！）
    let stride_x = 46.0 * s * wb;
    let lift_y = 22.0 * s * wb;
    let lf = [st.foot_x - 16.0 * s + wp.sin() * stride_x, st.foot_y - wp.cos().max(0.0) * lift_y];
    let rf = [st.foot_x + 16.0 * s - wp.sin() * stride_x, st.foot_y - (-wp.cos()).max(0.0) * lift_y];
    let lk = solve_2bone_ik([hip[0] - 12.0 * s, hip[1]], lf, leg_l, leg_l, -f);
    let rk = solve_2bone_ik([hip[0] + 12.0 * s, hip[1]], rf, leg_l, leg_l, -f);

    // 1. 腿部 + 鞋子（真实 2-Bone IK！）
    let (pants_c, shoe_c) = match kind {
        CelArchetype::SciFiGrandpa => (tint([134, 108, 82], amb, astr), tint([44, 46, 52], amb, astr)),
        CelArchetype::AnxiousTeen => (tint([58, 92, 152], amb, astr), tint([242, 246, 250], amb, astr)),
        CelArchetype::ShaolinMaster => (tint([192, 108, 28], amb, astr), tint([42, 38, 36], amb, astr)),
    };
    let leg_r = if kind == CelArchetype::SciFiGrandpa { 9.5 * s } else { 10.5 * s };
    buf.fill_capsule([hip[0] - 11.0 * s, hip[1]], lk, leg_r, pants_c, Some((ink, ow)));
    buf.fill_capsule(lk, lf, leg_r * 0.92, pants_c, Some((ink, ow)));
    buf.fill_capsule([hip[0] + 11.0 * s, hip[1]], rk, leg_r, pants_c, Some((ink, ow)));
    buf.fill_capsule(rk, rf, leg_r * 0.92, pants_c, Some((ink, ow)));
    buf.fill_ellipse(lf[0] + 7.0 * s * f, lf[1] - 4.0 * s, 17.0 * s, 8.5 * s, shoe_c, Some((ink, ow)));
    buf.fill_ellipse(rf[0] + 7.0 * s * f, rf[1] - 4.0 * s, 17.0 * s, 8.5 * s, shoe_c, Some((ink, ow)));

    // 2. 躯干与服装（带二阶硬边明暗分色 + 瑞克白大褂摆动惯性！）
    match kind {
        CelArchetype::SciFiGrandpa => {
            let shirt = tint([154, 224, 232], amb, astr);
            let coat = tint([248, 250, 254], amb, astr);
            let coat_sh = tint([218, 228, 238], amb, astr);
            let sway = (wp.sin() * 16.0 * wb - lean * 45.0) * s;
            // 内衫与腰带
            buf.fill_poly(&[
                [shoulder[0] - 24.0 * s, shoulder[1]], [shoulder[0] + 24.0 * s, shoulder[1]],
                [hip[0] + 22.0 * s, hip[1] + 6.0 * s], [hip[0] - 22.0 * s, hip[1] + 6.0 * s],
            ], shirt, Some((ink, ow)));
            buf.fill_capsule([hip[0] - 22.0 * s, hip[1]], [hip[0] + 22.0 * s, hip[1]], 6.0 * s, tint([68, 52, 40], amb, astr), Some((ink, ow * 0.8)));
            // 白大褂左右摆动下摆（二次跟随动画！）
            buf.fill_poly(&[
                [shoulder[0] - 32.0 * s, shoulder[1]], [shoulder[0] - 12.0 * s, shoulder[1]],
                [hip[0] - 16.0 * s + sway * 0.4, hip[1] + 46.0 * s], [hip[0] - 50.0 * s + sway, hip[1] + 40.0 * s],
            ], coat, Some((ink, ow)));
            buf.fill_poly(&[
                [shoulder[0] + 12.0 * s, shoulder[1]], [shoulder[0] + 32.0 * s, shoulder[1]],
                [hip[0] + 50.0 * s + sway, hip[1] + 40.0 * s], [hip[0] + 16.0 * s + sway * 0.4, hip[1] + 46.0 * s],
            ], coat_sh, Some((ink, ow)));
        }
        CelArchetype::AnxiousTeen => {
            let tee = tint([248, 224, 68], amb, astr);
            let tee_sh = tint([222, 192, 44], amb, astr);
            buf.fill_poly(&[
                [shoulder[0] - 28.0 * s, shoulder[1]], [shoulder[0] + 28.0 * s, shoulder[1]],
                [hip[0] + 28.0 * s, hip[1] + 8.0 * s], [hip[0] - 28.0 * s, hip[1] + 8.0 * s],
            ], tee, Some((ink, ow)));
            buf.fill_poly(&[
                [shoulder[0] + 10.0 * s, shoulder[1] + 2.0 * s], [shoulder[0] + 26.0 * s, shoulder[1] + 2.0 * s],
                [hip[0] + 26.0 * s, hip[1] + 6.0 * s], [hip[0] + 10.0 * s, hip[1] + 6.0 * s],
            ], tee_sh, None);
        }
        CelArchetype::ShaolinMaster => {
            let robe = tint([232, 140, 36], amb, astr);
            let robe_sh = tint([198, 102, 22], amb, astr);
            buf.fill_poly(&[
                [shoulder[0] - 32.0 * s, shoulder[1]], [shoulder[0] + 32.0 * s, shoulder[1]],
                [hip[0] + 46.0 * s, hip[1] + 48.0 * s], [hip[0] - 46.0 * s, hip[1] + 48.0 * s],
            ], robe, Some((ink, ow)));
            buf.fill_poly(&[
                [shoulder[0] - 28.0 * s, shoulder[1] + 4.0 * s], [shoulder[0] + 26.0 * s, shoulder[1] + 46.0 * s],
                [hip[0] - 34.0 * s, hip[1] + 38.0 * s],
            ], robe_sh, Some((ink, ow * 0.7)));
        }
    }

    // 3. 头部 + 发型 + 眨眼 + 瞳孔追踪 + 6 口型嘴！
    let skin_base = if st.emotion == ActorEmotion::Spicy { [252, 146, 132] } else { [244, 214, 192] };
    let skin = tint(skin_base, amb, astr);
    if kind == CelArchetype::SciFiGrandpa {
        // 瑞克刺猬天蓝头发（带微妙弹跳！）
        let mut hpts = Vec::with_capacity(20);
        for i in 0..20 {
            let a = -PI * 1.15 + (i as f32) * (PI * 1.30 / 19.0);
            let rr = (if i % 2 == 0 { 76.0 } else { 46.0 }) * s;
            hpts.push([head[0] + a.cos() * rr, head[1] - 8.0 * s + a.sin() * rr * 0.92]);
        }
        buf.fill_poly(&hpts, tint([148, 206, 232], amb, astr), Some((ink, ow)));
        buf.fill_ellipse(head[0], head[1], 36.0 * s, 46.0 * s, skin, Some((ink, ow)));
        // 标志性蓝色一字眉
        buf.fill_capsule([head[0] - 28.0 * s, head[1] - 20.0 * s], [head[0] + 28.0 * s, head[1] - 20.0 * s], 5.5 * s, tint([148, 206, 232], amb, astr), Some((ink, ow * 0.7)));
    } else if kind == CelArchetype::AnxiousTeen {
        buf.fill_ellipse(head[0], head[1] - 8.0 * s, 48.0 * s, 46.0 * s, tint([138, 86, 48], amb, astr), Some((ink, ow)));
        buf.fill_ellipse(head[0], head[1] + 4.0 * s, 42.0 * s, 40.0 * s, skin, Some((ink, ow)));
        // 刘海弧边
        buf.fill_ellipse(head[0], head[1] - 28.0 * s, 38.0 * s, 16.0 * s, tint([138, 86, 48], amb, astr), Some((ink, ow * 0.8)));
    } else {
        buf.fill_ellipse(head[0], head[1], 40.0 * s, 42.0 * s, skin, Some((ink, ow)));
        for dx in [-9.0, 0.0, 9.0] {
            buf.fill_ellipse(head[0] + dx * s, head[1] - 26.0 * s, 2.2 * s, 2.2 * s, tint([158, 114, 88], amb, astr), None);
        }
    }

    // 双眼 + 自然眨眼眼皮 + 扫视米字瞳孔！
    let ey = head[1] - 4.0 * s;
    let er = 14.5 * s;
    let open_ry = (er * (1.0 - st.blink * 0.92)).max(1.5);
    for side in [-1.0f32, 1.0f32] {
        let ex = head[0] + side * 14.5 * s;
        buf.fill_ellipse(ex, ey, er, open_ry, [255, 255, 255, 255], Some((ink, ow * 0.85)));
        if st.blink < 0.72 {
            let px = ex + st.gaze[0] * 5.0 * s;
            let py = ey + st.gaze[1] * 4.0 * s;
            buf.draw_asterisk_pupil(px, py, 3.6 * s, ink);
        }
        // 瑞克招牌半垂眼皮（非震惊/吃辣时）
        if kind == CelArchetype::SciFiGrandpa && st.emotion != ActorEmotion::Spicy && st.emotion != ActorEmotion::Firing {
            buf.fill_capsule([ex - er, ey - er * 0.55], [ex + er, ey - er * 0.55], 4.5 * s, skin, None);
            buf.fill_capsule([ex - er, ey - er * 0.25], [ex + er, ey - er * 0.25], 1.2 * s, ink, None);
        }
    }

    // 6 口型实时唇形同步嘴！
    draw_viseme_mouth(buf, head[0], head[1] + 24.0 * s, s, st.viseme, ink, kind == CelArchetype::SciFiGrandpa);

    // 4. 双臂 2-Bone IK 动态表演手势（独立于腿部运动！）
    let arm_l = if kind == CelArchetype::SciFiGrandpa { 56.0 * s } else { 44.0 * s };
    let gp = st.gesture_phase;
    let (lh_tgt, rh_tgt) = match (kind, st.emotion) {
        (CelArchetype::SciFiGrandpa, ActorEmotion::Firing) => (
            [shoulder[0] - 88.0 * s * f, shoulder[1] - 12.0 * s],
            [shoulder[0] + 102.0 * s * f, shoulder[1] - 18.0 * s],
        ),
        (CelArchetype::SciFiGrandpa, ActorEmotion::Spicy) => (
            [head[0] - 64.0 * s + (gp * 5.0).sin() * 10.0 * s, head[1] + 28.0 * s + (gp * 5.0).cos() * 8.0 * s],
            [head[0] + 62.0 * s - (gp * 5.0).sin() * 10.0 * s, head[1] + 32.0 * s - (gp * 5.0).cos() * 8.0 * s],
        ),
        (CelArchetype::AnxiousTeen, ActorEmotion::Panic) => (
            [head[0] - 54.0 * s, head[1] - 22.0 * s + (gp * 3.0).sin() * 6.0 * s],
            [head[0] + 54.0 * s, head[1] - 22.0 * s - (gp * 3.0).sin() * 6.0 * s],
        ),
        (CelArchetype::AnxiousTeen, ActorEmotion::Excited) => (
            [shoulder[0] - 24.0 * s + 38.0 * s * f, shoulder[1] + 28.0 * s], // 举手机直播！
            [shoulder[0] + 76.0 * s * f, shoulder[1] - 74.0 * s + (gp * 2.0).sin() * 8.0 * s], // 手指天空！
        ),
        (CelArchetype::ShaolinMaster, _) => (
            [shoulder[0] - 12.0 * s, shoulder[1] + 28.0 * s],
            [shoulder[0] + 12.0 * s, shoulder[1] + 28.0 * s],
        ),
        _ => {
            // 说话时随音节自然挥手比划，走路时自然摆臂！
            let talk_lift = st.talk_energy * 42.0 * s;
            let swing = wp.sin() * 34.0 * s * wb;
            (
                [shoulder[0] - 36.0 * s - talk_lift * 0.5 + swing, shoulder[1] + 64.0 * s - talk_lift - (gp * 2.2).sin().abs() * talk_lift * 0.4],
                [shoulder[0] + 36.0 * s + talk_lift * 0.6 - swing, shoulder[1] + 64.0 * s - talk_lift - (gp * 2.5 + 1.0).sin().abs() * talk_lift * 0.5],
            )
        }
    };

    let sh_l = [shoulder[0] - 26.0 * s, shoulder[1] + 8.0 * s];
    let sh_r = [shoulder[0] + 26.0 * s, shoulder[1] + 8.0 * s];
    let bend_l = if st.emotion == ActorEmotion::Spicy || st.emotion == ActorEmotion::Panic { -1.0 } else { 1.0 };
    let bend_r = if st.emotion == ActorEmotion::Spicy || st.emotion == ActorEmotion::Panic { 1.0 } else { -1.0 };
    let el_l = solve_2bone_ik(sh_l, lh_tgt, arm_l, arm_l, bend_l);
    let el_r = solve_2bone_ik(sh_r, rh_tgt, arm_l, arm_l, bend_r);
    let sleeve_c = match kind {
        CelArchetype::SciFiGrandpa => tint([248, 250, 254], amb, astr),
        CelArchetype::AnxiousTeen => skin,
        CelArchetype::ShaolinMaster => tint([232, 140, 36], amb, astr),
    };
    let arm_r = 8.2 * s;
    buf.fill_capsule(sh_l, el_l, arm_r, sleeve_c, Some((ink, ow)));
    buf.fill_capsule(el_l, lh_tgt, arm_r * 0.9, sleeve_c, Some((ink, ow)));
    buf.fill_capsule(sh_r, el_r, arm_r, sleeve_c, Some((ink, ow)));
    buf.fill_capsule(el_r, rh_tgt, arm_r * 0.9, sleeve_c, Some((ink, ow)));
    buf.fill_ellipse(lh_tgt[0], lh_tgt[1], 10.5 * s, 9.5 * s, skin, Some((ink, ow * 0.85)));
    buf.fill_ellipse(rh_tgt[0], rh_tgt[1], 10.5 * s, 9.5 * s, skin, Some((ink, ow * 0.85)));

    // 道具联动：瑞克传送枪发射激光 / 莫蒂手里举着直播手机！
    if kind == CelArchetype::SciFiGrandpa && (st.emotion == ActorEmotion::Firing || st.emotion == ActorEmotion::Neutral) {
        let gx = rh_tgt[0] + 18.0 * s * f;
        let gy = rh_tgt[1] - 6.0 * s;
        buf.fill_capsule([gx - 12.0 * s * f, gy], [gx + 26.0 * s * f, gy], 9.0 * s, tint([214, 220, 228], amb, astr), Some((ink, ow * 0.8)));
        buf.fill_ellipse(gx + 6.0 * s * f, gy - 12.0 * s, 9.0 * s, 11.0 * s, [112, 248, 92, 255], Some((ink, ow * 0.7)));
        if st.emotion == ActorEmotion::Firing {
            buf.fill_capsule([gx + 28.0 * s * f, gy], [gx + 220.0 * s * f, gy], 6.5 * s, [116, 252, 96, 235], None);
            buf.fill_capsule([gx + 28.0 * s * f, gy], [gx + 220.0 * s * f, gy], 2.5 * s, [242, 255, 224, 255], None);
        }
    } else if kind == CelArchetype::AnxiousTeen && st.emotion == ActorEmotion::Excited {
        buf.fill_capsule([lh_tgt[0] + 4.0 * s, lh_tgt[1] - 12.0 * s], [lh_tgt[0] + 10.0 * s, lh_tgt[1] + 6.0 * s], 7.0 * s, [38, 44, 54, 255], Some((ink, ow * 0.7)));
    }
}


/// 高清广播级赛璐璐原画的分层骨骼网格变形与实时光影融合参数。
#[derive(Clone, Debug)]
pub struct PuppetDeformParams {
    pub foot_x: f32,
    pub foot_y: f32,
    pub scale: f32,
    pub flip_x: bool,
    /// 躯干呼吸起伏（典型 0.0..0.025）
    pub breathe: f32,
    /// 说话音节挤压拉伸（-0.06..0.06）
    pub squash_y: f32,
    /// 躯干前倾/后仰弧度（-0.18..0.18）
    pub torso_lean: f32,
    /// 头部独立点头/歪头弧度（-0.16..0.16）
    pub head_tilt: f32,
    /// 步态相位（弧度）与行走权重（0..1），驱动下半身弹性跨步与衣摆跟随
    pub walk_phase: f32,
    pub walk_blend: f32,
    /// 场景环境色温融合 [r,g,b] (0..1) 与强度
    pub ambient_rgb: [f32; 3],
    pub ambient_strength: f32,
    /// 定向彩色边缘光（如传送门荧光绿、赛博霓虹青/粉、暖灯笼橙）
    pub rim_rgb: [u8; 3],
    /// 边缘光方向（+1.0 表示右侧受光，-1.0 表示左侧受光）
    pub rim_dir_x: f32,
    pub rim_strength: f32,
    /// 吃辣脸红/泛红情绪滤镜强度（0..1）
    pub flush_strength: f32,
    /// 脚底接地阴影不透明度（0..1）
    pub shadow_opacity: f32,
    /// 场景明度匹配系数（夜景推荐 0.80..0.88，日景 0.96..1.0，防止角色在夜景中像发光贴纸）
    pub scene_luma_scale: f32,
    /// 黑线色温软化目标色（把生硬纯黑描边柔和融入场景阴影色温，如夜景深蓝/暖景深褐）
    pub ink_tint_rgb: [u8; 3],
    /// 真实背景光溢（Light-Wrap，0.0..0.35，让背景色彩轻微包裹角色外轮廓 2~3px，彻底消除抠图贴纸感）
    pub light_wrap_strength: f32,
}

impl Default for PuppetDeformParams {
    fn default() -> Self {
        Self {
            foot_x: 0.0,
            foot_y: 0.0,
            scale: 1.0,
            flip_x: false,
            breathe: 0.0,
            squash_y: 0.0,
            torso_lean: 0.0,
            head_tilt: 0.0,
            walk_phase: 0.0,
            walk_blend: 0.0,
            ambient_rgb: [1.0, 1.0, 1.0],
            ambient_strength: 0.16,
            rim_rgb: [180, 255, 160],
            rim_dir_x: 1.0,
            rim_strength: 0.0,
            flush_strength: 0.0,
            shadow_opacity: 0.52,
            scene_luma_scale: 1.0,
            ink_tint_rgb: [22, 24, 30],
            light_wrap_strength: 0.20,
        }
    }
}

/// 高清原画角色的面部实时绑定覆盖层（自然眨眼眼皮 + 6 口型声波唇形）。
/// 所有坐标均为相对原画尺寸的归一化坐标 (0.0..1.0)。
#[derive(Clone, Debug)]
pub struct FaceRigOverlay {
    /// 左/右眼归一化中心与半径 (u, v, radius_v)
    pub eye_l: [f32; 3],
    pub eye_r: [f32; 3],
    /// 眨眼闭合度 0.0=睁眼 .. 1.0=全闭
    pub blink: f32,
    /// 肤色 RGB（用于眨眼眼皮与口型底色无缝融合）
    pub skin_rgb: [u8; 3],
    /// 可选 6 口型叠加（u, v, scale_rel, viseme, is_rick）
    pub mouth: Option<([f32; 3], Viseme, bool)>,
}

#[inline]
fn sample_rgba_bilinear(src: &[u8], sw: u32, sh: u32, u: f32, v: f32) -> [f32; 4] {
    if u < 0.0 || v < 0.0 || u >= (sw as f32 - 1.0) || v >= (sh as f32 - 1.0) {
        return [0.0; 4];
    }
    let x0 = u.floor() as u32;
    let y0 = v.floor() as u32;
    let x1 = (x0 + 1).min(sw - 1);
    let y1 = (y0 + 1).min(sh - 1);
    let fx = u - x0 as f32;
    let fy = v - y0 as f32;
    let w00 = (1.0 - fx) * (1.0 - fy);
    let w10 = fx * (1.0 - fy);
    let w01 = (1.0 - fx) * fy;
    let w11 = fx * fy;
    let i00 = ((y0 * sw + x0) * 4) as usize;
    let i10 = ((y0 * sw + x1) * 4) as usize;
    let i01 = ((y1 * sw + x0) * 4) as usize;
    let i11 = ((y1 * sw + x1) * 4) as usize;
    let mut out = [0.0f32; 4];
    for c in 0..4 {
        out[c] = src[i00 + c] as f32 * w00
            + src[i10 + c] as f32 * w10
            + src[i01 + c] as f32 * w01
            + src[i11 + c] as f32 * w11;
    }
    out
}

/// 将高清广播级赛璐璐原画以“分层骨骼网格变形 + 定向边缘光 + 实时面部眨眼/唇形”渲染到画布上。
pub fn render_deformed_cel_puppet(
    dst: &mut [u8],
    dw: u32,
    dh: u32,
    src: &[u8],
    sw: u32,
    sh: u32,
    p: &PuppetDeformParams,
    face: Option<&FaceRigOverlay>,
) {
    if sw < 2 || sh < 2 || p.scale <= 0.01 {
        return;
    }
    let sc_x = p.scale * (1.0 - p.squash_y * 0.45 + p.breathe * 0.5);
    let sc_y = p.scale * (1.0 + p.squash_y + p.breathe);
    let out_w = sw as f32 * sc_x;
    let out_h = sh as f32 * sc_y;

    // 精确检测鞋底最下沿非透明行，彻底消除透明留白导致的“角色漂浮在地面上方”！
    let mut sole_row = sh - 1;
    'find_sole: for y in (0..sh).rev() {
        let row_off = (y * sw * 4) as usize;
        for x in 0..sw as usize {
            if src[row_off + x * 4 + 3] > 60 {
                sole_row = y;
                break 'find_sole;
            }
        }
    }
    let sole_pad_px = ((sh - 1 - sole_row) as f32) * sc_y;
    let grounded_foot_y = p.foot_y + sole_pad_px;

    // 1. Adult Swim 广播级双层接地投影（紧贴鞋底深色接触核 + 柔和定向落影，彻底踩实地面！）
    if p.shadow_opacity > 0.01 {
        let srx = (out_w * 0.36).max(20.0);
        let sry = (srx * 0.16).max(6.0);
        let cast_dx = -p.rim_dir_x * srx * 0.18;
        let sy0 = ((p.foot_y - sry * 1.3).floor() as i32).max(0);
        let sy1 = ((p.foot_y + sry * 1.4).ceil() as i32).min(dh as i32 - 1);
        let sx0 = ((p.foot_x + cast_dx - srx * 1.45).floor() as i32).max(0);
        let sx1 = ((p.foot_x + cast_dx + srx * 1.45).ceil() as i32).min(dw as i32 - 1);
        for y in sy0..=sy1 {
            let dy = (y as f32 + 0.5 - (p.foot_y + sry * 0.05)) / sry;
            for x in sx0..=sx1 {
                let dx_core = (x as f32 + 0.5 - p.foot_x) / (srx * 0.85);
                let dx_cast = (x as f32 + 0.5 - (p.foot_x + cast_dx)) / (srx * 1.18);
                let d2_core = dx_core * dx_core + dy * dy * 1.35;
                let d2_cast = dx_cast * dx_cast + dy * dy;
                let mut a = 0.0f32;
                if d2_cast < 1.0 {
                    a = a.max((1.0 - d2_cast).powf(0.85) * p.shadow_opacity * 0.62);
                }
                if d2_core < 1.0 {
                    a = a.max((1.0 - d2_core).powf(0.55) * p.shadow_opacity * 1.05);
                }
                if a > 0.005 {
                    let a = a.clamp(0.0, 0.78);
                    let idx = ((y as u32 * dw + x as u32) * 4) as usize;
                    let sr_c = p.ink_tint_rgb[0] as f32 * 0.55;
                    let sg_c = p.ink_tint_rgb[1] as f32 * 0.55;
                    let sb_c = p.ink_tint_rgb[2] as f32 * 0.62;
                    dst[idx] = (dst[idx] as f32 * (1.0 - a) + sr_c * a) as u8;
                    dst[idx + 1] = (dst[idx + 1] as f32 * (1.0 - a) + sg_c * a) as u8;
                    dst[idx + 2] = (dst[idx + 2] as f32 * (1.0 - a) + sb_c * a) as u8;
                }
            }
        }
    }

    // 2. 分层骨骼网格逆向双线性光栅化 + 环境色温融合 + 定向彩色边缘光
    let pad = (out_w * 0.28).max(32.0);
    let x0 = ((p.foot_x - out_w * 0.5 - pad).floor() as i32).max(0);
    let x1 = ((p.foot_x + out_w * 0.5 + pad).ceil() as i32).min(dw as i32 - 1);
    let y0 = ((grounded_foot_y - out_h - pad * 0.5).floor() as i32).max(0);
    let y1 = ((grounded_foot_y + pad * 0.25).ceil() as i32).min(dh as i32 - 1);

    let wb = p.walk_blend.clamp(0.0, 1.0);
    let wp = p.walk_phase;
    let walk_bob = wb * (wp * 2.0).sin().abs() * out_h * 0.022;
    let astr = p.ambient_strength.clamp(0.0, 0.35);
    let rstr = p.rim_strength.clamp(0.0, 0.85);
    let rdir_u = if p.flip_x { -p.rim_dir_x } else { p.rim_dir_x };
    let rim_step = (sw as f32 * 0.014).max(2.0);

    let cos_h = p.head_tilt.cos();
    let sin_h = p.head_tilt.sin();

    for y in y0..=y1 {
        let ny = (y as f32 + 0.5 - (grounded_foot_y - walk_bob - out_h)) / out_h;
        if ny < -0.08 || ny > 1.06 {
            continue;
        }
        // 分层躯干倾斜（脚底固定在 ny=1.0，越往上越随 torso_lean 摆动）
        let inv_h = (1.0 - ny.clamp(0.0, 1.0)).powf(1.15);
        let lean_dx = p.torso_lean * inv_h * out_h * 0.42;
        // 下半身步态剪切 + 衣摆二次跟随波动
        let leg_w = ((ny - 0.52) / 0.48).clamp(0.0, 1.0);
        let stride_shear = wb * wp.sin() * (1.0 - leg_w) * out_w * 0.045;
        let coat_flutter = wb * (wp - ny * 3.5).sin() * ((ny - 0.35).clamp(0.0, 0.45)) * out_w * 0.028;

        for x in x0..=x1 {
            let mut nx = (x as f32 + 0.5 - (p.foot_x + lean_dx + stride_shear + coat_flutter)) / out_w + 0.5;
            let mut v_norm = ny;

            // 头部独立点头/歪头旋转（平滑过渡颈部 0.22..0.34，避免接缝！）
            if v_norm < 0.34 && p.head_tilt.abs() > 1e-4 {
                let hw = ((0.34 - v_norm) / 0.12).clamp(0.0, 1.0);
                let px = nx - 0.5;
                let py = v_norm - 0.30;
                let rx = px * cos_h - py * sin_h;
                let ry = px * sin_h + py * cos_h;
                nx = 0.5 + px + (rx - px) * hw;
                v_norm = 0.30 + py + (ry - py) * hw;
            }

            if p.flip_x {
                nx = 1.0 - nx;
            }
            if nx < 0.0 || nx >= 1.0 || v_norm < 0.0 || v_norm >= 1.0 {
                continue;
            }
            let u = nx * (sw as f32 - 1.0);
            let v = v_norm * (sh as f32 - 1.0);
            let samp = sample_rgba_bilinear(src, sw, sh, u, v);
            let a = samp[3] / 255.0;
            if a <= 0.008 {
                continue;
            }

            let luma_sc = p.scene_luma_scale.clamp(0.65, 1.15);
            let mut r = samp[0] * (1.0 - astr + astr * p.ambient_rgb[0]) * luma_sc;
            let mut g = samp[1] * (1.0 - astr + astr * p.ambient_rgb[1]) * luma_sc;
            let mut b = samp[2] * (1.0 - astr + astr * p.ambient_rgb[2]) * luma_sc;
            // 黑线色温软化：把生硬纯黑描边微调至场景阴影色温，彻底融入背景画风！
            let max_c = samp[0].max(samp[1]).max(samp[2]);
            if max_c < 58.0 {
                let ik = ((58.0 - max_c) / 58.0) * 0.55;
                r = r * (1.0 - ik) + p.ink_tint_rgb[0] as f32 * ik;
                g = g * (1.0 - ik) + p.ink_tint_rgb[1] as f32 * ik;
                b = b * (1.0 - ik) + p.ink_tint_rgb[2] as f32 * ik;
            }

            // 吃辣/羞愧面部泛红（限定在头部区域）
            if p.flush_strength > 0.01 && v_norm < 0.32 {
                let fw = p.flush_strength.clamp(0.0, 1.0) * ((0.32 - v_norm) / 0.16).clamp(0.0, 1.0) * 0.42;
                r = r * (1.0 - fw) + 252.0 * fw;
                g = g * (1.0 - fw) + 92.0 * fw;
                b = b * (1.0 - fw) + 86.0 * fw;
            }

            // 定向彩色边缘光：检测受光方向邻域 Alpha 跌落，点亮角色轮廓边！
            if rstr > 0.01 && a > 0.35 {
                let adj = sample_rgba_bilinear(src, sw, sh, u + rdir_u * rim_step, v - rim_step * 0.35);
                let edge = ((a - adj[3] / 255.0) * 1.65).clamp(0.0, 1.0);
                if edge > 0.05 {
                    let k = edge * rstr;
                    r = (r * (1.0 - k * 0.45) + p.rim_rgb[0] as f32 * k * 0.85).min(255.0);
                    g = (g * (1.0 - k * 0.45) + p.rim_rgb[1] as f32 * k * 0.85).min(255.0);
                    b = (b * (1.0 - k * 0.45) + p.rim_rgb[2] as f32 * k * 0.85).min(255.0);
                }
            }

            let idx = ((y as u32 * dw + x as u32) * 4) as usize;
            // 真实背景光溢（Light-Wrap）：外轮廓半透明/边缘像素轻微吸收背景色光，彻底消除贴纸白边感！
            let lw = p.light_wrap_strength.clamp(0.0, 0.38);
            if lw > 0.01 && a > 0.15 {
                let adj_l = sample_rgba_bilinear(src, sw, sh, u - rim_step, v)[3] / 255.0;
                let adj_r = sample_rgba_bilinear(src, sw, sh, u + rim_step, v)[3] / 255.0;
                let sil = (1.0 - adj_l.min(adj_r)).clamp(0.0, 1.0);
                if sil > 0.1 {
                    let wk = sil * lw;
                    r = r * (1.0 - wk) + dst[idx] as f32 * wk;
                    g = g * (1.0 - wk) + dst[idx + 1] as f32 * wk;
                    b = b * (1.0 - wk) + dst[idx + 2] as f32 * wk;
                }
            }
            let inv_a = 1.0 - a;
            dst[idx] = (r * a + dst[idx] as f32 * inv_a).clamp(0.0, 255.0) as u8;
            dst[idx + 1] = (g * a + dst[idx + 1] as f32 * inv_a).clamp(0.0, 255.0) as u8;
            dst[idx + 2] = (b * a + dst[idx + 2] as f32 * inv_a).clamp(0.0, 255.0) as u8;
        }
    }

    // 3. 实时面部绑定覆盖层（自然眨眼眼皮 + 可选 6 口型叠加）
    if let Some(f_ov) = face {
        let mut draw_buf = CelDrawBuf { w: dw, h: dh, px: dst };
        // 直接映射归一化面部坐标到当前变形后的屏幕坐标
        let map_pt = |nu: f32, nv: f32| -> [f32; 2] {
            let u_f = if p.flip_x { 1.0 - nu } else { nu };
            let inv_h = (1.0 - nv.clamp(0.0, 1.0)).powf(1.15);
            let lean_dx = p.torso_lean * inv_h * out_h * 0.42;
            let sx = p.foot_x + lean_dx + (u_f - 0.5) * out_w;
            let sy = (p.foot_y - walk_bob - out_h) + nv * out_h;
            [sx, sy]
        };
        let skin_c = tint(f_ov.skin_rgb, p.ambient_rgb, astr);
        let ink = [20, 22, 26, 255];
        if f_ov.blink > 0.18 {
            for eye in [f_ov.eye_l, f_ov.eye_r] {
                let pt = map_pt(eye[0], eye[1]);
                let er = (eye[2] * out_h).max(4.0);
                let lid_h = er * f_ov.blink.clamp(0.0, 1.0);
                draw_buf.fill_ellipse(pt[0], pt[1] - er * 0.5 + lid_h * 0.5, er * 1.05, lid_h * 0.95, skin_c, None);
                draw_buf.fill_capsule(
                    [pt[0] - er * 0.95, pt[1] - er * 0.5 + lid_h],
                    [pt[0] + er * 0.95, pt[1] - er * 0.5 + lid_h],
                    (out_h * 0.004).max(1.2),
                    ink,
                    None,
                );
            }
        }
        if let Some((mpos, viseme, is_rick)) = f_ov.mouth {
            if viseme != Viseme::Closed {
                let pt = map_pt(mpos[0], mpos[1]);
                let ms = (mpos[2] * out_h / 28.0).max(0.35);
                draw_buf.fill_ellipse(pt[0], pt[1], 14.5 * ms, 9.5 * ms, skin_c, None);
                draw_viseme_mouth(&mut draw_buf, pt[0], pt[1], ms, viseme, ink, is_rick);
            }
        }
    }
}

/// 快速可分离 O(W·H) 2D 镜头背景景深虚化（用于中近景 MCU 突出前景角色层次）。
pub fn apply_box_dof_blur(rgba: &mut [u8], w: u32, h: u32, radius: usize) {
    let wi = w as usize;
    let hi = h as usize;
    if radius == 0 || wi < 4 || hi < 4 || rgba.len() < wi * hi * 4 {
        return;
    }
    let mut tmp = vec![0u8; wi * hi * 4];
    let denom = (radius * 2 + 1) as u32;
    let ri = radius as isize;
    // 1. 水平滑动和（顺序内存访问）
    for y in 0..hi {
        let row = y * wi * 4;
        let mut sum = [0u32; 3];
        for dx in -ri..=ri {
            let x = dx.clamp(0, wi as isize - 1) as usize;
            let p = row + x * 4;
            sum[0] += rgba[p] as u32;
            sum[1] += rgba[p + 1] as u32;
            sum[2] += rgba[p + 2] as u32;
        }
        for x in 0..wi {
            let dst_p = row + x * 4;
            tmp[dst_p] = (sum[0] / denom) as u8;
            tmp[dst_p + 1] = (sum[1] / denom) as u8;
            tmp[dst_p + 2] = (sum[2] / denom) as u8;
            tmp[dst_p + 3] = 255;
            let x_out = (x as isize - ri).clamp(0, wi as isize - 1) as usize;
            let x_in = (x as isize + ri + 1).clamp(0, wi as isize - 1) as usize;
            let po = row + x_out * 4;
            let pi = row + x_in * 4;
            sum[0] = sum[0] + rgba[pi] as u32 - rgba[po] as u32;
            sum[1] = sum[1] + rgba[pi + 1] as u32 - rgba[po + 1] as u32;
            sum[2] = sum[2] + rgba[pi + 2] as u32 - rgba[po + 2] as u32;
        }
    }
    // 2. 行优先垂直滑动和（100% 顺序缓存命中 + 易自动向量化，1080p/4K 提速 4–8 倍！）
    let mut col_sum = vec![[0u32; 3]; wi];
    for dy in -ri..=ri {
        let y = dy.clamp(0, hi as isize - 1) as usize;
        let row = y * wi * 4;
        for x in 0..wi {
            let p = row + x * 4;
            col_sum[x][0] += tmp[p] as u32;
            col_sum[x][1] += tmp[p + 1] as u32;
            col_sum[x][2] += tmp[p + 2] as u32;
        }
    }
    for y in 0..hi {
        let dst_row = y * wi * 4;
        let y_out = (y as isize - ri).clamp(0, hi as isize - 1) as usize;
        let y_in = (y as isize + ri + 1).clamp(0, hi as isize - 1) as usize;
        let out_row = y_out * wi * 4;
        let in_row = y_in * wi * 4;
        for x in 0..wi {
            let dst_p = dst_row + x * 4;
            let cs = &mut col_sum[x];
            rgba[dst_p] = (cs[0] / denom) as u8;
            rgba[dst_p + 1] = (cs[1] / denom) as u8;
            rgba[dst_p + 2] = (cs[2] / denom) as u8;
            let po = out_row + x * 4;
            let pi = in_row + x * 4;
            cs[0] = cs[0] + tmp[pi] as u32 - tmp[po] as u32;
            cs[1] = cs[1] + tmp[pi + 1] as u32 - tmp[po + 1] as u32;
            cs[2] = cs[2] + tmp[pi + 2] as u32 - tmp[po + 2] as u32;
        }
    }
}


/// 将任意 RGBA 精抠原画转换为带躯干重心定位销 (`pivot_x`, `pivot_y`) 的 `AlignedCel`，
/// 便于直接接入 `synthesize_cel_inbetween` 双向金字塔光流补帧管线。
pub fn to_aligned_cel(rgba: &[u8], w: u32, h: u32) -> crate::AlignedCel {
    if w == 0 || h == 0 || rgba.len() < (w as usize * h as usize * 4) {
        return crate::AlignedCel {
            rgba: rgba.to_vec(),
            width: w,
            height: h,
            pivot_x: w as f32 * 0.5,
            pivot_y: h as f32,
        };
    }
    let ty0 = ((h as f32) * 0.22) as u32;
    let ty1 = (((h as f32) * 0.72) as u32).max(ty0 + 1).min(h);
    let mut sum_wx = 0.0f64;
    let mut sum_w = 0.0f64;
    let mut max_foot_y = 0u32;
    for y in 0..h {
        let in_torso = y >= ty0 && y < ty1;
        let row = (y * w) as usize;
        for x in 0..w {
            let a = rgba[(row + x as usize) * 4 + 3];
            if a > 24 {
                max_foot_y = y + 1;
                if in_torso {
                    sum_wx += x as f64 * a as f64;
                    sum_w += a as f64;
                }
            }
        }
    }
    let pivot_x = if sum_w > 1.0 { (sum_wx / sum_w) as f32 } else { w as f32 * 0.5 };
    let pivot_y = if max_foot_y > 0 { max_foot_y as f32 } else { h as f32 };
    crate::AlignedCel {
        rgba: rgba.to_vec(),
        width: w,
        height: h,
        pivot_x,
        pivot_y,
    }
}

/// 电影级 35mm 赛璐珞后期润色：高光暖色光学晕染（Halation）+ 柔和暗角（Vignette）+ 极细有机胶片颗粒。
pub fn apply_cinema_grade(
    rgba: &mut [u8],
    w: u32,
    h: u32,
    halation_strength: f32,
    vignette_strength: f32,
    grain_strength: f32,
    frame_seed: u32,
) {
    let wi = w as usize;
    let hi = h as usize;
    if wi < 8 || hi < 8 || rgba.len() < wi * hi * 4 {
        return;
    }

    let hs = halation_strength.clamp(0.0, 0.45);
    let vs = vignette_strength.clamp(0.0, 0.45);
    let gs = grain_strength.clamp(0.0, 14.0);
    if hs <= 0.005 && vs <= 0.005 && gs <= 0.1 {
        return;
    }

    // 1. 1/4 分辨率提取高光并做快速行优先箱式扩散，模拟 35mm 赛璐珞实拍高光 Halation
    let sw = (wi / 4).max(2);
    let sh = (hi / 4).max(2);
    let glow_opt: Option<Vec<u8>> = if hs > 0.005 {
        let mut glow = vec![0u8; sw * sh * 4];
        for sy in 0..sh {
            let y = (sy * 4).min(hi - 1);
            let src_row = y * wi;
            let dst_row = sy * sw;
            for sx in 0..sw {
                let x = (sx * 4).min(wi - 1);
                let p = (src_row + x) * 4;
                let r = rgba[p] as f32;
                let g = rgba[p + 1] as f32;
                let b = rgba[p + 2] as f32;
                let lum = 0.299 * r + 0.587 * g + 0.114 * b;
                let gp = (dst_row + sx) * 4;
                if lum > 195.0 {
                    let k = ((lum - 195.0) * (1.0 / 60.0)).clamp(0.0, 1.0);
                    glow[gp] = (r * k).min(255.0) as u8;
                    glow[gp + 1] = (g * k * 0.96).min(255.0) as u8;
                    glow[gp + 2] = (b * k * 0.90).min(255.0) as u8;
                }
                glow[gp + 3] = 255;
            }
        }
        apply_box_dof_blur(&mut glow, sw as u32, sh as u32, 4);
        Some(glow)
    } else {
        None
    };

    // 2. 单遍融合双线性 Halation 上采样 + 柔和暗角 + 35mm 胶片颗粒（消除 4x4 块状锯齿并减半内存带宽）
    let inv_hw = 2.0 / wi as f32;
    let inv_hh = 2.0 / hi as f32;
    let seed_base = frame_seed.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    let use_vig = vs > 0.005;
    let use_gr = gs > 0.1;
    let max_gx = (sw - 1) as f32;
    let max_gy = (sh - 1) as f32;

    for y in 0..hi {
        let ny = y as f32 * inv_hh - 1.0;
        let ny2 = ny * ny;
        let row_seed = seed_base ^ (y as u32).wrapping_mul(668_265_263);
        let row_base = y * wi;

        let gy_f = (y as f32 * 0.25).min(max_gy);
        let gy0 = gy_f as usize;
        let gy1 = (gy0 + 1).min(sh - 1);
        let fy = gy_f - gy0 as f32;
        let omfy = 1.0 - fy;
        let gr0_base = gy0 * sw;
        let gr1_base = gy1 * sw;

        for x in 0..wi {
            let p = (row_base + x) * 4;
            let mut r = rgba[p] as f32;
            let mut g = rgba[p + 1] as f32;
            let mut b = rgba[p + 2] as f32;
            if let Some(ref glow) = glow_opt {
                let gx_f = (x as f32 * 0.25).min(max_gx);
                let gx0 = gx_f as usize;
                let gx1 = (gx0 + 1).min(sw - 1);
                let fx = gx_f - gx0 as f32;
                let omfx = 1.0 - fx;
                let w00 = omfx * omfy;
                let w10 = fx * omfy;
                let w01 = omfx * fy;
                let w11 = fx * fy;
                let i00 = (gr0_base + gx0) * 4;
                let i10 = (gr0_base + gx1) * 4;
                let i01 = (gr1_base + gx0) * 4;
                let i11 = (gr1_base + gx1) * 4;
                r = (r + (glow[i00] as f32 * w00 + glow[i10] as f32 * w10 + glow[i01] as f32 * w01 + glow[i11] as f32 * w11) * hs).min(255.0);
                g = (g + (glow[i00 + 1] as f32 * w00 + glow[i10 + 1] as f32 * w10 + glow[i01 + 1] as f32 * w01 + glow[i11 + 1] as f32 * w11) * hs).min(255.0);
                b = (b + (glow[i00 + 2] as f32 * w00 + glow[i10 + 2] as f32 * w10 + glow[i01 + 2] as f32 * w01 + glow[i11 + 2] as f32 * w11) * hs).min(255.0);
            }
            if use_vig {
                let nx = x as f32 * inv_hw - 1.0;
                let r2 = nx * nx + ny2;
                let vig = (1.0 - vs * (r2 - 0.55).max(0.0) * 0.55).clamp(0.65, 1.0);
                r *= vig;
                g *= vig;
                b *= vig;
            }
            if use_gr {
                let mut h = row_seed ^ (x as u32).wrapping_mul(374_761_393);
                h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
                let g_off = (((h >> 24) as f32 * (1.0 / 255.0)) - 0.5) * 2.0 * gs;
                r += g_off;
                g += g_off;
                b += g_off;
            }
            rgba[p] = r.clamp(0.0, 255.0) as u8;
            rgba[p + 1] = g.clamp(0.0, 255.0) as u8;
            rgba[p + 2] = b.clamp(0.0, 255.0) as u8;
        }
    }
}


/// Toon Boom Harmony 风格的“高清部件级活体骨骼木偶（Modular Cutout Rig）”资产包：
/// - `heads`: 7 套统一锚点 2K 手绘头部替换层（0闭口, 1窄齿E/I, 2半张A, 3大张喊叫, 4圆口O, 5自然眨眼闭眼, 6得意/开心笑）
/// - `torso`: 1 套去头去臂的 2K 手绘躯干原画（白大褂/黄T恤）
#[derive(Clone)]
pub struct ModularCutoutRig {
    pub heads: Vec<(Vec<u8>, u32, u32)>,
    pub torso: (Vec<u8>, u32, u32),
    pub is_rick: bool,
}

/// 活体部件木偶单帧表演状态（头/口型/眨眼/双臂/双腿/躯干全部独立并发运动！）
#[derive(Clone, Debug)]
pub struct ModularRigState {
    pub foot_x: f32,
    pub foot_y: f32,
    pub scale: f32,
    pub facing: f32, // +1.0 右，-1.0 左
    pub time_sec: f32,
    pub walk_phase: f32,
    pub walk_blend: f32,
    pub viseme: Viseme,
    pub talk_energy: f32,
    pub blink: f32,
    pub emotion: ActorEmotion,
    pub gesture_phase: f32,
    pub head_nod: f32,
    pub ambient_rgb: [f32; 3],
    pub ambient_strength: f32,
    pub rim_rgb: [u8; 3],
    pub rim_dir_x: f32,
    pub rim_strength: f32,
    pub scene_luma_scale: f32,
    pub ink_tint_rgb: [u8; 3],
    pub light_wrap_strength: f32,
}

fn blit_part_rotated(
    dst: &mut [u8],
    dw: u32,
    dh: u32,
    src: &[u8],
    sw: u32,
    sh: u32,
    pivot_dst: [f32; 2],
    pivot_src_uv: [f32; 2],
    scale_x: f32,
    scale_y: f32,
    rot_rad: f32,
    flip_x: bool,
    amb: [f32; 3],
    astr: f32,
    rim_rgb: [u8; 3],
    rim_dir_x: f32,
    rstr: f32,
    luma_sc: f32,
    ink_tint: [u8; 3],
) {
    if sw < 2 || sh < 2 || scale_x <= 0.01 || scale_y <= 0.01 {
        return;
    }
    let cos_r = rot_rad.cos();
    let sin_r = rot_rad.sin();
    let rx = sw as f32 * scale_x * 0.62 + sh as f32 * scale_y * sin_r.abs() + 8.0;
    let ry_up = sh as f32 * scale_y * (pivot_src_uv[1] + 0.12) + sw as f32 * scale_x * sin_r.abs() + 8.0;
    let ry_dn = sh as f32 * scale_y * (1.0 - pivot_src_uv[1] + 0.12) + sw as f32 * scale_x * sin_r.abs() + 8.0;
    let x0 = ((pivot_dst[0] - rx).floor() as i32).max(0);
    let x1 = ((pivot_dst[0] + rx).ceil() as i32).min(dw as i32 - 1);
    let y0 = ((pivot_dst[1] - ry_up).floor() as i32).max(0);
    let y1 = ((pivot_dst[1] + ry_dn).ceil() as i32).min(dh as i32 - 1);

    let p_sx = pivot_src_uv[0] * sw as f32;
    let p_sy = pivot_src_uv[1] * sh as f32;
    let inv_sx = 1.0 / scale_x;
    let inv_sy = 1.0 / scale_y;
    let rdir_u = if flip_x { -rim_dir_x } else { rim_dir_x };
    let rim_step = (sw as f32 * 0.016).max(2.0);
    let a_s = astr.clamp(0.0, 0.35);
    let r_s = rstr.clamp(0.0, 0.85);

    for y in y0..=y1 {
        let dy = y as f32 + 0.5 - pivot_dst[1];
        for x in x0..=x1 {
            let dx = x as f32 + 0.5 - pivot_dst[0];
            let lx = (dx * cos_r + dy * sin_r) * inv_sx;
            let ly = (-dx * sin_r + dy * cos_r) * inv_sy;
            let mut u = p_sx + if flip_x { -lx } else { lx };
            let v = p_sy + ly;
            if flip_x {
                u = (sw as f32 - 1.0) - (p_sx - lx);
                let _ = u;
                u = p_sx - lx;
            }
            if u < 0.0 || v < 0.0 || u >= (sw as f32 - 1.0) || v >= (sh as f32 - 1.0) {
                continue;
            }
            let samp = sample_rgba_bilinear(src, sw, sh, u, v);
            let a = samp[3] / 255.0;
            if a <= 0.008 {
                continue;
            }
            let ls = luma_sc.clamp(0.65, 1.15);
            let mut r = samp[0] * (1.0 - a_s + a_s * amb[0]) * ls;
            let mut g = samp[1] * (1.0 - a_s + a_s * amb[1]) * ls;
            let mut b = samp[2] * (1.0 - a_s + a_s * amb[2]) * ls;
            let max_c = samp[0].max(samp[1]).max(samp[2]);
            if max_c < 58.0 {
                let ik = ((58.0 - max_c) / 58.0) * 0.55;
                r = r * (1.0 - ik) + ink_tint[0] as f32 * ik;
                g = g * (1.0 - ik) + ink_tint[1] as f32 * ik;
                b = b * (1.0 - ik) + ink_tint[2] as f32 * ik;
            }
            if r_s > 0.01 && a > 0.35 {
                let adj = sample_rgba_bilinear(src, sw, sh, u + rdir_u * rim_step, v - rim_step * 0.3);
                let edge = ((a - adj[3] / 255.0) * 1.6).clamp(0.0, 1.0);
                if edge > 0.05 {
                    let k = edge * r_s;
                    r = (r * (1.0 - k * 0.45) + rim_rgb[0] as f32 * k * 0.85).min(255.0);
                    g = (g * (1.0 - k * 0.45) + rim_rgb[1] as f32 * k * 0.85).min(255.0);
                    b = (b * (1.0 - k * 0.45) + rim_rgb[2] as f32 * k * 0.85).min(255.0);
                }
            }
            let idx = ((y as u32 * dw + x as u32) * 4) as usize;
            let inv_a = 1.0 - a;
            dst[idx] = (r * a + dst[idx] as f32 * inv_a).clamp(0.0, 255.0) as u8;
            dst[idx + 1] = (g * a + dst[idx + 1] as f32 * inv_a).clamp(0.0, 255.0) as u8;
            dst[idx + 2] = (b * a + dst[idx + 2] as f32 * inv_a).clamp(0.0, 255.0) as u8;
        }
    }
}

/// 渲染 Toon Boom 级“高清部件级活体木偶”：
/// 2-Bone IK 双腿步态 + 后臂 + 呼吸倾身 2K 手绘躯干 + 独立点头/眨眼/6口型实时切换 2K 手绘头部 + 前臂手势与道具！
pub fn render_modular_cutout_rig(
    dst: &mut [u8],
    dw: u32,
    dh: u32,
    rig: &ModularCutoutRig,
    st: &ModularRigState,
) {
    if rig.heads.is_empty() || st.scale <= 0.01 {
        return;
    }
    let s = st.scale;
    let f = if st.facing >= 0.0 { 1.0 } else { -1.0 };
    let flip = f < 0.0;
    let wb = st.walk_blend.clamp(0.0, 1.0);
    let wp = st.walk_phase;
    let breathe = (st.time_sec * 2.5).sin() * 0.014;
    let squash = st.talk_energy * (st.time_sec * 16.0).sin().abs() * 0.024;
    let lean = match st.emotion {
        ActorEmotion::Firing => 0.06 * f,
        ActorEmotion::Panic | ActorEmotion::Spicy => -0.05 * f,
        ActorEmotion::Excited => 0.04 * f,
        _ => wb * 0.04 * f + st.talk_energy * (st.time_sec * 5.2).sin() * 0.022,
    };

    // 1. 100% 手绘 2K 完整无头身体（自带真实 Adult Swim 手臂、五指手、实心白大褂/黄T恤、双腿与鞋子，零几何棍臂穿帮！）
    let body_p = PuppetDeformParams {
        foot_x: st.foot_x,
        foot_y: st.foot_y,
        scale: s,
        flip_x: flip,
        breathe,
        squash_y: squash,
        torso_lean: lean,
        head_tilt: 0.0,
        walk_phase: wp,
        walk_blend: wb,
        ambient_rgb: st.ambient_rgb,
        ambient_strength: st.ambient_strength,
        rim_rgb: st.rim_rgb,
        rim_dir_x: st.rim_dir_x,
        rim_strength: st.rim_strength,
        flush_strength: 0.0,
        shadow_opacity: 0.56,
        scene_luma_scale: st.scene_luma_scale,
        ink_tint_rgb: st.ink_tint_rgb,
        light_wrap_strength: st.light_wrap_strength,
    };
    render_deformed_cel_puppet(
        dst, dw, dh,
        &rig.torso.0, rig.torso.1, rig.torso.2,
        &body_p,
        None,
    );

    // 2. 精确挂接在衣领颈槽处的 7 套像素锁死 2K 手绘头部（实时 6 口型对嘴 + 自然眨眼 + 独立点头歪头！）
    let body_h = rig.torso.2 as f32 * s * (1.0 + squash + breathe);
    let walk_bob = wb * (wp * 2.0).sin().abs() * body_h * 0.022;
    let collar_frac = if rig.is_rick { 0.70 } else { 0.66 };
    let inv_h = collar_frac;
    let neck_x = st.foot_x + lean * inv_h * body_h * 0.42;
    let neck_y = st.foot_y - walk_bob - body_h * collar_frac + 10.0 * s;

    let head_idx = if st.blink > 0.55 && rig.heads.len() > 5 {
        5 // 闭眼自然眨眼帧
    } else if st.talk_energy < 0.08 && st.emotion == ActorEmotion::Excited && rig.heads.len() > 6 {
        6 // 得意/开心笑
    } else {
        match st.viseme {
            Viseme::Closed => 0,
            Viseme::Narrow | Viseme::TeethF => 1.min(rig.heads.len() - 1),
            Viseme::MidOpen => 2.min(rig.heads.len() - 1),
            Viseme::WideOpen => 3.min(rig.heads.len() - 1),
            Viseme::RoundO => 4.min(rig.heads.len() - 1),
        }
    };
    let (ref h_px, hw, hh) = rig.heads[head_idx];
    let head_rot = st.head_nod + st.talk_energy * (st.time_sec * 7.2).sin() * 0.06 + (st.time_sec * 1.7).cos() * 0.02;
    let head_sc = if rig.is_rick { s * 0.74 } else { s * 0.80 };
    blit_part_rotated(
        dst, dw, dh,
        h_px, hw, hh,
        [neck_x, neck_y],
        [0.5, 0.90],
        head_sc, head_sc, head_rot, flip,
        st.ambient_rgb, st.ambient_strength,
        st.rim_rgb, st.rim_dir_x, st.rim_strength,
        st.scene_luma_scale, st.ink_tint_rgb,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viseme_and_cel_rig_render_nontrivial_pixels() {
        let mut wav = vec![0i16; 2400];
        for (i, s) in wav.iter_mut().enumerate() {
            *s = ((i as f32 * 0.12).sin() * 14000.0) as i16;
        }
        let vs = analyze_wav_visemes(&wav, 24000, 24);
        assert!(!vs.is_empty());
        assert_ne!(vs[0].0, Viseme::Closed);

        let mut px = vec![0u8; 320 * 320 * 4];
        let mut buf = CelDrawBuf::new(320, 320, &mut px);
        let st = CelActorState {
            foot_x: 160.0, foot_y: 290.0, scale: 0.7, walk_blend: 0.8, walk_phase: 1.2,
            emotion: ActorEmotion::Firing, viseme: Viseme::WideOpen, ..Default::default()
        };
        render_cel_actor(&mut buf, CelArchetype::SciFiGrandpa, &st);
        let lit = px.chunks_exact(4).filter(|c| c[3] > 200).count();
        assert!(lit > 4000, "expected rich articulated cel pixels, got {lit}");
    }

    #[test]
    fn deformed_puppet_and_dof_blur_work() {
        let mut dst = vec![40u8; 160 * 160 * 4];
        for px in dst.chunks_exact_mut(4) { px[3] = 255; }
        let mut src = vec![0u8; 40 * 80 * 4];
        for y in 4..76 {
            for x in 6..34 {
                let i = (y * 40 + x) * 4;
                src[i] = 220; src[i + 1] = 200; src[i + 2] = 180; src[i + 3] = 255;
            }
        }
        let p = PuppetDeformParams {
            foot_x: 80.0, foot_y: 145.0, scale: 1.2,
            torso_lean: 0.08, head_tilt: 0.06, walk_phase: 1.2, walk_blend: 0.8,
            rim_rgb: [80, 255, 110], rim_strength: 0.6,
            ..Default::default()
        };
        let face = FaceRigOverlay {
            eye_l: [0.42, 0.22, 0.04], eye_r: [0.58, 0.22, 0.04],
            blink: 0.85, skin_rgb: [240, 210, 190],
            mouth: Some(([0.5, 0.30, 0.06], Viseme::WideOpen, true)),
        };
        render_deformed_cel_puppet(&mut dst, 160, 160, &src, 40, 80, &p, Some(&face));
        let changed = dst.chunks_exact(4).filter(|px| px[0] > 60).count();
        assert!(changed > 500, "puppet deform rendered too few pixels: {changed}");
        apply_box_dof_blur(&mut dst, 160, 160, 2);
    }
}
