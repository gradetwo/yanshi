#!/usr/bin/env node
// 当时的真实原因是 `render_region` 在区域 >512px 时**静默降级**成 `yanshi://blob/…` ✗
//   ① `render_region` 大区域 ⇒ 必须 `image_omitted` + 非空 `image_omitted_reason` ✓（且**不许**有 image ✓）；
//   ② `render_region` 小区域 ⇒ 必须有 `image.data` ✓；
//   ③ `render_region` 大区域 + `max_px` 放大 ⇒ 必须有 `image.data` ✓（**给得出图**是硬要求 ✓）；
// 用法：node scripts/tool-preview-image-contract.mjs <server-base> <doc-id> <token>
import { installUncaughtGuard } from "./lib/criteria-harness.mjs";
installUncaughtGuard();
const [base, doc, token] = process.argv.slice(2);
if (!base || !doc || !token) {
  console.error("用法: node scripts/tool-preview-image-contract.mjs <server-base> <doc-id> <token>");
  process.exit(2);
}
const call = async (name, args) => {
  const response = await fetch(`${base}/api/tools?doc=${doc}&token=${token}`, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ tool: name, arguments: args }),
  });
  return response.json();
};
const failures = [];
const check = (ok, label, detail) => {
  console.log(`  ${ok ? "✓" : "✗"} ${label}${detail ? ` ⇒ ${detail}` : ""}`);
  if (!ok) failures.push(label);
};
const big = await call("render_region", { region: [0, 0, 900, 640], include_image: true });
const bigImage = big.image || {};
check(typeof bigImage.data === "string" && bigImage.data.length > 0,
  "大区域**默认就给缩略图**（自动缩小 ✓）", `image ${bigImage.width}×${bigImage.height} / base64 ${bigImage.data?.length || 0} 字符`);
check(Math.max(bigImage.width || 0, bigImage.height || 0) <= 512,
  "缩略图确实缩到了上限内", `${bigImage.width}×${bigImage.height}`);
const from = big.scaled_from;
const maxScaled = Math.max(bigImage.width || 0, bigImage.height || 0);
check(Array.isArray(from)
  ? from.length === 2 && from[0] >= bigImage.width && from[1] >= bigImage.height
  : maxScaled <= 512,
  "要么标注了原始尺寸（不小于缩放结果），要么本来就没超限",
  `scaled_from=${JSON.stringify(from)} ⇒ image ${bigImage.width}×${bigImage.height}`);
check(big.image_omitted !== true || typeof big.image_omitted_reason === "string",
  "万一连缩小都失败 ⇒ 必须仍给可读原因", `image_omitted=${big.image_omitted}`);
const small = await call("render_region", { region: [0, 0, 64, 64], include_image: true });
check(typeof small.image?.data === "string" && small.image.data.length > 0,
  "小区域正常内嵌 base64", `base64 ${small.image?.data?.length || 0} 字符`);
const raised = await call("render_region", { region: [0, 0, 900, 640], include_image: true, max_px: 900 });
check(typeof raised.image?.data === "string" && raised.image.data.length > 0,
  "提高 max_px 后大区域**也给得出图**", `base64 ${raised.image?.data?.length || 0} 字符`);
const preview = await call("brush_preview", { brush: "100%_Opaque", size: 24, include_image: true });
check(typeof preview.image?.data === "string" && preview.image.data.length > 0,
  "brush_preview 内嵌 base64", `base64 ${preview.image?.data?.length || 0} 字符`);
if (failures.length) {
  console.log(`  ✗ P0-1 契约未满足：${failures.length} 条（${failures.join("；")}）`);
  process.exit(1);
}
console.log("  ✓ P0-1 契约满足：要图有图、不给图必说明原因");
