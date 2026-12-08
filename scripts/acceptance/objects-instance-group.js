(async () => {
  const out = {};
  const params = new URLSearchParams(location.search);
  const call = async (name, payload) => {
    const r = await fetch("/api/tools/" + name + "?doc=" + params.get("doc") + "&token=" + params.get("token"),
      { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(payload || {}) });
    return r.json();
  };
  const board = document.getElementById("board");
  const toClient = (x, y) => {
    const rect = board.getBoundingClientRect();
    return { clientX: rect.left + x / (board.width / rect.width), clientY: rect.top + y / (board.height / rect.height) };
  };
  out.panelExists = !!document.getElementById("objectList");
  const brush = document.querySelector('button[data-tool="brush"]');
  if (brush) brush.click();
  await new Promise((r) => setTimeout(r, 500));
  const at = toClient(150, 200);
  board.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, pointerId: 99,
    pointerType: "mouse", isPrimary: true, buttons: 1, clientX: at.clientX, clientY: at.clientY }));
  for (let k = 1; k <= 8; k++) {
    const p = toClient(150 + 40 * k, 200);
    board.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, cancelable: true, pointerId: 99,
      pointerType: "mouse", isPrimary: true, buttons: 1, clientX: p.clientX, clientY: p.clientY }));
    await new Promise((r) => setTimeout(r, 20));
  }
  const up = toClient(470, 200);
  board.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, cancelable: true, pointerId: 99,
    pointerType: "mouse", isPrimary: true, button: 0, clientX: up.clientX, clientY: up.clientY }));
  await new Promise((r) => setTimeout(r, 1500));
  const refresh = document.getElementById("objectRefresh");
  if (refresh) refresh.click();
  await new Promise((r) => setTimeout(r, 1200));
  out.rowsAfterStroke = document.querySelectorAll("#objectList input[type=checkbox]").length;
  const checks = document.querySelectorAll("#objectList input[type=checkbox]");
  if (checks[0]) { checks[0].checked = true; checks[0].dispatchEvent(new Event("change", { bubbles: true })); }
  const inst = document.getElementById("objectInstance");
  if (inst) inst.click();
  await new Promise((r) => setTimeout(r, 1500));
  out.rowsAfterInstance = document.querySelectorAll("#objectList input[type=checkbox]").length;
  const checks2 = document.querySelectorAll("#objectList input[type=checkbox]");
  for (const c of checks2) { c.checked = true; c.dispatchEvent(new Event("change", { bubbles: true })); }
  const group = document.getElementById("objectGroup");
  if (group) group.click();
  await new Promise((r) => setTimeout(r, 1500));
  const listed = await call("list_objects", {});
  const items = listed.objects || listed.items || [];
  out.serverObjects = items.map((it) => it.type || "?");
  out.serverGroups = items.filter((it) => (it.type || "").indexOf("group") >= 0).length;
  const log = document.getElementById("log");
  out.logTail = (log ? log.textContent : "").slice(-220);
  return out;
})()
