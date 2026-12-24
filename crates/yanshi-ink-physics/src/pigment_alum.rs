//! 模块 5：矿物质颜料颗粒沉降（Granulation）与胶矾留白防渗掩码（Alum Sizing Mask）。

use crate::tile_field::{PixelRect, SparseTileGrid, TileCoord, TILE_PIXELS, TILE_SIZE};
use serde::{Deserialize, Serialize};

/// 国画颜料物理属性：控制颗粒沉降（Granulation）与随水扩散率 γ_p。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PigmentPhysicsSpec {
    /// 颜料 ID（如 `"pine_soot"`, `"azurite"`, `"hua_qing"`, `"hu_fen"`）。
    pub id: String,
    /// 中文传统名。
    pub name_zh: String,
    /// 颗粒沉降权重 `0.0..=1.0`（植物色 ~0.05，松烟墨 ~0.18，重矿物 ~0.78，蛤粉 ~0.65）。
    pub granulation: f32,
    /// 随水扩散率 γ_p `0.15..=0.95`（重矿物 ~0.28，松烟墨 ~0.62，植物色 ~0.85）。
    pub diffusivity: f32,
    /// 默认参考 RGB（仅当未指定自定义色时回退使用）。
    pub default_rgb: [u8; 3],
    /// 是否为半覆盖/不透明矿物粉质（如石青/石绿/蛤粉）。
    pub is_opaque_mineral: bool,
    /// 颗粒谷底沉降速率 `0.0..=1.0`（重矿物 ~0.86，墨 ~0.35，植物透明色 ~0.12）。
    #[serde(default = "default_settling")]
    pub settling: f32,
    /// 宣纸纤维染色附着力 `0.0..=1.0`（植物透明色 ~0.82 抗冲刷染色，重矿物 ~0.18 易被撞水推开）。
    #[serde(default = "default_staining")]
    pub staining: f32,
}

fn default_settling() -> f32 {
    0.36
}

fn default_staining() -> f32 {
    0.55
}

