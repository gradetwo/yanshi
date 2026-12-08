(async () => {
  const out = {};
  const buttons = Array.from(document.querySelectorAll("#tools button[data-tool]"));
  out.toolButtons = buttons.length;
  const empty = buttons.filter((b) => {
    const svg = b.querySelector("svg");
    return !svg || svg.children.length === 0;
  }).map((b) => b.dataset.tool);
  out.emptyButtons = empty;
  const withKey = buttons.filter((b) => /\([A-Z]\)/.test(b.getAttribute("title") || ""));
  out.withShortcutInTitle = withKey.length;
  const annotate = document.querySelector('#tools button[data-tool="annotate"]');
  out.annotateTitle = annotate ? annotate.getAttribute("title") : null;
  out.annotateHasShape = annotate ? annotate.querySelectorAll("svg *").length : 0;
  const before = document.querySelector('#tools button[aria-pressed="true"]');
  out.activeBefore = before ? before.dataset.tool : null;
  window.dispatchEvent(new KeyboardEvent("keydown", { key: "n", code: "KeyN", bubbles: true }));
  await new Promise((r) => setTimeout(r, 600));
  const after = document.querySelector('#tools button[aria-pressed="true"]');
  out.activeAfter = after ? after.dataset.tool : null;
  return out;
})()
