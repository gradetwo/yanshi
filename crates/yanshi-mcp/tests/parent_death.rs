//! **P-20：父进程死后，子进程须在 5 秒内自行退出**（paint-fix 期 7）。
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn child_alive(pid: u32) -> bool {
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return false;
    };
    let state = stat
        .rsplit(')')
        .next()
        .and_then(|rest| rest.trim_start().chars().next());
    !matches!(state, None | Some('Z'))
}

fn kill_pid(pid: u32) {
    let _ = Command::new("kill").arg("-9").arg(pid.to_string()).output();
}

/// 测试结束时若子进程还活着就杀掉（只杀自己拉起的 ✓）。
struct KillOnDrop(u32);
impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if child_alive(self.0) {
            kill_pid(self.0);
        }
    }
}

/// **测试结束即删掉临时目录** ✓（第 813 轮；`/tmp` 是 1.9 GB 的 tmpfs ✓，
struct Cleanup(std::path::PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn child_exits_within_five_seconds_after_its_parent_dies() {
    let bin = env!("CARGO_BIN_EXE_yanshi-mcp");
    let root = std::env::temp_dir().join(format!("yanshi_p20_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let _cleanup = Cleanup(root.clone());
    let pid_file = root.join("child.pid");
    let mut parent: Child = Command::new("bash")
        .arg("-c")
        .arg(format!(
            "{bin} --root {} --doc doc_p20 < /dev/stdin & echo $! > {}; wait",
            root.display(),
            pid_file.display()
        ))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("拉起父进程");
    let parent_pid = parent.id();
    let parent_stdin = parent.stdin.take().expect("父进程 stdin");
    let deadline = Instant::now() + Duration::from_secs(10);
    let child_pid: u32 = loop {
        if let Ok(text) = std::fs::read_to_string(&pid_file) {
            if let Ok(pid) = text.trim().parse::<u32>() {
                break pid;
            }
        }
        if Instant::now() > deadline {
            kill_pid(parent_pid);
            let _ = parent.wait();
            panic!("子进程 pid 10 秒没落盘");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let _guard = KillOnDrop(child_pid);
    std::thread::sleep(Duration::from_secs(1));
    assert!(
        child_alive(child_pid),
        "父进程活着时子进程不得误退（子进程 {child_pid} 已不在）"
    );
    let killed_at = Instant::now();
    kill_pid(parent_pid);
    let _ = parent.wait();
    let exited_within = loop {
        if !child_alive(child_pid) {
            break Some(killed_at.elapsed());
        }
        if killed_at.elapsed() > Duration::from_secs(10) {
            break None;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    drop(parent_stdin);
    let elapsed = exited_within.expect("杀父进程 10 秒后子进程还在（看门线程没起作用）");
    assert!(
        elapsed < Duration::from_secs(5),
        "子进程应在 5 秒内随父进程退出，实测 {} ms",
        elapsed.as_millis()
    );
}