impl PigmentPhysicsSpec {
    /// 根据颜料名（支持中英文与常见别名）解析物理属性；未知名称回退为松烟墨。
    pub fn resolve(name: &str) -> Self {
        let key = name.trim().to_ascii_lowercase();
        match key.as_str() {
            // ── 墨类 ──
            "pine_soot" | "songyan" | "松烟" | "松烟墨" => Self {
                id: "pine_soot".into(),
                name_zh: "松烟墨".into(),
                granulation: 0.18,
                diffusivity: 0.62,
                default_rgb: [18, 18, 20],
                is_opaque_mineral: false,
                settling: 0.36,
                staining: 0.62,
            },
            "oil_soot" | "youyan" | "油烟" | "油烟墨" | "jiao_mo" | "焦墨" => Self {
                id: "oil_soot".into(),
                name_zh: "油烟墨".into(),
                granulation: 0.16,
                diffusivity: 0.60,
                default_rgb: [12, 11, 10],
                is_opaque_mineral: false,
                settling: 0.34,
                staining: 0.64,
            },
            "tea_ink" | "茶墨" => Self {
                id: "tea_ink".into(),
                name_zh: "茶墨".into(),
                granulation: 0.14,
                diffusivity: 0.66,
                default_rgb: [36, 30, 24],
                is_opaque_mineral: false,
                settling: 0.30,
                staining: 0.66,
            },
            // ── 植物透明色 ──
            "hua_qing" | "indigo" | "花青" => Self {
                id: "hua_qing".into(),
                name_zh: "花青".into(),
                granulation: 0.05,
                diffusivity: 0.85,
                default_rgb: [22, 64, 114],
                is_opaque_mineral: false,
                settling: 0.12,
                staining: 0.85,
            },
            "teng_huang" | "gamboge" | "藤黄" => Self {
                id: "teng_huang".into(),
                name_zh: "藤黄".into(),
                granulation: 0.05,
                diffusivity: 0.85,
                default_rgb: [228, 184, 48],
                is_opaque_mineral: false,
                settling: 0.10,
                staining: 0.78,
            },
            "yan_zhi" | "carmine" | "胭脂" => Self {
                id: "yan_zhi".into(),
                name_zh: "胭脂".into(),
                granulation: 0.06,
                diffusivity: 0.84,
                default_rgb: [158, 36, 56],
                is_opaque_mineral: false,
                settling: 0.12,
                staining: 0.84,
            },
            "shu_hong" | "曙红" => Self {
                id: "shu_hong".into(),
                name_zh: "曙红".into(),
                granulation: 0.07,
                diffusivity: 0.82,
                default_rgb: [198, 48, 62],
                is_opaque_mineral: false,
                settling: 0.14,
                staining: 0.82,
            },
            // ── 重矿物质色（按传统头/二/三青绿粗细颗粒分级，在宣纸凹谷显著沉淀结粒）──
            "shi_qing" | "azurite" | "石青" => Self {
                id: "shi_qing".into(),
                name_zh: "石青".into(),
                granulation: 0.78,
                diffusivity: 0.28,
                default_rgb: [42, 86, 152],
                is_opaque_mineral: true,
                settling: 0.88,
                staining: 0.18,
            },
            "tou_qing" | "头青" => Self {
                id: "tou_qing".into(),
                name_zh: "头青".into(),
                granulation: 0.88,
                diffusivity: 0.22,
                default_rgb: [28, 62, 134],
                is_opaque_mineral: true,
                settling: 0.94,
                staining: 0.15,
            },
            "er_qing" | "二青" => Self {
                id: "er_qing".into(),
                name_zh: "二青".into(),
                granulation: 0.76,
                diffusivity: 0.29,
                default_rgb: [46, 94, 162],
                is_opaque_mineral: true,
                settling: 0.86,
                staining: 0.19,
            },
            "san_qing" | "三青" => Self {
                id: "san_qing".into(),
                name_zh: "三青".into(),
                granulation: 0.60,
                diffusivity: 0.38,
                default_rgb: [88, 136, 190],
                is_opaque_mineral: true,
                settling: 0.72,
                staining: 0.24,
            },
            "shi_lv" | "malachite" | "石绿" => Self {
                id: "shi_lv".into(),
                name_zh: "石绿".into(),
                granulation: 0.78,
                diffusivity: 0.28,
                default_rgb: [64, 138, 96],
                is_opaque_mineral: true,
                settling: 0.88,
                staining: 0.18,
            },
            "tou_lv" | "头绿" => Self {
                id: "tou_lv".into(),
                name_zh: "头绿".into(),
                granulation: 0.88,
                diffusivity: 0.22,
                default_rgb: [42, 114, 74],
                is_opaque_mineral: true,
                settling: 0.94,
                staining: 0.15,
            },
            "er_lv" | "二绿" => Self {
                id: "er_lv".into(),
                name_zh: "二绿".into(),
                granulation: 0.76,
                diffusivity: 0.29,
                default_rgb: [68, 144, 102],
                is_opaque_mineral: true,
                settling: 0.86,
                staining: 0.19,
            },
            "san_lv" | "三绿" => Self {
                id: "san_lv".into(),
                name_zh: "三绿".into(),
                granulation: 0.60,
                diffusivity: 0.38,
                default_rgb: [108, 174, 132],
                is_opaque_mineral: true,
                settling: 0.72,
                staining: 0.24,
            },
            "zhu_sha" | "cinnabar" | "vermilion" | "朱砂" => Self {
                id: "zhu_sha".into(),
                name_zh: "朱砂".into(),
                granulation: 0.76,
                diffusivity: 0.29,
                default_rgb: [196, 52, 34],
                is_opaque_mineral: true,
                settling: 0.86,
                staining: 0.22,
            },
            "zhu_biao" | "朱磦" => Self {
                id: "zhu_biao".into(),
                name_zh: "朱磦".into(),
                granulation: 0.52,
                diffusivity: 0.44,
                default_rgb: [214, 82, 46],
                is_opaque_mineral: true,
                settling: 0.62,
                staining: 0.30,
            },
            "zhe_mo" | "dai_zhe" | "赭墨" | "黛赭" => Self {
                id: "zhe_mo".into(),
                name_zh: "赭墨".into(),
                granulation: 0.34,
                diffusivity: 0.54,
                default_rgb: [72, 46, 34],
                is_opaque_mineral: false,
                settling: 0.48,
                staining: 0.56,
            },
            "hua_qing_mo" | "花青墨" => Self {
                id: "hua_qing_mo".into(),
                name_zh: "花青墨".into(),
                granulation: 0.14,
                diffusivity: 0.72,
                default_rgb: [20, 36, 54],
                is_opaque_mineral: false,
                settling: 0.24,
                staining: 0.74,
            },
            "zhe_shi" | "ochre" | "burnt_sienna" | "赭石" => Self {
                id: "zhe_shi".into(),
                name_zh: "赭石".into(),
                granulation: 0.72,
                diffusivity: 0.34,
                default_rgb: [162, 78, 38],
                is_opaque_mineral: false,
                settling: 0.78,
                staining: 0.32,
            },
            // ── 蛤粉 / 撞粉白 ──
            "hu_fen" | "zhuang_fen" | "shell_white" | "titanium_white" | "胡粉" | "蛤粉"
            | "撞粉白" => Self {
                id: "hu_fen".into(),
                name_zh: "蛤粉".into(),
                granulation: 0.65,
                diffusivity: 0.35,
                default_rgb: [242, 239, 232],
                is_opaque_mineral: true,
                settling: 0.72,
                staining: 0.15,
            },
            _ => Self {
                id: "pine_soot".into(),
                name_zh: "松烟墨".into(),
                granulation: 0.18,
                diffusivity: 0.62,
                default_rgb: [18, 18, 20],
                is_opaque_mineral: false,
                settling: 0.36,
                staining: 0.62,
            },
        }
    }

