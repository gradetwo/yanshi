//! **★ `--watch`：跟随 `atoms.jsonl` 的尾部（2026-10-15 ✓）★**

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::atom::Atom;
use crate::error::Result;
use crate::fold;
use crate::ids::Seq;
use crate::state::DocumentState;

/// **★ 单次 `poll` 最多读多少字节（2026-10-15 加 ✓）★**
pub const MAX_POLL_BYTES: usize = 4 * 1024 * 1024;

/// **★ 尾部跟随器（可替换 ✓）★**
#[derive(Debug, Clone)]
pub struct TailFollower {
    path: PathBuf,
    /// 已经消费到的**字节**位置 ✓（一定落在某个 `\n` 之后 ✓）。
    offset: u64,
    /// 已经应用过的**最大 `seq`** ✓（幂等门控 ✓）。
    last_seq: Seq,
    /// 解析不了的行数 ✓（**不致命** ✓，但要能被看见 ✓）。
    pub skipped_lines: u64,
}

/// 一次轮询的结果 ✓。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Polled {
    /// 新收到的原子 ✓（已按文件顺序 ✓，且 `seq` 严格递增 ✓）。
    pub atoms: Vec<Atom>,
    /// 跳过的坏行数 ✓（本次 ✓）。
    pub skipped: u64,
}

