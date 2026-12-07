#!/usr/bin/env node
// 台账的「节号」是 append-only 而**两个作者各自数自己的** ⇒ 必然撞（第 746 轮第三次踩中）
import { readFileSync, writeFileSync } from "node:fs";

const LEDGER = process.env.YANSHI_LEDGER || "docs/design/brush-capability-gap.md";
const KNOWN_DUP = ["一百五十九", "一百六十"];

const fail = [];
let tailLine = "";
const EXPECTED = 7;
let ran = 0;
const check = (cond, m) => {
  ran++;
  if (cond) console.log(`  ✓ ${m}`);
  else { console.log(`  ✗ ${m}`); fail.push(m); }
};

let text;
try {
  text = readFileSync(LEDGER, "utf8");
} catch (e) {
  console.log(`  ⊘ 不可判：读不到台账（${LEDGER}）⇒ 判据前提不成立，不是产品失败`);
  console.log(`     原因：${e.code || e.message}`);
  process.exit(3);
}

const D = "零一二三四五六七八九";
const DIG = { 零: 0, 一: 1, 二: 2, 三: 3, 四: 4, 五: 5, 六: 6, 七: 7, 八: 8, 九: 9 };
const UNIT = { 十: 10, 百: 100, 千: 1000 };
function parseCn(s) {
  if (!/^[零一二三四五六七八九十百千]+$/.test(s)) return null;
  let total = 0, cur = 0, started = false;
  for (const ch of s) {
    if (ch in DIG) { cur += DIG[ch]; started = true; }
    else {
      const u = UNIT[ch];
      if (!started && u === 10) cur = 1;      // 「十」「十二」省略前导一
      total += cur * u;                        // **∴ 原来写的是 `(cur===0 ? 1 : cur)`**：M9 变异证明那条**永远走不到** ⇒ 删掉
      cur = 0; started = true;
    }
  }
  return total + cur;
}
function emitCn(n) {
  if (!(n > 0) || n >= 10000) return null;
  let out = "", started = false, needZero = false;
  for (const [u, base] of [["千", 1000], ["百", 100], ["十", 10]]) {
    const d = Math.floor(n / base) % 10;
    if (d) {
      if (needZero && started) out += "零";
      needZero = false;
      // 「十」「十二」不带前导一（本台账 1–19 就是这么写的）
      if (!(d === 1 && base === 10 && !started)) out += D[d];
      out += u;
      started = true;
    } else if (started) needZero = true;
  }
  const o = n % 10;
  if (o) {
    if (needZero && started) out += "零";
    out += D[o];
  }
  return out;
}

// 节头 = 以「## 」开头的行；号必须是「中文数字 + 、」
const allHeaders = text.split("\n").filter((l) => l.startsWith("## "));
if (allHeaders.length === 0) {
  console.log("  ⊘ 不可判：这份输入里一条「^## 」也没有 ⇒ 判据前提不成立（不是产品失败）");
  console.log("     要么路径给错了，要么台账的节头格式整体变了");
  process.exit(3);
}
const headers = [];
for (const line of allHeaders) {
  const m = /^## ([零一二三四五六七八九十百千]+)、(.+)$/.exec(line);
  if (m) headers.push({ num: m[1], title: m[2] });
}

const malformed = allHeaders.filter(
  (l) => !/^## [零一二三四五六七八九十百千]+、.+$/u.test(l)
);
check(
  malformed.length === 0,
  `每条「^## 」都是「中文数字、标题」（实测 ${allHeaders.length} 条里 ${malformed.length} 条不是${malformed.length ? "：" + malformed.slice(0, 3).map((l) => l.slice(0, 24)).join("｜") : ""}）`
);
// ①b 解析器自测：1..999 每个整数 encode→parse 必须回到原值
const rt = [];
for (let n = 1; n < 1000; n++) {
  const s = emitCn(n);
  if (parseCn(s) !== n) rt.push(`${n}→${s}→${parseCn(s)}`);
}
check(
  rt.length === 0,
  `号与整数互转对 1..999 全部可逆（实测 ${rt.length} 个不可逆${rt.length ? "：" + rt.slice(0, 3).join("｜") : ""}）`
);