    /// 返回完整的内置国画颜料物理目录（供工具文档与检索使用）。
    pub fn catalog() -> Vec<Self> {
        [
            "pine_soot",
            "oil_soot",
            "tea_ink",
            "hua_qing",
            "teng_huang",
            "yan_zhi",
            "shu_hong",
            "shi_qing",
            "shi_lv",
            "zhu_sha",
            "zhe_shi",
            "hu_fen",
        ]
        .iter()
        .map(|id| Self::resolve(id))
        .collect()
    }
}

/// 单个 64×64 胶矾阻流掩码瓦片（`0` = 无矾自由渗流，`255` = 全熟矾水 100% 阻流留白）。
#[derive(Clone, Debug)]
pub struct AlumTile {
    pub mask: [u8; TILE_PIXELS],
    pub max_val: u8,
}

impl Default for AlumTile {
    fn default() -> Self {
        Self {
            mask: [0u8; TILE_PIXELS],
            max_val: 0,
        }
    }
}

impl AlumTile {
    #[inline]
    pub fn get(&self, idx: usize) -> f32 {
        self.mask[idx] as f32 * (1.0 / 255.0)
    }

    #[inline]
    pub fn max_write(&mut self, idx: usize, v: u8) {
        if v > self.mask[idx] {
            self.mask[idx] = v;
            if v > self.max_val {
                self.max_val = v;
            }
        }
    }
}

