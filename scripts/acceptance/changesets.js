(async () => {
  const out = {};
  const params = new URLSearchParams(location.search);
  const call = async (name, payload) => {
    const r = await fetch("/api/tools/" + name + "?doc=" + params.get("doc") + "&token=" + params.get("token"),
      { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(payload || {}) });
    return r.json();
  };
  const layers = async () => ((await call("list_layers", {})).layers || []).map((l) => l.layer_id);
  out.panelExists = !!document.getElementById("changesetList");
  out.before = (await layers()).length;
  const begin = document.getElementById("changesetBegin");
  if (begin) begin.click();
  await new Promise((r) => setTimeout(r, 1200));
  for (const id of ["CS_one", "CS_two"]) await call("create_layer", { layer_id: id });
  out.mid = (await layers()).length;
  const reload = document.getElementById("changesetReload");
  if (reload) reload.click();
  await new Promise((r) => setTimeout(r, 1500));
  out.rows = document.querySelectorAll("#changesetList .annotation-row").length;
  const abort = document.getElementById("changesetAbort");
  if (abort) abort.click();
  await new Promise((r) => setTimeout(r, 3000));
  const after = await layers();
  out.after = after.length;
  out.goneLayers = !after.includes("CS_one") && !after.includes("CS_two");
  const log = document.getElementById("log");
  out.logTail = (log ? log.textContent : "").slice(-180);
  return out;
})()