// ② 撞号必须在已登记名单里（本轮抓到的正是这一类：上游用了 458/459，我的族同号）
const counts = new Map();
for (const h of headers) counts.set(h.num, (counts.get(h.num) || 0) + 1);
const dups = [...counts.entries()].filter(([, c]) => c > 1).map(([n]) => n);
const fresh = dups.filter((n) => !KNOWN_DUP.includes(n));
check(
  fresh.length === 0,
  `未登记的撞号为 0（总撞号 ${dups.length}｜已登记 ${dups.length - fresh.length}｜新增 ${fresh.length}${fresh.length ? "：" + fresh.join("｜") + " ⇒ 整体顺移或显式登记理由" : ""}）`
);

const staleReg = KNOWN_DUP.filter((n) => (counts.get(n) || 0) < 2);
check(
  staleReg.length === 0,
  `已登记的撞号仍然撞着（名单 ${KNOWN_DUP.length} 条｜已过期 ${staleReg.length}${staleReg.length ? "：" + staleReg.join("｜") + " ⇒ 它们已经不撞了，从名单里删掉" : ""}）`
);
//    不加边界会把它读成一条引用（实测过）
const known = new Set(counts.keys());
const NUM = "[零一二三四五六七八九十百千]";
const refs = [];
for (const m of text.matchAll(new RegExp(`§\\s*(${NUM}{2,6})(?!${NUM})`, "g"))) refs.push(m[1]);
for (const m of text.matchAll(new RegExp(`\\[\\s*(${NUM}{2,6})(?!${NUM})\\s*\\]`, "g"))) refs.push(m[1]);
//     ② `known` 的键是**中文数字** ✓ ⇒ 用**已有的 `emitCn`**（第 47 行 ✓）转回中文再查 ✓
for (const m of text.matchAll(new RegExp(`第\\s*(\\d{1,4})\\s*节`, "g"))) {
  const cn = emitCn(Number(m[1]));
  if (cn) refs.push(cn);
}
const explainedIn = (source, index) => {
  const lineStart = source.lastIndexOf("\n", index) + 1;
  const lineEnd = source.indexOf("\n", index);
  const line = source.slice(lineStart, lineEnd === -1 ? source.length : lineEnd);
  const before = source.slice(Math.max(0, index - 2), index);
  return /引用|原文|写成/.test(line) && /[「『]/.test(before);
};
const explained = (index) => explainedIn(text, index);
if (process.argv.includes("--self-test")) {
  const cases = [
    ["悬空且无标记", "见 §907 那段", "907", false],
    ["悬空的说明性引号", "**引用**原文「§907」那段", "907", true],
    ["指向真节的普通引用", "见 §554 那段", "554", false],
  ];
  let pass = 0;
  for (const [label, source, num, wantSkip] of cases) {
    const at = source.indexOf(num);
    const got = explainedIn(source, at);
    const okCase = got === wantSkip;
    console.log(`  ${okCase ? "✓" : "✗"} ${label}：expected skip=${wantSkip} got=${got}`);
    if (okCase) pass += 1;
  }
  console.log(`自测：${pass}/${cases.length} 通过`);
  process.exit(pass === cases.length ? 0 : 1);
}

