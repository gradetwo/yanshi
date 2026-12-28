//! 2D 虚拟摄影机与多平面景深视差系统（Multiplane Parallax + DOF）。

use serde::{Deserialize, Serialize};

use crate::keyframe::{Affine2D, AnimTrack};

/// 2D 虚拟摄影机轨道（支持推拉摇移、旋转与景深焦点控制）。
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
        }
    }

    /// 在第 `frame` 帧采样摄影机状态。
    #[must_use]
    pub fn sample(&self, frame: f32) -> CameraSample {
        CameraSample {
            x: self.x.sample(frame),
            y: self.y.sample(frame),
            zoom: self.zoom.sample(frame).clamp(0.05, 32.0),
            rotation_deg: self.rotation_deg.sample(frame),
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
}
