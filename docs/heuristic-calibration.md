# 偃师启发式校准与优化指南（Heuristic Calibration & Animation Optimization）

偃师将**零第三方依赖、跨平台逐位确定性（`libm`）**的三阶段启发式求解内核统一沉淀在 `yanshi-core::calibration`，供绘画全连续媒介与动画制作管线共用：

1. **Phase 1 — 拉丁超立方均匀覆盖（LHS）**：均匀探测高维物理参数空间，避免陷入局部最优。
2. **Phase 2 — Top-4 加权精英演化**：以 `best_p` 与加权精英均值双中心自适应收缩采样。
3. **Phase 3 — 单维坐标自适应精修**：逐步减半步长锁定每个物理参数。
4. **防作弊/防抹除感知评分**：全局 L1 + 活跃笔触区 L1 + 3×3 Sobel 锐度误差 + 局部 ROI 99% 极暗分位点损失（防止多层反推时抹除顶层细焦墨）。

---

## 一、绘画引擎（MCP / Server 工具：`next` & `exp/animation-video`）

覆盖全部连续物理媒介：**`chinese_ink`（水墨）、`watercolor`（水彩）、`oil`（油画）、`pencil`（铅笔）、`marker`（马克笔）**；离散网格媒介 `pixel` 显式拒绝并提示改用确定性抖动/调色板量化。

### 1. 落笔前废纸试笔：`calibrate_brush`

```json
{
  "tool": "calibrate_brush",
  "arguments": {
    "medium": "chinese_ink",
    "target_style": "feibai_dry",
    "multi_stroke": true,
    "layers": 1,
    "trials": 120,
    "target_canvas_px": 2048
  }
}
```

- `multi_stroke: true`（推荐默认）：同时联合拟合轻细、重按、顿折多条笔触，显著压低细淡笔的参数多解并提升未见新笔画泛化能力。
- `layers: 3`：启用交替块坐标演化 + ROI 防抹除损失，一次性反推 3 层叠墨（底染 / 破墨 / 焦墨飞白）或水彩罩染配方。
- 返回 `reflex_recipe`（极简条件反射配方，每支笔仅数个浮点数），可按 `target_canvas_px` 自动等比缩放笔径。

### 2. 参考图分区域批量反推配方表：`invert_reference_brushes`

```json
{
  "tool": "invert_reference_brushes",
  "arguments": {
    "medium": "watercolor",
    "trials_per_region": 80,
    "regions": [
      { "name": "distant_mist", "x": 655, "y": 135, "w": 220, "h": 220 },
      { "name": "wet_boulder", "x": 185, "y": 600, "w": 220, "h": 220 }
    ]
  }
}
```

直接读取当前画布（含导入参考图）上 1–12 个 `{name, x, y, w, h}` 局部区域，批量输出本作专属 **Brush Palette JSON**（内含可直接喂给画笔工具的 `ready_stroke_args`）。

### 3. 书法留白章法与印章位自动排版：`optimize_calligraphy_layout`

```json
{
  "tool": "optimize_calligraphy_layout",
  "arguments": { "num_cols": 2, "chars_per_col": 5, "trials": 160 }
}
```

读取当前画布墨迹，基于 2-pass Chamfer 距离场与左右重心平衡搜出严格零压景且底部预留印章位的 `ready_calligraphy_box`，可直接传给 `write_calligraphy`。

### 4. KM8 8 波段光谱矿物颜料配比反推：`invert_km8_pigment`

```json
{
  "tool": "invert_km8_pigment",
  "arguments": { "target_color": "#4E7A78", "trials": 200 }
}
```

在 8 波段 Kubelka-Munk 物理混色空间中带 L1 稀疏主配方约束反推花青/石绿/石青/赭石/朱砂配比与稀释度，避免线性 RGB 混色发脏发灰。

---

## 二、动画引擎（`yanshi-animation` & `yanshi-anim preflight --optimize`）

位于 `crates/yanshi-animation/src/heuristic_optimizer.rs`，直接复用 `yanshi-core::calibration::heuristic_optimize`：

1. **全时序动态构图 + 字幕安全区（`optimize_temporal_shot_staging`）**：在推拉摇移全帧窗口内自动消除画边半切、道具穿模、180° 视线违规及底部 16% 字幕压脸问题。
2. **单拍 / 多拍音画卡点（`optimize_audio_beat_alignment` / `optimize_multi_beat_sync`）**：自动求解弹簧推镜刚度、阻尼、预备回拉初速与切入偏移，使预备谷底与主推镜过冲峰值精准卡在声音重拍上。
3. **跨材质 3 节二次跟随弹簧链（`optimize_secondary_spring_chain`）**：按目标滞后相位与零高频抖动自动校准 `SilkRibbon`（丝绸飘带）、`LabCoat`（白大褂衣摆）、`SpikyHair`（尖刺短发）。
4. **192 字节 8 拍跨体型与地形自适应重定向（`MotionReflexCache` / `retarget_motion_reflex` / `retarget_on_terrain`）**：零神经网络，在平地及 15° 斜坡/台阶上实现 `0.0000 px` 支撑脚贴地。

### CLI 一键预检优化

```bash
yanshi-anim preflight cel_manifest.json --fix --optimize --json
```
