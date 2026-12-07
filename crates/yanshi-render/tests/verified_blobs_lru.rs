//
//
//
use yanshi_render::backend_note::{blob_verified, mark_blob_verified, verified_blobs_len};

#[test]
fn verified_blobs_respects_the_cap_and_evicts_lru() {
    std::env::set_var("YANSHI_VERIFIED_BLOBS_MAX", "2");

    for name in ["a", "b", "c", "d", "e"] {
        mark_blob_verified(name);
    }
    let len = verified_blobs_len();
    println!("  ★ 上限 2 下插入 5 个 ⇒ 当前长度 {len}");
    assert!(len <= 2, "上限为 2 时长度不应超过 2（实际 {len}）");

    let d_ok = blob_verified("d");
    let e_ok = blob_verified("e");
    let a_ok = blob_verified("a");
    println!("  ★ LRU 检查：d={d_ok} e={e_ok} a={a_ok}（期望 d、e 真；a 假）");
    assert!(d_ok && e_ok, "最近插入的两个必须仍在（d={d_ok} e={e_ok}）");
    assert!(!a_ok, "最早插入的 a 应已被淘汰（实际 a={a_ok}）");

    assert!(blob_verified("d"), "d 触碰前应在表内");
    mark_blob_verified("f"); // **∴ 触发一次淘汰 ✓
    let d_after = blob_verified("d");
    let e_after = blob_verified("e");
    println!("  ★ 触碰 d 后插入 f：d={d_after} e={e_after}（期望 d 真；e 假 = 真 LRU）");
    assert!(d_after, "被触碰过的 d 不应被淘汰（实际 d={d_after}）");
    assert!(!e_after, "未被触碰的 e 应被淘汰（实际 e={e_after}）");
}