const refsReal = [];
for (const m of text.matchAll(new RegExp(`§\\s*(${NUM}{2,6})(?!${NUM})`, "g"))) refsReal.push([m[1], m.index]);
for (const m of text.matchAll(new RegExp(`\\[\\s*(${NUM}{2,6})(?!${NUM})\\s*\\]`, "g"))) refsReal.push([m[1], m.index]);
for (const m of text.matchAll(new RegExp(`第\\s*(\\d{1,4})\\s*节`, "g"))) {
  const cn = emitCn(Number(m[1]));
  if (cn) refsReal.push([cn, m.index]);
}
const kept = refsReal.filter(([, index]) => !explained(index));
const explainedOut = refsReal.length - kept.length;
const dangling = kept.map(([n]) => n).filter((n) => !known.has(n));
check(
  dangling.length === 0,
  `每个「§号」与「[号]」都指向真存在的节（引用 ${refs.length} 处｜悬空 ${dangling.length}${dangling.length ? "：" + [...new Set(dangling)].slice(0, 5).join("｜") : ""}）`
);

const roundBad = headers
  .filter((h) => {
    const n = parseCn(h.num);
    return n !== null && emitCn(n) !== h.num;
  })
  .map((h) => `${h.num}→${parseCn(h.num)}→${emitCn(parseCn(h.num))}`);
check(
  roundBad.length === 0,
  `节号双向互转一致（实测 ${roundBad.length} 个不 round-trip${roundBad.length ? "：" + roundBad.slice(0, 3).join("｜") : ""}）`
);

//   ⇒ **唯一能做的**：**不许再增长** ✓（棘轮 ✓ —— 与 `check-vendor-determinism-ratchet` 同一形态 ✓）
const DIGIT_REF_UNMARKED = /(?<!外|他们|对方)§[0-9]/g;
const RATCHET_FILE = "scripts/criteria-ledger-digit-refs.json";
let DIGIT_REF_RATCHET = 430;
try {
  DIGIT_REF_RATCHET = JSON.parse(readFileSync(RATCHET_FILE, "utf8")).unmarked_digit_refs;
} catch (_) {
  console.log(`  ⊘ 读不到棘轮基数文件（${RATCHET_FILE}）⇒ 用内建值 ${DIGIT_REF_RATCHET}`);
}
const digitRefs = (text.match(DIGIT_REF_UNMARKED) || []).length;
if (digitRefs < DIGIT_REF_RATCHET) {
  try {
    writeFileSync(RATCHET_FILE, JSON.stringify({ unmarked_digit_refs: digitRefs }, null, 0) + "\n");
    console.log(`  ✓ 棘轮自动收紧：${DIGIT_REF_RATCHET} ⇒ ${digitRefs}（已写回 ${RATCHET_FILE}）`);
    DIGIT_REF_RATCHET = digitRefs;
  } catch (_) {
    console.log(`  ⊘ 想收紧到 ${digitRefs} 但写不回文件 ⇒ 本次按旧基数 ${DIGIT_REF_RATCHET} 判`);
  }
}
check(
  digitRefs <= DIGIT_REF_RATCHET,
  `「§数字」引用不许再增长（棘轮 ${DIGIT_REF_RATCHET}｜实测 ${digitRefs}）⇒ 新增的请改写成「第 N 节」或「外§N」`
);

const maxN = Math.max(...headers.map((h) => parseCn(h.num) || 0));
if (ran !== EXPECTED) {
  console.log(`  ⊘ 不可判：应当跑 ${EXPECTED} 条断言，实际跑到 ${ran} 条 ⇒ 判据自己坏了，不是产品失败`);
  process.exit(3);
}
console.log(`  ✓ 断言条数恒等式成立（跑到 ${ran}／应 ${EXPECTED}）`);
tailLine =
  `节 ${allHeaders.length}（格式对 ${headers.length}）｜号 ${counts.size} 种｜` +
  `撞号 ${dups.length}（登记内 ${dups.length - fresh.length}，新增 ${fresh.length}，登记过期 ${staleReg.length}）｜` +
  `引用 ${kept.length}（悬空 ${dangling.length}｜说明性引号 ${explainedOut}）｜最大号 ${maxN}｜断言 ${ran}/${EXPECTED}`;
console.log(`↳ ${tailLine}`);
process.exit(fail.length ? 1 : 0);
