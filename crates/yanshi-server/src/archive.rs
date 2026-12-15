//! **工程包：零依赖的 tar 写入** ✓（真实用户提的缺口 ✓："缺一键把 `atoms.jsonl`、`meta.json`

use yanshi_core::Result;

/// 一个待写入的文件 ✓（路径 + 内容 ✓）。
#[derive(Debug, Clone)]
pub struct TarEntry {
    /// 包内路径 ✓（用 `/` 分隔 ✓，不含前导 `/` ✓）。
    pub path: String,
    /// 文件内容 ✓。
    pub bytes: Vec<u8>,
}

fn write_octal(dst: &mut [u8], value: u64) {
    let digits_len = dst.len() - 1;
    let mut tmp = [0u8; 22];
    let mut n = value;
    let mut count = 0usize;
    if n == 0 {
        tmp[0] = b'0';
        count = 1;
    } else {
        while n > 0 {
            tmp[count] = b'0' + (n & 7) as u8;
            n >>= 3;
            count += 1;
        }
    }
    if count >= digits_len {
        for (i, slot) in dst[..digits_len].iter_mut().enumerate() {
            *slot = tmp[count - 1 - i];
        }
    } else {
        let pad = digits_len - count;
        dst[..pad].fill(b'0');
        for (i, slot) in dst[pad..digits_len].iter_mut().enumerate() {
            *slot = tmp[count - 1 - i];
        }
    }
    dst[digits_len] = 0;
}

/// **把若干文件打成一个 tar** ✓（纯内存 ✓，调用方自己落盘 ✓）。
pub fn write_tar(entries: &[TarEntry]) -> Vec<u8> {
    let total_len: usize = entries
        .iter()
        .map(|entry| 512 + entry.bytes.len().next_multiple_of(512))
        .sum::<usize>()
        + 1024;
    let mut out = Vec::with_capacity(total_len);
    for entry in entries {
        let mut header = [0u8; 512];
        let (prefix, name) = split_path(&entry.path);
        let name_bytes = name.as_bytes();
        let name_len = name_bytes.len().min(100);
        header[..name_len].copy_from_slice(&name_bytes[..name_len]);
        if let Some(prefix) = prefix {
            let prefix_bytes = prefix.as_bytes();
            let prefix_len = prefix_bytes.len().min(155);
            header[345..345 + prefix_len].copy_from_slice(&prefix_bytes[..prefix_len]);
        }
        header[100..108].copy_from_slice(b"0000644\0"); // mode
        header[108..116].copy_from_slice(b"0000000\0"); // uid
        header[116..124].copy_from_slice(b"0000000\0"); // gid
        write_octal(&mut header[124..136], entry.bytes.len() as u64); // size
        header[136..148].copy_from_slice(b"00000000000\0"); // mtime（**写 0** ✓ ⇒ 同一份内容打出的包**逐字节一致** ✓）
        header[156] = b'0';
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        header[265..269].copy_from_slice(b"root");
        header[297..301].copy_from_slice(b"root");
        header[148..156].fill(b' ');
        let checksum: u64 = header.iter().map(|byte| u64::from(*byte)).sum();
        write_octal(&mut header[148..156], checksum);
        out.extend_from_slice(&header);
        out.extend_from_slice(&entry.bytes);
        let padding = (512 - entry.bytes.len() % 512) % 512;
        if padding > 0 {
            out.resize(out.len() + padding, 0);
        }
    }
    out.resize(out.len() + 1024, 0);
    out
}

fn split_path(path: &str) -> (Option<&str>, &str) {
    if path.len() <= 100 {
        return (None, path);
    }
    let bytes = path.as_bytes();
    let mut cut = None;
    for index in (0..bytes.len()).rev() {
        if bytes[index] == b'/' && path.len() - index - 1 <= 100 && index <= 155 {
            cut = Some(index);
            break;
        }
    }
    match cut {
        Some(index) => (Some(&path[..index]), &path[index + 1..]),
        None => {
            let end = path
                .char_indices()
                .nth(100)
                .map_or(path.len(), |(idx, _)| idx);
            (None, &path[..end])
        }
    }
}

