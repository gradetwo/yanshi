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

fn draw_viseme_mouth(buf: &mut CelDrawBuf, mx: f32, my: f32, s: f32, viseme: Viseme, ink: [u8; 4], is_rick: bool) {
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
}
