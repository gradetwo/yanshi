#[allow(unused_imports)]
use super::*;

#[cfg(test)]
mod tests {

    /// **(A)①：主脚本是独立可打包资产** ✓ —— 断言 ① 资产文件存在 ✓；
    #[test]
    fn the_main_script_is_a_separate_packable_asset() {
        let path = std::path::Path::new("assets/viewer-app.js");
        assert!(path.is_file(), "(A)①：主脚本应是**独立资产文件** ✓");
        let asset = std::fs::read_to_string(path).expect("应能读取 JS 资产");
        let page = page_template();
        let mut rest = page.as_str();
        let mut found = false;
        while let Some((_, after_open)) = rest.split_once("<script>") {
            let Some((block, after_close)) = after_open.split_once("</script>") else {
                break;
            };
            if block.trim() == asset.trim() {
                found = true;
                break;
            }
            rest = after_close;
        }
        assert!(
            found,
            "页面必须有一个 <script> 块**逐字节等于**独立 JS 资产 ✓（挪出 script 或漏拼 ⇒ 红 ✓）"
        );
    }

    /// **★★★ 过程视频的三份资产是**外链**资产 ✗ ★★★**（第 249 轮立的是「独立成块内联」；
    #[test]
    fn the_timelapse_assets_are_external_assets_loaded_before_the_main_script() {
        let page = page_template();
        let main_at = page
            .find(app_script().lines().next().expect("主脚本首行"))
            .expect("页面应内联主脚本 ✓");
        let mut previous_at = 0usize;
        for (path, asset, src, name) in [
            (
                "assets/mp4-lite.js",
                mp4_script(),
                "/mp4-lite.js",
                "MP4 封装器",
            ),
            (
                "assets/webm-lite.js",
                webm_script(),
                "/webm-lite.js",
                "WebM 封装器",
            ),
            (
                "assets/timelapse-local.js",
                timelapse_script(),
                "/timelapse-local.js",
                "过程视频模块",
            ),
        ] {
            let on_disk = std::fs::read_to_string(path).expect("应能读取 JS 资产");
            assert_eq!(on_disk, asset, "(A)①：{name} 应是**独立资产文件** ✓");
            let tag = format!("<script src=\"{src}\"></script>");
            let at = page
                .find(&tag)
                .unwrap_or_else(|| panic!("页面必须引用 {src}（瘦身外链 ✓）"));
            assert!(
                at > previous_at && at < main_at,
                "{name} 的引用必须在主脚本之前、且三份保持 mp4→webm→timelapse 顺序 ✓"
            );
            previous_at = at;
        }
    }

    /// **合成时剥 HTML 注释** ✓（本轮瘦身）—— 断言 ① 标记里的注释被剥、标记本体不动 ✓；
    #[test]
    fn html_comments_are_stripped_at_composition_time() {
        assert_eq!(
            strip_html_comments("<p>a</p><!-- 说明 --><p>b</p>"),
            "<p>a</p><p>b</p>"
        );
        assert_eq!(
            strip_html_comments("<script>var s = '<!--x-->';</script><!-- 外 -->"),
            "<script>var s = '<!--x-->';</script>"
        );
        assert_eq!(
            strip_html_comments("<p>a</p><!-- 没收尾"),
            "<p>a</p><!-- 没收尾"
        );
        let page = page_template();
        assert!(
            !page.contains("两张卡搬进来"),
            "PAGE_TAIL_B 注释里的独有句子不该出现在发出页里（合成时剥注释 ✓）"
        );
        assert!(
            page.contains("<div id=\"fileMenu\" hidden>"),
            "注释描述的标记本体必须原样保留 ✓"
        );
    }

    /// **(A)①＋NEW-H1 第二步：CSS 是独立可打包资产，且页面以 `<link>` 引用它** ✓ ——
    #[test]
    fn the_stylesheet_is_a_separate_packable_asset() {
        let path = std::path::Path::new("assets/viewer.css");
        assert!(
            path.is_file(),
            "(A)①：CSS 应是**独立资产文件**（可打包/可预缓存）✓"
        );
        let asset = std::fs::read_to_string(path).expect("应能读取 CSS 资产");
        assert_eq!(
            stylesheet().trim(),
            asset.trim(),
            "`/viewer.css` 路由出口必须逐字节等于资产文件 ✓"
        );
        let page = page_template();
        assert!(
            page.contains("<link rel=\"stylesheet\" href=\"/viewer.css\" />"),
            "页面必须引用 /viewer.css（NEW-H1：CSS 不再内联 ✓）"
        );
        assert!(
            !page.contains("<style>") && !page.contains("</style>"),
            "页面不应再有内联 `<style>` 块（瘦身后 CSS 只以外链存在 ✓ 挪回内联＝同一事实写两处 ✗）"
        );
    }

    /// **(NEW-H1 瘦身)：双语词表是独立外链资产** ✓ —— 断言 ① 资产文件存在且与出口逐字节一致 ✓；
    #[test]
    fn the_i18n_dictionary_is_an_external_asset_loaded_before_the_main_script() {
        let path = std::path::Path::new("assets/i18n.js");
        assert!(
            path.is_file(),
            "双语词表应是**独立资产文件**（NEW-H1：不进单文件页面）✓"
        );
        let asset = std::fs::read_to_string(path).expect("应能读取 i18n 资产");
        assert_eq!(
            i18n_script().trim(),
            asset.trim(),
            "`/i18n.js` 路由出口必须逐字节等于资产文件 ✓"
        );
        for name in ["I18N_EN_TEXT", "I18N_EN_ATTR", "I18N_EN_ATTR_PATTERNS"] {
            assert!(
                asset.contains(&format!("const {name}")),
                "词表资产应定义 `{name}` ✓"
            );
            assert!(
                !app_script().contains(&format!("const {name}")),
                "`{name}` 不该再出现在主脚本资产里（同一事实只写一处 ✓）"
            );
        }
        let page = page_template();
        let tag = "<script src=\"/i18n.js\"></script>";
        let at = page.find(tag).expect("页面必须引用 /i18n.js ✓");
        let main_at = page
            .find(app_script().lines().next().expect("主脚本首行"))
            .expect("页面应内联主脚本 ✓");
        assert!(
            at < main_at,
            "/i18n.js 必须**先于**主脚本加载（三份 const 靠共享全局词法环境 ✓）"
        );
    }