/// **读一个 tar** ✓（与 `write_tar` 配对的 ustar 读取器 ✓，**零依赖** ✓）。
pub fn read_tar(bytes: &[u8]) -> Result<Vec<TarEntry>> {
    let mut entries = Vec::new();
    let mut offset = 0usize;
    let mut zero_blocks = 0usize;
    while offset + 512 <= bytes.len() {
        let header = &bytes[offset..offset + 512];
        if header.iter().all(|byte| *byte == 0) {
            zero_blocks += 1;
            offset += 512;
            if zero_blocks >= 2 {
                break;
            }
            continue;
        }
        let recorded = parse_octal(&header[148..156])?;
        let computed: u64 = header[..148]
            .iter()
            .chain(&header[156..])
            .map(|byte| u64::from(*byte))
            .sum::<u64>()
            + 8 * u64::from(b' ');
        if recorded != computed {
            crate::tools::bail_invalid!(
                "工程包损坏：第 {} 个文件的校验和不符（记录 {recorded}，实算 {computed}）",
                entries.len() + 1
            );
        }
        let typeflag = header[156];
        if matches!(typeflag, b'L' | b'x' | b'g') {
            return Err(crate::tools::err_detail!(InvalidArgument, "工程包里用了 GNU 长名 / PAX 扩展 ⇒ 本项目不写也不用它们，拒绝解析（宁可拒绝，也不静默读错）"));
        }
        let size = parse_octal(&header[124..136])? as usize;
        let name = trim_nul(&header[..100]);
        let prefix = trim_nul(&header[345..500]);
        let path = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        offset += 512;
        if offset + size > bytes.len() {
            crate::tools::bail_invalid!(
                "工程包被截断：{path} 声明 {size} 字节，但后面只剩 {}",
                bytes.len() - offset
            );
        }
        let data = &bytes[offset..offset + size];
        let padding = (512 - size % 512) % 512;
        offset += size + padding;
        if typeflag == b'5' {
            continue;
        }
        if !matches!(typeflag, 0 | b'0') {
            crate::tools::bail_invalid!(
                "工程包里有一个不支持的条目类型（typeflag={typeflag}）⇒ 只支持普通文件与目录"
            );
        }
        entries.push(TarEntry {
            path,
            bytes: data.to_vec(),
        });
    }
    if entries.is_empty() {
        return Err(crate::tools::err_detail!(
            InvalidArgument,
            "这不是一个工程包（里面一个文件都没有）"
        ));
    }
    Ok(entries)
}

fn parse_octal(field: &[u8]) -> Result<u64> {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    let slice = &field[..end];
    let start = slice
        .iter()
        .position(|&b| !b.is_ascii_whitespace())
        .unwrap_or(slice.len());
    let trimmed = &slice[start..];
    let trim_end = trimmed
        .iter()
        .rposition(|&b| !b.is_ascii_whitespace())
        .map_or(0, |i| i + 1);
    let trimmed = &trimmed[..trim_end];
    if trimmed.is_empty() {
        return Ok(0);
    }
    let mut acc = 0u64;
    for &b in trimmed {
        if !(b'0'..=b'7').contains(&b) {
            let text = trim_nul(field);
            return Err(crate::tools::err_detail!(
                InvalidArgument,
                format!("工程包头部里有一个不是八进制的字段：{:?}", text.trim())
            ));
        }
        acc = acc
            .checked_mul(8)
            .and_then(|v| v.checked_add(u64::from(b - b'0')))
            .ok_or_else(|| {
                let text = trim_nul(field);
                crate::tools::err_detail!(
                    InvalidArgument,
                    format!("工程包头部里有一个不是八进制的字段：{:?}", text.trim())
                )
            })?;
    }
    Ok(acc)
}