impl TailFollower {
    /// 从**头**开始跟 ✓（第一次轮询会把已有原子全收进来 ✓ ⇒
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            offset: 0,
            last_seq: 0,
            skipped_lines: 0,
        }
    }

    /// 从**已知的 `seq` 之后**开始跟 ✓（两个进程启动时最常用 ✓：
    pub fn new_after(path: impl Into<PathBuf>, last_seq: Seq) -> Self {
        Self {
            path: path.into(),
            offset: 0,
            last_seq,
            skipped_lines: 0,
        }
    }

    /// 文件路径 ✓。
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 已经应用到的最大 `seq` ✓。
    pub fn last_seq(&self) -> Seq {
        self.last_seq
    }

    /// **把新原子直接套进文档状态** ✓（走 `fold::apply` ✓ —— 与"从头加载"**同一条**实现 ✓）。
    pub fn apply_new(&mut self, state: &mut DocumentState) -> Result<usize> {
        let polled = self.poll()?;
        let mut applied = 0usize;
        for atom in &polled.atoms {
            fold::apply(state, atom)?;
            applied += 1;
        }
        Ok(applied)
    }

    /// **轮询一次** ✓：文件尾巴长了就解析新行 ✓，没长就返回空 ✓。
    pub fn poll(&mut self) -> Result<Polled> {
        let mut out = Polled::default();
        let Ok(mut file) = File::open(&self.path) else {
            return Ok(out);
        };
        let len = file.metadata().map(|m| m.len()).unwrap_or(0);
        if len < self.offset {
            self.offset = 0;
        }
        if len == self.offset {
            return Ok(out);
        }
        if file.seek(SeekFrom::Start(self.offset)).is_err() {
            self.offset = 0;
            return Ok(out);
        }
        let mut buf = vec![0u8; MAX_POLL_BYTES];
        let read = match file.read(&mut buf) {
            Ok(read) => read,
            Err(_) => return Ok(out),
        };
        if read == 0 {
            return Ok(out);
        }
        buf.truncate(read);
        let complete: &[u8] = match buf.iter().rposition(|b| *b == b'\n') {
            Some(last_nl) => &buf[..=last_nl],
            None => {
                if read < MAX_POLL_BYTES {
                    return Ok(out);
                }
                self.offset += read as u64;
                self.skipped_lines += 1;
                out.skipped += 1;
                eprintln!(
                    "yanshi-core::watch: skipped oversized atom line (> {} bytes) at offset {}",
                    MAX_POLL_BYTES, self.offset
                );
                return Ok(out);
            }
        };
        for raw in complete.split(|b| *b == b'\n') {
            if raw.iter().all(|b| b.is_ascii_whitespace()) {
                continue;
            }
            let line = String::from_utf8_lossy(raw);
            match serde_json::from_str::<Atom>(&line) {
                Ok(atom) => {
                    if atom.seq > self.last_seq {
                        self.last_seq = atom.seq;
                        out.atoms.push(atom);
                    }
                }
                Err(_) => {
                    out.skipped += 1;
                }
            }
        }
        self.skipped_lines += out.skipped;
        self.offset += complete.len() as u64;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn atom_line(seq: Seq, id: &str) -> String {
        format!(
            r#"{{"id":"{id}","seq":{seq},"kind":"create_document","actor":"human:web","session":"s","timestamp":1,"schema_version":1,"payload":{{"background":{{"a":255,"b":255,"g":255,"r":255}},"color_space":"srgb","doc_id":"d","height":10,"width":10}}}}"#
        )
    }

    /// ① 追加一行 ⇒ 下次 `poll` 收到它 ✓（这正是"另一个进程落了笔" ✓）。
    #[test]
    fn appended_line_is_picked_up() {
        let dir = std::env::temp_dir().join(format!("yanshi-watch-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("atoms.jsonl");
        let _ = std::fs::remove_file(&path);
        std::fs::write(&path, format!("{}\n", atom_line(1, "a1"))).unwrap();
        let mut f = TailFollower::new(&path);
        let first = f.poll().unwrap();
        assert_eq!(first.atoms.len(), 1, "第一行应当被收到");
        assert_eq!(f.last_seq(), 1);
        assert!(f.poll().unwrap().atoms.is_empty(), "没有新行时不该重复收");
        let mut fh = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        writeln!(fh, "{}", atom_line(2, "a2")).unwrap();
        drop(fh);
        let second = f.poll().unwrap();
        assert_eq!(second.atoms.len(), 1, "追加的那行应当被收到");
        assert_eq!(second.atoms[0].seq, 2);
        let _ = std::fs::remove_file(&path);
    }

    /// ② **半行不消费** ✓ —— 对方正写到一半时，绝不能当成完整原子 ✗。
    #[test]
    fn half_written_line_is_not_consumed() {
        let dir = std::env::temp_dir().join(format!("yanshi-watch-half-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("atoms.jsonl");
        let _ = std::fs::remove_file(&path);
        let full = atom_line(1, "a1");
        let half = &full[..full.len() / 2];
        std::fs::write(&path, half).unwrap(); // 没有换行 ⇒ 半行
        let mut f = TailFollower::new(&path);
        assert!(f.poll().unwrap().atoms.is_empty(), "半行不该被消费");
        std::fs::write(&path, format!("{full}\n")).unwrap();
        let done = f.poll().unwrap();
        assert_eq!(done.atoms.len(), 1, "写完之后应当收到");
    }

    /// ③ **`seq` 门控** ✓：启动时已经加载到 5 ⇒ 只关心 6 以后 ✓（不重复套用自己的写入 ✓）。
    #[test]
    fn seq_gate_skips_what_we_already_have() {
        let dir = std::env::temp_dir().join(format!("yanshi-watch-seq-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("atoms.jsonl");
        let _ = std::fs::remove_file(&path);
        std::fs::write(
            &path,
            format!("{}\n{}\n", atom_line(1, "a1"), atom_line(2, "a2")),
        )
        .unwrap();
        let mut f = TailFollower::new_after(&path, 2);
        assert!(f.poll().unwrap().atoms.is_empty(), "seq ≤ 2 的都不该再收");
        let mut fh = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        writeln!(fh, "{}", atom_line(3, "a3")).unwrap();
        drop(fh);
        assert_eq!(f.poll().unwrap().atoms.len(), 1, "seq 3 应当收到");
    }

    /// ④ **文件变短 ⇒ 重新从头跟** ✓（截断／换文件 ✓），且坏行只计数不致命 ✓。
    #[test]
    fn truncation_restarts_and_bad_lines_are_counted() {
        let dir = std::env::temp_dir().join(format!("yanshi-watch-trunc-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("atoms.jsonl");
        let _ = std::fs::remove_file(&path);
        std::fs::write(
            &path,
            format!("{}\n{}\n", atom_line(1, "a1"), atom_line(2, "a2")),
        )
        .unwrap();
        let mut f = TailFollower::new(&path);
        assert_eq!(f.poll().unwrap().atoms.len(), 2);
        std::fs::write(&path, format!("not json\n{}\n", atom_line(7, "a7"))).unwrap();
        let again = f.poll().unwrap();
        assert_eq!(again.atoms.len(), 1, "重写之后应当重新收到 seq 7");
        assert_eq!(again.atoms[0].seq, 7);
        assert_eq!(again.skipped, 1, "坏行应当被计数");
        assert_eq!(f.skipped_lines, 1);
        let _ = std::fs::remove_file(&path);
    }

    /// **★ ⑥ 超过单次上限的一大段 ⇒ 要**跨多次 poll**吃完（2026-10-15 ✓）★**
    #[test]
    fn a_gap_larger_than_the_cap_is_consumed_across_polls() {
        let dir = std::env::temp_dir().join(format!("yanshi-watch-cap-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("atoms.jsonl");
        let _ = std::fs::remove_file(&path);
        let line = atom_line(1, "a1");
        let per_line = line.len() + 1;
        let target = MAX_POLL_BYTES + MAX_POLL_BYTES / 2;
        let count = target / per_line + 1;
        let mut text = String::new();
        for seq in 1..=count {
            text.push_str(&atom_line(seq as Seq, &format!("a{seq}")));
            text.push('\n');
        }
        std::fs::write(&path, &text).unwrap();
        let mut f = TailFollower::new(&path);
        let first = f.poll().unwrap();
        assert!(!first.atoms.is_empty(), "第一次应当吃到东西 ✓");
        assert!(
            (first.atoms.len() as u64) < count as u64,
            "**一次 poll 不许把整段吃完** ✗（实测吃了 {} / {} 条）",
            first.atoms.len(),
            count
        );
        let mut total = first.atoms.len();
        for _ in 0..64 {
            let more = f.poll().unwrap();
            if more.atoms.is_empty() && f.last_seq() as usize >= count {
                break;
            }
            total += more.atoms.len();
        }
        assert_eq!(total, count, "多次 poll 之后应当把整段吃完 ✓");
        assert_eq!(f.last_seq(), count as Seq);
        let _ = std::fs::remove_file(&path);
    }

    /// **★ ⑦ 整块都没有换行的病态输入 ⇒ 跳过 ＋ 计数 ＋ **必须前进**（不许卡死 ✓）★**
    #[test]
    fn a_full_block_without_any_newline_is_skipped_and_does_not_wedge() {
        let dir = std::env::temp_dir().join(format!("yanshi-watch-nowedge-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("atoms.jsonl");
        let _ = std::fs::remove_file(&path);
        std::fs::write(&path, "x".repeat(MAX_POLL_BYTES)).unwrap();
        let mut f = TailFollower::new(&path);
        let first = f.poll().unwrap();
        assert_eq!(first.skipped, 1, "读满上限又无换行 ⇒ 应当计一次跳过 ✓");
        assert!(f.last_seq() == 0, "没有合法原子 ✓");
        let mut fh = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        writeln!(fh, "{}", atom_line(9, "a9")).unwrap();
        drop(fh);
        let next = f.poll().unwrap();
        assert_eq!(next.atoms.len(), 1, "病态块之后的内容应当仍能被读到 ✓");
        assert_eq!(next.atoms[0].seq, 9);
        let _ = std::fs::remove_file(&path);
    }

    /// ⑤ **文件还不存在** ⇒ **不是错误** ✓（新文档 ✓）。
    #[test]
    fn missing_file_is_not_an_error() {
        let path = std::env::temp_dir().join("yanshi-watch-does-not-exist.jsonl");
        let _ = std::fs::remove_file(&path);
        let mut f = TailFollower::new(&path);
        assert!(f.poll().unwrap().atoms.is_empty());
    }
}
