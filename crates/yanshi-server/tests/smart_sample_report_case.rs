mod common;
use common::registry;
use serde_json::{json, Value};
use yanshi_server::{DocumentSettings, NewDocument, ToolContext, Workspace};

struct Cleanup(std::path::PathBuf);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn fresh_workspace(root: &std::path::Path, doc_w: u32, doc_h: u32) -> Workspace {
    let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let mut workspace = Workspace::with_file_store(root.to_path_buf(), DocumentSettings::default())
        .expect("临时工作区应当能建")
        .with_assets_dir(Some(assets));
    workspace
        .create_document(
            NewDocument::new("doc_ss6", doc_w, doc_h),
            "human:1",
            "session:test",
        )
        .unwrap();
    workspace
}

fn call(workspace: &mut Workspace, tool: &str, args: Value) -> Value {
    let mut ctx = ToolContext::new(workspace, "doc_ss6", "human:1", "session:test")
        .with_owner(true)
        .with_wait_for_render(false, 0);
    registry().call(&mut ctx, tool, &args)
}

fn reference_rgba(w: u32, h: u32) -> Vec<u8> {
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    let (bw, bh) = (w as f64, h as f64);
    let min_dim = bw.min(bh);
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f64, y as f64);
            let d_band = (fy - 0.55 * fx - 0.25 * bh).abs() / (1.0f64 + 0.55f64 * 0.55).sqrt();
            let d_circle = ((fx - 0.5 * bw).powi(2) + (fy - 0.35 * bh).powi(2)).sqrt();
            let dark = d_band < 0.08 * min_dim || d_circle < 0.13 * min_dim;
            let (r, g, b) = if dark {
                (52u8, 38, 26)
            } else {
                (205, 178, 138)
            };
            let i = ((y * w + x) * 4) as usize;
            rgba[i] = r;
            rgba[i + 1] = g;
            rgba[i + 2] = b;
            rgba[i + 3] = 255;
        }
    }
    rgba
}

fn reference_png(w: u32, h: u32) -> Vec<u8> {
    let rgba = reference_rgba(w, h);
    yanshi_render::png::encode_png(w, h, &rgba).expect("合成参考图应当能编码")
}

fn run_report_case(workspace: &mut Workspace, ref_path: &str, doc_w: u32, doc_h: u32) -> u64 {
    let response = call(
        workspace,
        "smart_sample",
        json!({
            "layer_id": "layer_default",
            "ref": ref_path,
            "shape": {"type": "rect", "x": 0, "y": 0, "w": doc_w, "h": doc_h},
            "samples": 16,
            "density": 0.55,
            "size": 26,
            "brush": "oil-01-paint",
            "texture_type": "canvas",
        }),
    );
    response
        .get("strokes")
        .and_then(Value::as_u64)
        .unwrap_or_else(|| panic!("smart_sample 应当回 strokes 数：{response}"))
}

fn export_rgba(workspace: &mut Workspace, path_str: &str) -> (u32, u32, Vec<u8>) {
    let response = call(workspace, "export_png", json!({"path": path_str}));
    assert_eq!(
        response.get("ok"),
        Some(&json!(true)),
        "export_png 应当成功：{response}"
    );
    let bytes = std::fs::read(path_str).expect("export_png 应当落盘");
    yanshi_render::png::decode_png(&bytes).expect("导出图应当是能解码的 PNG")
}

fn downsampled_luma(rgba: &[u8], w: u32, h: u32) -> (usize, usize, Vec<f64>) {
    let (sw, sh) = ((w / 4) as usize, (h / 4) as usize);
    let mut lum = vec![0f64; sw * sh];
    for by in 0..sh {
        for bx in 0..sw {
            let mut sum = 0f64;
            let mut n = 0f64;
            for dy in 0..4 {
                for dx in 0..4 {
                    let (x, y) = (bx * 4 + dx, by * 4 + dy);
                    if x < w as usize && y < h as usize {
                        let i = (y * w as usize + x) * 4;
                        sum += 0.299 * rgba[i] as f64
                            + 0.587 * rgba[i + 1] as f64
                            + 0.114 * rgba[i + 2] as f64;
                        n += 1.0;
                    }
                }
            }
            lum[by * sw + bx] = sum / n.max(1.0);
        }
    }
    (sw, sh, lum)
}