fn trim_nul(field: &[u8]) -> String {
    let end = field
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(field.len());
    String::from_utf8_lossy(&field[..end]).trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **写出来的 tar 必须能被系统 `tar` 打开** ✓ —— 这是"格式对不对"的唯一真判据 ✓。
    #[test]
    fn the_tar_we_write_is_readable_by_system_tar() {
        let dir = std::env::temp_dir().join(format!("yanshi_tar_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("临时目录");
        let entries = vec![
            TarEntry {
                path: "meta.json".to_owned(),
                bytes: br#"{"doc_id":"d1"}"#.to_vec(),
            },
            TarEntry {
                path: "blobs/sha256/ab/cd/abcd".to_owned(),
                bytes: vec![7u8; 1000],
            },
            TarEntry {
                path: "render.png".to_owned(),
                bytes: vec![137, 80, 78, 71],
            },
        ];
        let tar = write_tar(&entries);
        let path = dir.join("pack.yanshi");
        std::fs::write(&path, &tar).expect("写包");
        let listed = std::process::Command::new("tar")
            .args(["-tf", path.to_str().unwrap()])
            .output()
            .expect("系统应当有 tar");
        assert!(
            listed.status.success(),
            "tar -tf 应当成功：{:?}",
            String::from_utf8_lossy(&listed.stderr)
        );
        let names = String::from_utf8_lossy(&listed.stdout);
        for expected in ["meta.json", "blobs/sha256/ab/cd/abcd", "render.png"] {
            assert!(names.contains(expected), "tar 里应当有 {expected}：{names}");
        }
        for entry in &entries {
            let extracted = std::process::Command::new("tar")
                .args(["-xOf", path.to_str().unwrap(), &entry.path])
                .output()
                .expect("tar 应当能解出");
            assert!(extracted.status.success(), "解 {} 应当成功", entry.path);
            assert_eq!(
                extracted.stdout, entry.bytes,
                "{} 的内容应当逐字节一致",
                entry.path
            );
        }
        assert_eq!(write_tar(&entries), tar, "同一个输入应当打出同一个包");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// **超过 100 字节的路径要走 ustar 的 `prefix`** ✓（CAS 的路径是 `blobs/sha256/ab/cd/<64 位 hex>` ✓）。
    #[test]
    fn long_paths_survive_the_ustar_prefix_split() {
        let mut long = String::from("blobs/sha256/ab/cd");
        while long.len() < 130 {
            long.push_str("/segment");
        }
        long.push_str(&format!("/{}", "f".repeat(64)));
        long = long.trim_start_matches('/').to_owned();
        assert!(
            long.len() > 100,
            "这条路径应当超过 100 字节（实测 {}）",
            long.len()
        );
        let dir = std::env::temp_dir().join(format!("yanshi_tar_long_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("临时目录");
        let tar = write_tar(&[TarEntry {
            path: long.clone(),
            bytes: vec![1, 2, 3],
        }]);
        let path = dir.join("long.yanshi");
        std::fs::write(&path, &tar).expect("写包");
        let extracted = std::process::Command::new("tar")
            .args(["-xOf", path.to_str().unwrap(), &long])
            .output()
            .expect("tar 应当能解出");
        assert!(
            extracted.status.success(),
            "长路径应当能解出：{:?}",
            String::from_utf8_lossy(&extracted.stderr)
        );
        assert_eq!(extracted.stdout, vec![1, 2, 3]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fuzz_read_tar_never_panics_on_arbitrary_or_mutated_bytes() {
        let valid = write_tar(&[TarEntry {
            path: "doc/meta.json".to_owned(),
            bytes: b"{\"ok\":true}".to_vec(),
        }]);
        let mut seed: u64 = 0x94D0_49BB_1331_11EB;
        let next_u64 = |s: &mut u64| -> u64 {
            *s = s.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = *s;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        };
        for step in (0..=valid.len()).step_by(37) {
            let _ = read_tar(&valid[..step]);
        }
        for i in 0..200 {
            let buf: Vec<u8> = if i % 2 == 0 {
                let mut m = valid.clone();
                for _ in 0..4 {
                    let pos = (next_u64(&mut seed) as usize) % m.len();
                    m[pos] ^= (next_u64(&mut seed) & 0xFF) as u8;
                }
                m
            } else {
                let len = (next_u64(&mut seed) % 1536) as usize;
                (0..len)
                    .map(|_| (next_u64(&mut seed) & 0xFF) as u8)
                    .collect()
            };
            let _ = read_tar(&buf);
        }
    }
}
