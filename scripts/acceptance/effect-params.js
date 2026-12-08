(async () => {
  const out = {};
  const params = new URLSearchParams(location.search);
  const call = async (name, payload) => {
    const r = await fetch("/api/tools/" + name + "?doc=" + params.get("doc") + "&token=" + params.get("token"),
      { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(payload || {}) });
    return r.json();
  };
  const effects = async () => {
    const value = await call("list_effects", {});
    return (value.effects || []).map((e) => ({ id: e.object_id, type: e.adjustment_type || e.filter_name, params: e.params }));
  };
  const kind = document.getElementById("effectKind");
  if (kind) { kind.value = "adjustment"; kind.dispatchEvent(new Event("change", { bubbles: true })); }
  await new Promise((r) => setTimeout(r, 600));
  const box = document.getElementById("effectParams");
  if (box) box.value = "{}";
  const apply = document.getElementById("effectApply");
  if (apply) apply.click();
  await new Promise((r) => setTimeout(r, 2000));
  out.afterAdd = await effects();
  const row = document.querySelector("#effectsList div");
  if (row) row.click();
  await new Promise((r) => setTimeout(r, 400));
  out.applyLabel = apply ? apply.textContent : null;
  out.paramsBoxFilled = box ? box.value : null;
  if (box) box.value = '{"harmonyProbe": 7}';
  if (apply) apply.click();
  await new Promise((r) => setTimeout(r, 2000));
  out.afterUpdate = await effects();
  const log = document.getElementById("log");
  out.logTail = (log ? log.textContent : "").slice(-160);
  return out;
})()