/// 在稀疏胶矾网格中按折线笔触涂布胶矾防渗掩码，返回受影响的像素包围盒。
pub fn stamp_alum_stroke(
    alum_tiles: &mut SparseTileGrid<AlumTile>,
    points: &[(f32, f32)],
    radius_px: f32,
    strength: f32,
    canvas_w: u32,
    canvas_h: u32,
) -> PixelRect {
    if points.is_empty() || radius_px <= 0.0 || strength <= 0.0 {
        return PixelRect::empty();
    }
    let s_u8 = (strength.clamp(0.0, 1.0) * 255.0).round() as u8;
    if s_u8 == 0 {
        return PixelRect::empty();
    }
    let r = radius_px.max(0.5);
    let r_ceil = libm::ceilf(r + 1.0) as i32;
    let mut dirty = PixelRect::empty();
    let cw = canvas_w as i32;
    let ch = canvas_h as i32;

    let mut stamp_disc = |cx: f32, cy: f32| {
        let x0 = (libm::floorf(cx) as i32 - r_ceil).max(0);
        let y0 = (libm::floorf(cy) as i32 - r_ceil).max(0);
        let x1 = (libm::ceilf(cx) as i32 + r_ceil).min(cw);
        let y1 = (libm::ceilf(cy) as i32 + r_ceil).min(ch);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        dirty = dirty.union(PixelRect { x0, y0, x1, y1 });
        // 胶矾边界引入微弱宣纸纤维扰动，避免形成僵硬的几何圆规边缘
        let fiber_jitter_amp = (r * 0.12).clamp(0.35, 1.15);
        let r_inner = (r - 0.75).max(0.0);
        let r_outer = r + 0.75;
        let inv_aa = 1.0 / (r_outer - r_inner).max(1e-4);
        let r_bound = r_outer + fiber_jitter_amp;
        let r_outer_sq = r_bound * r_bound;

        let tx0 = x0.div_euclid(TILE_SIZE as i32);
        let tx1 = (x1 - 1).div_euclid(TILE_SIZE as i32);
        let ty0 = y0.div_euclid(TILE_SIZE as i32);
        let ty1 = (y1 - 1).div_euclid(TILE_SIZE as i32);

        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                let coord = TileCoord::new(tx, ty);
                let (ox, oy) = coord.origin_px();
                let lx0 = (x0 - ox).max(0) as usize;
                let ly0 = (y0 - oy).max(0) as usize;
                let lx1 = (x1 - ox).min(TILE_SIZE as i32) as usize;
                let ly1 = (y1 - oy).min(TILE_SIZE as i32) as usize;
                let tile = alum_tiles.get_or_insert_with(coord, AlumTile::default);
                for ly in ly0..ly1 {
                    let py = (oy + ly as i32) as f32 + 0.5 - cy;
                    let py_sq = py * py;
                    if py_sq > r_outer_sq {
                        continue;
                    }
                    let row_off = ly * TILE_SIZE;
                    for lx in lx0..lx1 {
                        let px = (ox + lx as i32) as f32 + 0.5 - cx;
                        let d_sq = px * px + py_sq;
                        if d_sq > r_outer_sq {
                            continue;
                        }
                        let d = d_sq.sqrt();
                        let cov = if d <= (r_inner - fiber_jitter_amp).max(0.0) {
                            1.0
                        } else {
                            let gx = ox + lx as i32;
                            let gy = oy + ly as i32;
                            let jitter =
                                (alum_fiber_noise(gx, gy) - 0.5) * 2.0 * fiber_jitter_amp;
                            let eff_d = d + jitter;
                            if eff_d <= r_inner {
                                1.0
                            } else {
                                (1.0 - (eff_d - r_inner) * inv_aa).clamp(0.0, 1.0)
                            }
                        };
                        let v = (cov * f32::from(s_u8)).round() as u8;
                        tile.max_write(row_off + lx, v);
                    }
                }
            }
        }
    };

    if points.len() == 1 {
        stamp_disc(points[0].0, points[0].1);
        return dirty;
    }

    // 毛笔涂布胶矾留白时，在中等弯折顶点引入温和二次弧过渡，避免折线硬角
    let smoothed_owned: Vec<(f32, f32)>;
    let eff_points: &[(f32, f32)] = if points.len() >= 3 {
        let mut pts = Vec::with_capacity(points.len() * 3);
        pts.push(points[0]);
        for i in 1..(points.len() - 1) {
            let prev = points[i - 1];
            let cur = points[i];
            let next = points[i + 1];
            let v1x = cur.0 - prev.0;
            let v1y = cur.1 - prev.1;
            let v2x = next.0 - cur.0;
            let v2y = next.1 - cur.1;
            let l1 = (v1x * v1x + v1y * v1y).sqrt();
            let l2 = (v2x * v2x + v2y * v2y).sqrt();
            if l1 >= 4.0 && l2 >= 4.0 {
                let dot = (v1x * v2x + v1y * v2y) / (l1 * l2);
                if dot > -0.25 && dot < 0.96 {
                    let f = (l1.min(l2) * 0.22).min(r * 2.5);
                    let p_in = (cur.0 - v1x * (f / l1), cur.1 - v1y * (f / l1));
                    let p_out = (cur.0 + v2x * (f / l2), cur.1 + v2y * (f / l2));
                    let p_mid = (
                        0.25 * p_in.0 + 0.50 * cur.0 + 0.25 * p_out.0,
                        0.25 * p_in.1 + 0.50 * cur.1 + 0.25 * p_out.1,
                    );
                    pts.push(p_in);
                    pts.push(p_mid);
                    pts.push(p_out);
                    continue;
                }
            }
            pts.push(cur);
        }
        pts.push(*points.last().unwrap());
        smoothed_owned = pts;
        &smoothed_owned
    } else {
        points
    };

    let step = (r * 0.35).max(1.0);
    for seg in eff_points.windows(2) {
        let (x0, y0) = seg[0];
        let (x1, y1) = seg[1];
        let dx = x1 - x0;
        let dy = y1 - y0;
        let len = (dx * dx + dy * dy).sqrt();
        let n = (libm::ceilf(len / step) as usize).max(1);
        for i in 0..=n {
            let t = i as f32 / n as f32;
            stamp_disc(x0 + dx * t, y0 + dy * t);
        }
    }
    dirty
}