fn stripe_metrics(lum: &[f64], sw: usize, sh: usize) -> (usize, f64) {
    let mut strong = 0usize;
    let mut horizontal = 0usize;
    for y in 1..sh - 1 {
        for x in 1..sw - 1 {
            let gx =
                -lum[(y - 1) * sw + x - 1] - 2.0 * lum[y * sw + x - 1] - lum[(y + 1) * sw + x - 1]
                    + lum[(y - 1) * sw + x + 1]
                    + 2.0 * lum[y * sw + x + 1]
                    + lum[(y + 1) * sw + x + 1];
            let gy = -lum[(y - 1) * sw + x - 1]
                - 2.0 * lum[(y - 1) * sw + x]
                - lum[(y - 1) * sw + x + 1]
                + lum[(y + 1) * sw + x - 1]
                + 2.0 * lum[(y + 1) * sw + x]
                + lum[(y + 1) * sw + x + 1];
            let mag = (gx * gx + gy * gy).sqrt();
            if mag > 40.0 {
                strong += 1;
                if gx.abs() > 1.732 * gy.abs() {
                    horizontal += 1;
                }
            }
        }
    }
    let frac = if strong > 0 {
        horizontal as f64 / strong as f64
    } else {
        1.0
    };
    (strong, frac)
}

fn luma_correlation(a: &[f64], b: &[f64]) -> f64 {
    assert_eq!(a.len(), b.len());
    let n = a.len() as f64;
    let (ma, mb) = (a.iter().sum::<f64>() / n, b.iter().sum::<f64>() / n);
    let (mut num, mut da, mut db) = (0.0, 0.0, 0.0);
    for i in 0..a.len() {
        let (x, y) = (a[i] - ma, b[i] - mb);
        num += x * y;
        da += x * x;
        db += y * y;
    }
    if da <= 0.0 || db <= 0.0 {
        return 0.0;
    }
    num / (da * db).sqrt()
}

#[test]
fn smart_sample_report_case_no_vertical_stripes() {
    let base =
        std::env::temp_dir().join(format!("yanshi-smartsample-report6-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root_full = base.join("full");
    let root_small = base.join("small");
    std::fs::create_dir_all(&root_full).expect("创建 full 工作区目录");
    std::fs::create_dir_all(&root_small).expect("创建 small 工作区目录");
    let _cleanup_base = common::DirCleanup(base.clone());
    let ref_full = root_full.join("full-ref.png");
    let ref_small = root_small.join("small-ref.png");
    let export_full = std::env::temp_dir().join("yanshi-smartsample-report6-full-export.png");
    let _cleanup_export_full = Cleanup(export_full.clone());
    std::fs::write(&ref_full, reference_png(1620, 1920)).expect("参考图应当能落盘");
    std::fs::write(&ref_small, reference_png(810, 960)).expect("参考图应当能落盘");

    let mut ws_full = fresh_workspace(&root_full, 1620, 1920);
    let strokes_full = run_report_case(&mut ws_full, &ref_full.display().to_string(), 1620, 1920);

    let mut ws_small = fresh_workspace(&root_small, 810, 960);
    let strokes_small = run_report_case(&mut ws_small, &ref_small.display().to_string(), 810, 960);

    let (w, h, rgba) = export_rgba(&mut ws_full, &export_full.display().to_string());
    assert_eq!((w, h), (1620, 1920), "导出尺寸应当与文档一致");
    let (sw, sh, lum) = downsampled_luma(&rgba, w, h);
    let (strong, hfrac) = stripe_metrics(&lum, sw, sh);
    let ref_rgba = reference_rgba(1620, 1920);
    let (_, _, ref_lum) = downsampled_luma(&ref_rgba, 1620, 1920);
    let corr = luma_correlation(&lum, &ref_lum);
    assert!(
        strokes_full > 400,
        "报告参数下总笔数应远大于旧 149，实测 {strokes_full}"
    );
    assert!(
        strokes_full > 2 * strokes_small,
        "笔数应随面积成比例：全幅 {strokes_full} vs 半幅 {strokes_small}"
    );
    assert!(
        strong > 500,
        "全幅导出图应有足够强梯度像素（结构边缘），实测 {strong}"
    );
    assert!(
        hfrac < 0.6,
        "全幅导出图不得是规则竖条纹：水平梯度占比 {hfrac:.3}（竖条纹近 1.0）"
    );
    assert!(
        corr > 0.4,
        "全幅导出图结构应与参考图可见地对应，亮度相关 {corr:.3}"
    );
}
