// Shared parser for crates/yanshi-server/src/tools_registry.rs.
// Registry entries come in two forms since the tool! macro refactor:
//   tool!("name", Profile, mutating, "summary", params_expr)
//   ToolSpec { name: "name", profile: Profile::X, summary: "...", mutating: b, params: expr }
// Scripts must recognise both; parsing only the literal form silently
// under-counts the registry (219 of 225 tools were invisible).

function skipString(src, i) {
  // src[i] === '"'; returns index just past the closing quote.
  let j = i + 1;
  while (j < src.length) {
    if (src[j] === "\\") { j += 2; continue; }
    if (src[j] === '"') return j + 1;
    j += 1;
  }
  return j;
}

function captureBalanced(src, i) {
  // Capture from i until the closing bracket that matches the opener at i.
  const open = src[i];
  const close = { "(": ")", "[": "]", "{": "}" }[open];
  let depth = 0;
  let j = i;
  while (j < src.length) {
    const c = src[j];
    if (c === '"') { j = skipString(src, j); continue; }
    if (c === open) depth += 1;
    else if (c === close) {
      depth -= 1;
      if (depth === 0) return src.slice(i, j + 1);
    }
    j += 1;
  }
  return src.slice(i);
}

export function parseToolRegistry(src) {
  const entries = [];
  const re = /tool!\(\s*"([a-z][a-z0-9_]*)"\s*,\s*([A-Za-z]+)\s*,\s*(true|false)\s*,|ToolSpec\s*\{\s*name:\s*"([a-z][a-z0-9_]*)"\s*,\s*profile:\s*Profile::([A-Za-z]+)/g;
  let m;
  while ((m = re.exec(src))) {
    if (m[1] !== undefined) {
      // tool! form: next token is the summary string, then params expr.
      let i = re.lastIndex;
      while (i < src.length && /\s/.test(src[i])) i += 1;
      if (src[i] !== '"') throw new Error(`tool!("${m[1]}", ...) summary 不是字符串字面量，解析器无法处理`);
      i = skipString(src, i);
      while (i < src.length && /[\s,]/.test(src[i])) i += 1;
      let paramsExpr;
      if (src.startsWith("&[", i)) paramsExpr = captureBalanced(src, i + 1);
      else {
        const id = src.slice(i).match(/^[A-Z_][A-Z0-9_]*/);
        if (!id) throw new Error(`tool!("${m[1]}", ...) params 表达式无法解析：${src.slice(i, i + 40)}`);
        paramsExpr = id[0];
      }
      entries.push({ name: m[1], profile: m[2], mutating: m[3] === "true", paramsExpr });
    } else {
      // ToolSpec literal form: mutating/params follow the summary field.
      const seg = src.slice(re.lastIndex, re.lastIndex + 20000);
      const mut = seg.match(/mutating:\s*(true|false)/);
      const pm = seg.match(/params:\s*(&\[|[A-Z_][A-Z0-9_]*)/);
      let paramsExpr = null;
      if (pm) {
        if (pm[1] === "&[") {
          const open = seg.indexOf("[", pm.index);
          paramsExpr = captureBalanced(seg, open);
        } else paramsExpr = pm[1];
      }
      entries.push({
        name: m[4], profile: m[5],
        mutating: mut ? mut[1] === "true" : null, paramsExpr,
      });
    }
  }
  return entries;
}