    use super::*;

    #[test]
    fn page_is_self_contained_and_uses_the_documented_endpoints() {
        assert!(page_template().starts_with("<!DOCTYPE html>"));
        assert!(page_template().trim_end().ends_with("</html>"));
        for needle in [
            "/api/documents",
            "/api/tools/",
            "/api/blob",
            "/ws?doc=",
            "subscribe",
            "render_region",
            "draw_stroke",
            "draw_shape",
            "revert",
            "reapply",
            "token",
            "viewport",
        ] {
            assert!(page_template().contains(needle), "查看器缺少 {needle}");
        }
        assert!(!page_template().contains("http://cdn"));
        assert!(!page_template().contains("https://cdn"));
        assert!(!page_template().contains("<script src=\"http"));
        const ALLOWED_SCRIPT_SRCS: [&str; 4] = [
            "<script src=\"/i18n.js\"",
            "<script src=\"/mp4-lite.js\"",
            "<script src=\"/webm-lite.js\"",
            "<script src=\"/timelapse-local.js\"",
        ];
        for atom in page_template().match_indices("<script src=") {
            assert!(
                ALLOWED_SCRIPT_SRCS
                    .iter()
                    .any(|src| page_template()[atom.0..].starts_with(src)),
                "页面的 script src 必须在同源白名单内（同二进制内嵌路由 ✓），实际：{}",
                &page_template()[atom.0..atom.0 + 60.min(page_template().len() - atom.0)]
            );
        }
        assert!(page_template().contains("<script src=\"/i18n.js\"></script>"));
        assert!(page_len() > 4000);
    }

    /// 回归：内联脚本里 `const preview = $("preview")` 与 `async function preview()`
    #[test]
    fn viewer_script_has_no_duplicate_top_level_declarations() {
        let mut script = String::new();
        let page_text = page_template();
        let mut rest = page_text.as_str();
        while let Some((_, after_open)) = rest.split_once("<script>") {
            let Some((block, after_close)) = after_open.split_once("</script>") else {
                break;
            };
            script.push_str(block);
            script.push('\n');
            rest = after_close;
        }
        assert!(!script.is_empty(), "页面含内联脚本");
        let script = script.as_str();

        let mut names: Vec<&str> = Vec::new();
        let mut depth: i32 = 0;
        for raw_line in script.lines() {
            let line = match raw_line.split_once("//") {
                Some((code, _)) if !code.contains('"') && !code.contains('\'') => code,
                _ => raw_line,
            };
            if depth == 0 {
                let trimmed = line.trim_start();
                for prefix in ["const ", "let ", "var ", "async function ", "function "] {
                    if let Some(rest) = trimmed.strip_prefix(prefix) {
                        let name = rest
                            .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
                            .next()
                            .unwrap_or("");
                        if !name.is_empty() {
                            names.push(name);
                        }
                        break;
                    }
                }
            }
            let mut in_string: Option<char> = None;
            let mut escaped = false;
            for character in line.chars() {
                match in_string {
                    Some(quote) => {
                        if escaped {
                            escaped = false;
                        } else if character == '\\' {
                            escaped = true;
                        } else if character == quote {
                            in_string = None;
                        }
                    }
                    None => match character {
                        '"' | '\'' => in_string = Some(character),
                        '{' => depth += 1,
                        '}' => depth -= 1,
                        _ => {}
                    },
                }
            }
        }

        let mut sorted = names.clone();
        sorted.sort_unstable();
        let mut duplicates: Vec<&str> = Vec::new();
        for pair in sorted.windows(2) {
            if pair[0] == pair[1] && !duplicates.contains(&pair[1]) {
                duplicates.push(pair[1]);
            }
        }
        assert!(
            duplicates.is_empty(),
            "查看器脚本顶层存在重复声明（会导致 SyntaxError）：{duplicates:?}"
        );
        let wasm_bindings = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../yanshi-wasm/src/lib.rs"),
        )
        .expect("应能读取 wasm 绑定源码");
        let exported: Vec<&str> = wasm_bindings
            .lines()
            .filter_map(|line| line.trim().strip_prefix("pub fn "))
            .filter_map(|rest| rest.split(['(', '<']).next())
            .collect();
        let mut missing: Vec<String> = Vec::new();
        let mut rest = script;
        while let Some(index) = rest.find("state.kernel.") {
            rest = &rest[index + "state.kernel.".len()..];
            let name: String = rest
                .chars()
                .take_while(|character| character.is_ascii_alphanumeric() || *character == '_')
                .collect();
            if rest[name.len()..].starts_with('(')
                && !name.is_empty()
                && !exported.contains(&name.as_str())
                && !missing.contains(&name)
            {
                missing.push(name);
            }
        }
        assert!(
            missing.is_empty(),
            "查看器调用了 wasm 绑定里不存在的方法：{missing:?}（浏览器里会抛 not a function）"
        );
        assert!(script.contains("async function refreshPreview("));
        assert!(names.len() > 15, "顶层声明数量异常：{names:?}");
    }
}
