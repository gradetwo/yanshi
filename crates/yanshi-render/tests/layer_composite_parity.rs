//
//
use yanshi_render::blend::BlendMode;
use yanshi_render::buffer::Buffer;

fn fill(buf: &mut Buffer, seed: u32) {
    let mut st = seed | 1;
    for px in buf.pixels_mut().chunks_exact_mut(4) {
        st = st.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let a = ((st >> 9) & 0xff) as f32 / 255.0;
        let b = ((st >> 17) & 0xff) as f32 / 255.0;
        px.copy_from_slice(&[a * b, a * (1.0 - b), a * 0.5, a]);
    }
}

#[test]
fn fused_layer_composite_is_bit_exact_against_three_steps() {
    let (w, h) = (96u32, 64u32);
    let mut failures = Vec::new();
    let modes = [
        BlendMode::Normal,
        BlendMode::Multiply,
        BlendMode::Screen,
        BlendMode::Overlay,
        BlendMode::Darken,
        BlendMode::Lighten,
        BlendMode::Add,
        BlendMode::Subtract,
        BlendMode::Difference,
        BlendMode::ColorDodge,
    ];
    for (mi, mode) in modes.into_iter().enumerate() {
        for &opacity in &[1.0f32, 0.5, 0.25, 0.0] {
            for &clip_on in &[false, true] {
                let mut layer = Buffer::new(0, 0, w, h);
                fill(&mut layer, 0x1234_5678 ^ (mi as u32) ^ opacity.to_bits());
                let mut acc = Buffer::new(0, 0, w, h);
                fill(&mut acc, 0x9e37_79b9);
                let mut mask = Buffer::new(0, 0, w, h);
                fill(&mut mask, 0x0bad_f00d);
                let clip = clip_on.then_some(&mask);
                let mut a = acc.clone();
                let mut layer_a = layer.clone();
                if let Some(m) = clip {
                    layer_a.multiply_alpha_by(m);
                }
                layer_a.multiply_alpha(opacity);
                a.composite(&layer_a, mode, 1.0);
                let mut b = acc.clone();
                let mut layer_b = layer.clone();
                if let Some(m) = clip {
                    layer_b.multiply_alpha_by(m);
                }
                b.composite_with_layer(&layer_b, mode, opacity);
                let pa = a.pixels_mut().to_vec();
                let pb = b.pixels_mut().to_vec();
                let mism = pa
                    .iter()
                    .zip(pb.iter())
                    .filter(|(x, y)| x.to_bits() != y.to_bits())
                    .count();
                if mism != 0 {
                    let first = pa
                        .iter()
                        .zip(pb.iter())
                        .position(|(x, y)| x.to_bits() != y.to_bits())
                        .unwrap_or(0);
                    failures.push(format!(
                        "mode={mode:?} opacity={opacity} clip={clip_on}：{mism} 个 f32 不同（首个 {first}）"
                    ));
                }
            }
        }
    }
    for f in &failures {
        println!("  ✗ {f}");
    }
    println!(
        "  共测 {} 组（10 mode × 4 opacity × 2 clip）｜失败 {} 组",
        modes.len() * 4 * 2,
        failures.len()
    );
    assert!(
        failures.is_empty(),
        "融合版必须与三步逐位一致（f32 位模式）"
    );
}
