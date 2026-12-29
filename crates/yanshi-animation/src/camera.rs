//! 2D 虚拟摄影机与多平面景深视差系统（Multiplane Parallax + DOF）。

use serde::{Deserialize, Serialize};

use crate::keyframe::{Affine2D, AnimTrack, Easing};

fn default_shake_freq() -> f32 { 14.0 }
fn default_shake_decay() -> f32 { 2.0 }
fn default_shake_seed() -> u64 { 2026 }

/// 确定性 1D 平滑值噪声（输出范围 `[-1.0, 1.0]`），用于镜头冲击震动与手持呼吸漂移。
fn smooth_noise_1d(t: f32, seed: u64) -> f32 {
    let i0 = t.floor() as i64;
    let f = t - t.floor();
    let u = f * f * (3.0 - 2.0 * f);
    let hash = |idx: i64| -> f32 {
        let mut h = (idx as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ seed.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        h = (h ^ (h >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        h = (h ^ (h >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        h ^= h >> 31;
        ((h & 0xFFFF) as f32 / 32767.5) - 1.0
    };
    let a = hash(i0);
    let b = hash(i0 + 1);
    a + (b - a) * u
}

/// 程序化镜头冲击震动（如重击、鼓点、爆炸瞬间），自动按指数衰减并带轻微旋转抖动。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CameraShake {
    /// 触发起始帧。
    pub start_frame: f32,
    /// 持续帧数（> 0）。
    pub duration_frames: f32,
    /// 最大位移振幅（像素）。
    pub amplitude_px: f32,
    /// 最大旋转抖动角度（度，默认 0.0）。
    #[serde(default)]
    pub rotation_deg: f32,
    /// 震动主频（Hz，按 24fps 归一化，默认 14.0）。
    #[serde(default = "default_shake_freq")]
    pub frequency_hz: f32,
    /// 衰减指数（1.0 线性衰减，2.0 二次衰减，越大收束越干脆，默认 2.0）。
    #[serde(default = "default_shake_decay")]
    pub decay: f32,
    /// 随机种子（默认 2026）。
    #[serde(default = "default_shake_seed")]
    pub seed: u64,
}

fn default_follow_damping() -> f32 { 0.65 }
fn default_follow_weight() -> f32 { 1.0 }

/// 摄影机自动跟随目标轨道配置（支持平滑阻尼滞后、安全死区与构图偏移）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CameraFollowConfig {
    /// 被跟随的目标图层轨道 ID（`Track::id`）。
    pub target_track_id: String,
    /// 构图水平偏移（像素，正值使镜头中心偏右，目标偏左；默认 0.0）。
    #[serde(default)]
    pub offset_x: f32,
    /// 构图垂直偏移（像素，默认 0.0）。
    #[serde(default)]
    pub offset_y: f32,
    /// 跟随平滑阻尼（`0.0` 严格锁死目标，`0.65` 电影级柔顺跟拍，`0.92` 强惯性滞后）。
    #[serde(default = "default_follow_damping")]
    pub damping: f32,
    /// 中心死区半径（像素）：目标在死区内微动时不拉动镜头，避免画面琐碎晃动。
    #[serde(default)]
    pub deadzone_px: f32,
    /// 跟随混合权重（`0.0..=1.0`，`1.0` 完全跟随，`0.5` 与手写镜头关键帧各占一半）。
    #[serde(default = "default_follow_weight")]
    pub weight: f32,
}

/// 2D 虚拟摄影机轨道（支持推拉摇移、旋转、景深焦点控制、程序化冲击震动与手持漂移）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Camera2D {
    /// 摄影机中心在世界坐标系下的 X（默认为画布中心）。
    pub x: AnimTrack<f32>,
    /// 摄影机中心在世界坐标系下的 Y（默认为画布中心）。
    pub y: AnimTrack<f32>,
    /// 缩放倍率（1.0 为原始比例，>1.0 推进，<1.0 拉远）。
    pub zoom: AnimTrack<f32>,
    /// 摄影机平面旋转角度（度）。
    pub rotation_deg: AnimTrack<f32>,
    /// 景深焦点所在深度（0.0 = 中景主平面，负值 = 远景，正值 = 近景）。
    pub focus_depth: AnimTrack<f32>,
    /// 景深散焦模糊系数（像素 / 深度单位；0.0 关闭景深模糊）。
    pub dof_strength: AnimTrack<f32>,
    /// 程序化冲击震动列表（支持多段叠加，自动平滑衰减）。
    #[serde(default)]
    pub shakes: Vec<CameraShake>,
    /// 常驻手持摄影微漂移振幅（像素；0.0 关闭）。
    #[serde(default)]
    pub handheld_amp_px: f32,
    /// 常驻手持摄影漂移频率（Hz；0.0 时默认 1.4Hz）。
    #[serde(default)]
    pub handheld_freq_hz: f32,
    /// 可选目标轨道跟拍配置（渲染合成时自动平滑追踪目标图层世界坐标）。
    #[serde(default)]
    pub follow: Option<CameraFollowConfig>,
}

impl Default for Camera2D {
    fn default() -> Self {
        Self::centered(1280, 720)
    }
}

/// 单帧采样后的摄影机快照。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraSample {
    pub x: f32,
    pub y: f32,
    pub zoom: f32,
    pub rotation_deg: f32,
    pub focus_depth: f32,
    pub dof_strength: f32,
}

impl Camera2D {
    /// 创建静止在画布中心的默认摄影机（世界绝对坐标：`x = W/2`, `y = H/2`）。
    ///
    /// 若想按「相对画面中心的偏移量 `(dx, dy)`」写关键帧，请使用
    /// [`Self::with_offset_keyframes`]，避免直接覆盖 `x`/`y` 误把画布移出屏幕。
    #[must_use]
    pub fn centered(canvas_w: u32, canvas_h: u32) -> Self {
        Self {
            x: AnimTrack::constant(canvas_w as f32 * 0.5),
            y: AnimTrack::constant(canvas_h as f32 * 0.5),
            zoom: AnimTrack::constant(1.0),
            rotation_deg: AnimTrack::constant(0.0),
            focus_depth: AnimTrack::constant(0.0),
            dof_strength: AnimTrack::constant(0.0),
            shakes: Vec::new(),
            handheld_amp_px: 0.0,
            handheld_freq_hz: 0.0,
            follow: None,
        }
    }

    /// 按**相对画布中心的偏移量 `(dx, dy)`** 构造摄影机关键帧（自动加上 `(W/2, H/2)`）。
    #[must_use]
    pub fn with_offset_keyframes(
        canvas_w: u32,
        canvas_h: u32,
        dx: AnimTrack<f32>,
        dy: AnimTrack<f32>,
    ) -> Self {
        let cx = canvas_w as f32 * 0.5;
        let cy = canvas_h as f32 * 0.5;
        let mut x = dx;
        x.default_value += cx;
        for kf in &mut x.keyframes {
            kf.value += cx;
        }
        let mut y = dy;
        y.default_value += cy;
        for kf in &mut y.keyframes {
            kf.value += cy;
        }
        Self {
            x,
            y,
            zoom: AnimTrack::constant(1.0),
            rotation_deg: AnimTrack::constant(0.0),
            focus_depth: AnimTrack::constant(0.0),
            dof_strength: AnimTrack::constant(0.0),
            shakes: Vec::new(),
            handheld_amp_px: 0.0,
            handheld_freq_hz: 0.0,
            follow: None,
        }
    }

    /// 追加一段程序化冲击震动。
    pub fn add_shake(&mut self, shake: CameraShake) {
        self.shakes.push(shake);
    }

    /// 启用常驻手持摄影呼吸漂移（链式构造）。
    #[must_use]
    pub fn with_handheld(mut self, amp_px: f32, freq_hz: f32) -> Self {
        self.handheld_amp_px = amp_px.max(0.0);
        self.handheld_freq_hz = freq_hz.max(0.0);
        self
    }

    /// 启用目标轨道平滑跟拍（链式构造）。
    #[must_use]
    pub fn with_follow(mut self, cfg: CameraFollowConfig) -> Self {
        self.follow = Some(cfg);
        self
    }

    /// 经典希区柯克式滑动变焦曲线（Dolly Zoom）：在 `[start_frame, end_frame]` 平滑推拉焦距。
    pub fn dolly_zoom(
        &mut self,
        start_frame: f32,
        end_frame: f32,
        start_zoom: f32,
        end_zoom: f32,
        easing: Easing,
    ) {
        self.zoom.set_keyframe(start_frame, start_zoom.max(0.05), easing);
        self.zoom.set_keyframe(end_frame, end_zoom.max(0.05), Easing::Linear);
    }

    /// 电影级甩镜横摇（Whip Pan）：使用 `EaseInOutExpo` 快速从当前位偏移 `(dx, dy)`。
    pub fn whip_pan(&mut self, start_frame: f32, end_frame: f32, dx: f32, dy: f32) {
        let sx = self.x.sample(start_frame);
        let sy = self.y.sample(start_frame);
        self.x.set_keyframe(start_frame, sx, Easing::EaseInOutExpo);
        self.y.set_keyframe(start_frame, sy, Easing::EaseInOutExpo);
        self.x.set_keyframe(end_frame, sx + dx, Easing::Linear);
        self.y.set_keyframe(end_frame, sy + dy, Easing::Linear);
    }

    /// 纪录片/静态原画经典 Ken Burns 缓慢推拉摇移。
    pub fn ken_burns(
        &mut self,
        start_frame: f32,
        end_frame: f32,
        start_center: [f32; 2],
        end_center: [f32; 2],
        start_zoom: f32,
        end_zoom: f32,
    ) {
        self.x.set_keyframe(start_frame, start_center[0], Easing::EaseInOutSine);
        self.y.set_keyframe(start_frame, start_center[1], Easing::EaseInOutSine);
        self.zoom.set_keyframe(start_frame, start_zoom.max(0.05), Easing::EaseInOutSine);
        self.x.set_keyframe(end_frame, end_center[0], Easing::Linear);
        self.y.set_keyframe(end_frame, end_center[1], Easing::Linear);
        self.zoom.set_keyframe(end_frame, end_zoom.max(0.05), Easing::Linear);
    }

    /// 景深拉焦（Rack Focus）：在 `[start_frame, end_frame]` 平滑切换 `focus_depth`。
    pub fn rack_focus(
        &mut self,
        start_frame: f32,
        end_frame: f32,
        from_depth: f32,
        to_depth: f32,
        easing: Easing,
    ) {
        self.focus_depth.set_keyframe(start_frame, from_depth, easing);
        self.focus_depth.set_keyframe(end_frame, to_depth, Easing::Linear);
    }

    /// 在第 `frame` 帧采样摄影机状态（自动叠加所有激活的冲击震动与手持漂移）。
    #[must_use]
    pub fn sample(&self, frame: f32) -> CameraSample {
        let mut x = self.x.sample(frame);
        let mut y = self.y.sample(frame);
        let mut rot = self.rotation_deg.sample(frame);
        for s in &self.shakes {
            let dur = s.duration_frames.max(0.001);
            if frame >= s.start_frame && frame <= s.start_frame + dur {
                let u = ((frame - s.start_frame) / dur).clamp(0.0, 1.0);
                let env = (1.0 - u).powf(s.decay.clamp(0.2, 6.0));
                let phase = (frame - s.start_frame) * (s.frequency_hz.clamp(0.5, 60.0) / 24.0);
                x += smooth_noise_1d(phase, s.seed) * s.amplitude_px * env;
                y += smooth_noise_1d(phase + 31.7, s.seed.wrapping_add(1)) * s.amplitude_px * env;
                rot += smooth_noise_1d(phase * 0.85 + 73.3, s.seed.wrapping_add(2)) * s.rotation_deg * env;
            }
        }
        if self.handheld_amp_px > 0.001 {
            let freq = if self.handheld_freq_hz > 0.01 { self.handheld_freq_hz } else { 1.4 };
            let phase = frame * (freq / 24.0);
            x += smooth_noise_1d(phase, 0xA11CE) * self.handheld_amp_px;
            y += smooth_noise_1d(phase * 1.13 + 19.3, 0xB0B0) * self.handheld_amp_px * 0.85;
            rot += smooth_noise_1d(phase * 0.71 + 47.9, 0xCAFE) * (self.handheld_amp_px * 0.04).clamp(0.0, 2.5);
        }
        CameraSample {
            x,
            y,
            zoom: self.zoom.sample(frame).clamp(0.05, 32.0),
            rotation_deg: rot,
            focus_depth: self.focus_depth.sample(frame),
            dof_strength: self.dof_strength.sample(frame).max(0.0),
        }
    }
}

impl CameraSample {
    /// 计算指定图层（视差系数 `parallax_factor`）从世界坐标到屏幕像素坐标的仿射变换。
    ///
    /// - `parallax_factor = 0.0`：锁死在屏幕（如片头字幕、固定宣纸底纹）。
    /// - `parallax_factor = 0.3`：远景层（远山缓慢移动，产生空间纵深）。
    /// - `parallax_factor = 1.0`：主平面（与摄影机 1:1 跟随）。
    /// - `parallax_factor = 1.4`：前景层（近处树枝/芦苇快速掠过）。
    #[must_use]
    pub fn world_to_screen(
        self,
        viewport_w: u32,
        viewport_h: u32,
        parallax_factor: f32,
    ) -> Affine2D {
        let half_w = viewport_w as f32 * 0.5;
        let half_h = viewport_h as f32 * 0.5;
        let pf = parallax_factor.clamp(0.0, 4.0);
        // 当 pf == 0 时完全锁屏；否则按 pf 插值摄影机偏移与缩放
        let eff_cx = half_w + (self.x - half_w) * pf;
        let eff_cy = half_h + (self.y - half_h) * pf;
        let eff_zoom = 1.0 + (self.zoom - 1.0) * pf;
        let eff_rot = -self.rotation_deg * pf;

        let to_viewport_center = Affine2D::translation(half_w, half_h);
        let scale = Affine2D::scale(eff_zoom, eff_zoom);
        let rot = Affine2D::rotation_deg(eff_rot);
        let from_cam_center = Affine2D::translation(-eff_cx, -eff_cy);

        to_viewport_center
            .then_after(scale)
            .then_after(rot)
            .then_after(from_cam_center)
    }

    /// 根据图层深度计算景深模糊半径（像素）。
    #[must_use]
    pub fn dof_blur_radius(self, layer_depth: f32) -> f32 {
        if self.dof_strength <= 0.01 {
            return 0.0;
        }
        ((layer_depth - self.focus_depth).abs() * self.dof_strength).clamp(0.0, 24.0)
    }

    /// 将目标轨道的世界坐标 `(target_x, target_y)` 按死区与权重混合到当前摄影机中心。
    pub fn apply_follow_target(&mut self, target_x: f32, target_y: f32, cfg: &CameraFollowConfig) {
        let w = cfg.weight.clamp(0.0, 1.0);
        if w <= 1e-4 {
            return;
        }
        let desired_x = target_x + cfg.offset_x;
        let desired_y = target_y + cfg.offset_y;
        let dx = desired_x - self.x;
        let dy = desired_y - self.y;
        let dist = (dx * dx + dy * dy).sqrt();
        let dz = cfg.deadzone_px.max(0.0);
        if dist <= dz || dist <= 1e-5 {
            return;
        }
        let move_frac = ((dist - dz) / dist) * w;
        self.x += dx * move_frac;
        self.y += dy * move_frac;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parallax_scales_camera_pan_proportionally() {
        let mut cam = Camera2D::centered(800, 600);
        cam.x.default_value = 500.0; // 右移 100px
        let sample = cam.sample(0.0);

        let far = sample.world_to_screen(800, 600, 0.3);
        let mid = sample.world_to_screen(800, 600, 1.0);
        let near = sample.world_to_screen(800, 600, 1.5);

        let (fx, _) = far.transform_point(400.0, 300.0);
        let (mx, _) = mid.transform_point(400.0, 300.0);
        let (nx, _) = near.transform_point(400.0, 300.0);

        assert!((fx - 370.0).abs() < 1e-3);
        assert!((mx - 300.0).abs() < 1e-3);
        assert!((nx - 250.0).abs() < 1e-3);
    }

    #[test]
    fn camera_shake_decays_and_handheld_drifts_smoothly() {
        let mut cam = Camera2D::centered(800, 600);
        cam.add_shake(CameraShake {
            start_frame: 10.0,
            duration_frames: 12.0,
            amplitude_px: 20.0,
            rotation_deg: 2.0,
            frequency_hz: 16.0,
            decay: 2.0,
            seed: 42,
        });
        // 触发前与结束后完全归零
        let before = cam.sample(5.0);
        assert!((before.x - 400.0).abs() < 1e-4 && (before.y - 300.0).abs() < 1e-4);
        let after = cam.sample(25.0);
        assert!((after.x - 400.0).abs() < 1e-4 && (after.y - 300.0).abs() < 1e-4);
        // 震动期内应产生可见偏移，且末段能量弱于初段
        let early: f32 = (10..15).map(|f| {
            let s = cam.sample(f as f32 + 0.35);
            (s.x - 400.0).hypot(s.y - 300.0)
        }).sum();
        let late: f32 = (18..22).map(|f| {
            let s = cam.sample(f as f32 + 0.35);
            (s.x - 400.0).hypot(s.y - 300.0)
        }).sum();
        assert!(early > 1.0, "shake should displace camera, got {early}");
        assert!(early > late, "shake should decay over time: early={early} late={late}");

        // 常驻手持漂移
        let hh = Camera2D::centered(800, 600).with_handheld(6.0, 1.8);
        let d0 = hh.sample(4.5);
        let d1 = hh.sample(16.5);
        assert!((d0.x - d1.x).abs() > 0.05 || (d0.y - d1.y).abs() > 0.05);
    }

    #[test]
    fn camera_follow_respects_deadzone_offset_and_weight() {
        let mut cam = Camera2D::centered(1000, 600);
        let cfg = CameraFollowConfig {
            target_track_id: "hero".to_owned(),
            offset_x: 20.0,
            offset_y: -10.0,
            damping: 0.5,
            deadzone_px: 30.0,
            weight: 0.5,
        };
        cam = cam.with_follow(cfg.clone());
        let mut s_in = cam.sample(0.0);
        // target at (500, 300) + (20, -10) = (520, 290), dist = 22.36 <= deadzone 30 -> no move
        s_in.apply_follow_target(500.0, 300.0, &cfg);
        assert!((s_in.x - 500.0).abs() < 1e-4);
        assert!((s_in.y - 300.0).abs() < 1e-4);

        // target far away at (700, 310) -> desired (720, 300), dx = 220, outside deadzone 30 -> excess 190 * 0.5 = 95
        let mut s_out = cam.sample(0.0);
        s_out.apply_follow_target(700.0, 310.0, &cfg);
        assert!((s_out.x - 595.0).abs() < 1e-3, "got x={}", s_out.x);
        assert!((s_out.y - 300.0).abs() < 1e-3, "got y={}", s_out.y);
    }

    #[test]
    fn camera_cinematography_helpers_set_expected_curves() {
        let mut cam = Camera2D::centered(1280, 720);
        cam.ken_burns(0.0, 24.0, [600.0, 360.0], [680.0, 320.0], 1.0, 1.2);
        cam.rack_focus(0.0, 24.0, 0.0, 2.0, Easing::EaseInOutCubic);
        let s0 = cam.sample(0.0);
        let s24 = cam.sample(24.0);
        assert!((s0.x - 600.0).abs() < 1e-2 && (s24.x - 680.0).abs() < 1e-2);
        assert!((s0.zoom - 1.0).abs() < 1e-3 && (s24.zoom - 1.2).abs() < 1e-3);
        assert!((s0.focus_depth - 0.0).abs() < 1e-3 && (s24.focus_depth - 2.0).abs() < 1e-3);

        cam.whip_pan(24.0, 36.0, 200.0, -50.0);
        let s36 = cam.sample(36.0);
        assert!((s36.x - 880.0).abs() < 1e-2 && (s36.y - 270.0).abs() < 1e-2);
    }
}
