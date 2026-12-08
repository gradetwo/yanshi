(() => {
  const out = { steps: [] };
  const body = document.body;
  const click = function (id) { const el = document.getElementById(id); if (el) el.click(); return !!el; };
  out.has = {
    toggleRail: !!document.getElementById("toggleRail"),
    toggleDockers: !!document.getElementById("toggleDockers"),
    toggleZen: !!document.getElementById("toggleZen"),
    workspace: !!document.getElementById("workspace"),
  };
  const before = body.className;
  click("toggleRail");
  out.steps.push({ step: "隐藏左栏", before: before, after: body.className,
                   ok: body.classList.contains("hide-rail") });
  click("toggleRail");
  out.steps.push({ step: "恢复左栏", after: body.className, ok: !body.classList.contains("hide-rail") });
  click("toggleDockers");
  out.steps.push({ step: "隐藏右栏窗口", after: body.className, ok: body.classList.contains("hide-dockers") });
  click("toggleDockers");
  out.steps.push({ step: "恢复右栏窗口", after: body.className, ok: !body.classList.contains("hide-dockers") });
  const select = document.getElementById("workspace");
  if (select) {
    const cards = Array.from(document.querySelectorAll("[data-docker], .docker, details"));
    out.presetOptions = Array.from(select.options).map(function (o) { return o.value; });
    const collapsedBefore = document.querySelectorAll(".collapsed").length;
    select.value = "review";
    select.dispatchEvent(new Event("change", { bubbles: true }));
    const collapsedAfter = document.querySelectorAll(".collapsed").length;
    out.steps.push({ step: "切到 review 预设", collapsedBefore: collapsedBefore,
                     collapsedAfter: collapsedAfter, ok: collapsedAfter !== collapsedBefore || collapsedAfter > 0 });
    select.value = "paint";
    select.dispatchEvent(new Event("change", { bubbles: true }));
    out.steps.push({ step: "切回 paint 预设", collapsed: document.querySelectorAll(".collapsed").length });
  }
  click("toggleZen");
  out.steps.push({ step: "进入全屏画布", after: body.className, ok: body.classList.contains("zen") });
  click("toggleZen");
  out.steps.push({ step: "退出全屏画布", after: body.className, ok: !body.classList.contains("zen") });
  const board = document.getElementById("board") || document.querySelector("canvas");
  if (board) {
    const rect = board.getBoundingClientRect();
    const quick = document.getElementById("quickPanel");
    const hiddenBefore = quick ? getComputedStyle(quick).display : null;
    board.dispatchEvent(new MouseEvent("contextmenu", {
      bubbles: true, cancelable: true, clientX: rect.left + 60, clientY: rect.top + 60, button: 2,
    }));
    out.steps.push({ step: "光标处右键", hiddenBefore: hiddenBefore,
                     displayAfter: quick ? getComputedStyle(quick).display : null,
                     ok: quick ? getComputedStyle(quick).display !== "none" : false });
    out.quickChildren = quick ? Array.from(quick.querySelectorAll("[id]")).map(function (n) { return n.id; }).slice(0, 8) : [];
  }
  out.visible = {
    rail: document.getElementById("toggleRail") ? !body.classList.contains("hide-rail") : null,
    dockers: !body.classList.contains("hide-dockers"),
    zen: body.classList.contains("zen"),
    quickPanel: (function () { const q = document.getElementById("quickPanel"); return q ? getComputedStyle(q).display !== "none" : null; })(),
  };
  out.finalClass = body.className;
  return out;
})()
