const port = Number(process.argv[2] || 8251);
const base = 'http://127.0.0.1:' + port;

async function createDocument(docId, role) {
  const response = await fetch(base + '/api/documents?role=' + role, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ doc_id: docId, width: 120, height: 90 }),
  });
  return response.json();
}

async function httpTool(docId, token, name, args) {
  const response = await fetch(base + '/api/tools/' + name + '?doc=' + docId + '&token=' + token, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify(args),
  });
  return response.json();
}

function wsTool(docId, token, name, args) {
  return new Promise((resolve) => {
    const socket = new WebSocket('ws://127.0.0.1:' + port + '/ws?doc=' + docId + '&token=' + token);
    const finish = (value) => { try { socket.close(); } catch (_) {} resolve(value); };
    socket.addEventListener('open', () => {
      socket.send(JSON.stringify({ type: 'tool', request_id: 1, name: name, arguments: args }));
    });
    socket.addEventListener('message', (event) => {
      try {
        const parsed = JSON.parse(String(event.data));
        if (parsed.request_id === 1) finish(parsed.result || {});
      } catch (_) { /* 非 JSON 帧忽略 ✓ */ }
    });
    setTimeout(() => finish({ ok: null, error_code: 'timeout' }), 5000);
  });
}

(async () => {
  const stamp = Date.now().toString(36);
  const viewer = await createDocument('sec_viewer_' + stamp, 'viewer');
  const editor = await createDocument('sec_editor_' + stamp, 'editor');
  const out = {};

  out.httpViewer = await httpTool(viewer.doc_id || ('sec_viewer_' + stamp), viewer.token, 'create_layer', { layer_id: 'L_http' });
  out.wsViewer = await wsTool(viewer.doc_id || ('sec_viewer_' + stamp), viewer.token, 'create_layer', { layer_id: 'L_ws' });
  out.httpEditor = await httpTool(editor.doc_id || ('sec_editor_' + stamp), editor.token, 'create_layer', { layer_id: 'L_editor' });

  const lines = [
    '① HTTP viewer    ⇒ ' + JSON.stringify({ ok: out.httpViewer.ok, code: out.httpViewer.error_code }),
    '② WS   viewer    ⇒ ' + JSON.stringify({ ok: out.wsViewer.ok, code: out.wsViewer.error_code }) + '   ← 本脚本的重点 ✓',
    '③ HTTP editor    ⇒ ' + JSON.stringify({ ok: out.httpEditor.ok, layer: out.httpEditor.layer_id }),
  ];
  const passed =
    out.httpViewer.ok === false &&
    out.wsViewer.ok === false &&
    out.httpEditor.ok === true;
  for (const line of lines) console.log('  ' + line);
  console.log('  ⇒ ' + (passed ? '通过 ✓' : '失败 ✗'));
  if (!passed) process.exitCode = 1;
  return passed;
})()