/// 在稀疏胶矾网格中按轴对齐矩形涂布胶矾防渗掩码。
pub fn stamp_alum_rect(
    alum_tiles: &mut SparseTileGrid<AlumTile>,
    rect: PixelRect,
    strength: f32,
    canvas_w: u32,
    canvas_h: u32,
) -> PixelRect {
    let r = rect.clamp_to_canvas(canvas_w, canvas_h);
    if r.is_empty() || strength <= 0.0 {
        return PixelRect::empty();
    }
    let s_u8 = (strength.clamp(0.0, 1.0) * 255.0).round() as u8;
    if s_u8 == 0 {
        return PixelRect::empty();
    }
    let tx0 = r.x0.div_euclid(TILE_SIZE as i32);
    let tx1 = (r.x1 - 1).div_euclid(TILE_SIZE as i32);
    let ty0 = r.y0.div_euclid(TILE_SIZE as i32);
    let ty1 = (r.y1 - 1).div_euclid(TILE_SIZE as i32);
    for ty in ty0..=ty1 {
        for tx in tx0..=tx1 {
            let coord = TileCoord::new(tx, ty);
            let (ox, oy) = coord.origin_px();
            let lx0 = (r.x0 - ox).max(0) as usize;
            let ly0 = (r.y0 - oy).max(0) as usize;
            let lx1 = (r.x1 - ox).min(TILE_SIZE as i32) as usize;
            let ly1 = (r.y1 - oy).min(TILE_SIZE as i32) as usize;
            let tile = alum_tiles.get_or_insert_with(coord, AlumTile::default);
            for ly in ly0..ly1 {
                let row_off = ly * TILE_SIZE;
                for lx in lx0..lx1 {
                    tile.max_write(row_off + lx, s_u8);
                }
            }
        }
    }
    r
}

#[inline]
fn alum_fiber_noise(gx: i32, gy: i32) -> f32 {
    let sx = gx as f32 * 0.31;
    let sy = gy as f32 * 0.31;
    let ix = libm::floorf(sx) as i32;
    let iy = libm::floorf(sy) as i32;
    let fx = sx - ix as f32;
    let fy = sy - iy as f32;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);
    let h = |x: i32, y: i32| -> f32 {
        let mut v = (x as u32).wrapping_mul(0x9E37_79B9)
            ^ (y as u32).wrapping_mul(0x85EB_CA6B)
            ^ 0xA10E_5EED;
        v ^= v >> 15;
        v = v.wrapping_mul(0x2C1B_3C6D);
        v ^= v >> 12;
        (v & 0xFFFF) as f32 * (1.0 / 65535.0)
    };
    let n00 = h(ix, iy);
    let n10 = h(ix + 1, iy);
    let n01 = h(ix, iy + 1);
    let n11 = h(ix + 1, iy + 1);
    let nx0 = n00 + (n10 - n00) * ux;
    let nx1 = n01 + (n11 - n01) * ux;
    nx0 + (nx1 - nx0) * uy
}
