(async () => {
  const board = document.getElementById("board");
  const ctx = board.getContext("2d", { willReadFrequently: true });
  const measure = function () {
    const data = ctx.getImageData(0, 0, board.width, board.height).data;
    let hash = 2166136261;
    let ink = 0;
    for (let i = 0; i < data.length; i += 4) {
      const lum = (data[i] * 299 + data[i + 1] * 587 + data[i + 2] * 114) / 1000;
      if (lum < 200) ink += 1;
      hash ^= data[i] + data[i + 1] * 3 + data[i + 2] * 7;
      hash = (hash * 16777619) >>> 0;
    }
    return { hash: hash, inkPixels: ink };
  };
  const started = performance.now();
  let result = measure();
  while (result.inkPixels === 0 && performance.now() - started < 20000) {
    await new Promise(function (r) { setTimeout(r, 250); });
    result = measure();
  }
  result.waitedMs = Math.round(performance.now() - started);
  result.width = board.width;
  result.height = board.height;
  result.medium = (document.getElementById("medium") || {}).value;
  return result;
})()
