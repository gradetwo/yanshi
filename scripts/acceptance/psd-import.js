(() => {
  const input = document.getElementById("importFile");
  const logEl = document.getElementById("log");
  return {
    accept: input ? input.getAttribute("accept") : null,
    logTail: (logEl ? logEl.textContent : "").slice(-240),
  };
})()
