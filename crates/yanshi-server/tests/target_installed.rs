//! **把 `scripts/target-installed-check.sh` 接进测试套** ✓（(B)③ 的收尾 ✓）。
use std::process::Command;

#[test]
fn the_installed_target_criterion_passes_in_this_checkout() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(std::path::Path::parent)
        .expect("仓库根应当存在");
    let script = root.join("scripts/target-installed-check.sh");
    assert!(script.is_file(), "判据脚本应当存在：{}", script.display());
    let output = Command::new("bash")
        .arg(&script)
        .current_dir(root)
        .output()
        .expect("应当能运行 bash");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "三态判据必须通过 ⇒ stdout:\n{stdout}\nstderr:\n{stderr}"
    );
    let ok_lines = stdout
        .lines()
        .filter(|line| line.trim_start().starts_with("ok "))
        .count();
    assert_eq!(ok_lines, 3, "应当有三条通过的断言 ⇒ 实际 output:\n{stdout}");
}
