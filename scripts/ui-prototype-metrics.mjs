#!/usr/bin/env node
// Measures the prototype's detail/series rows for each hash using headless Chrome + CDP.
// Usage: node ui-prototype-metrics.mjs <hash> [hash...]
import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

const hashes = process.argv.slice(2);
if (!hashes.length) {
  console.error('usage: ui-prototype-metrics.mjs <hash> [hash...]');
  process.exit(2);
}
const chrome = process.env.CHROME || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
const port = 9300 + Math.floor(Math.random() * 500);
const profile = mkdtempSync(join(tmpdir(), 'velox-metrics-'));
const proto = resolve(new URL('../docs/prototype/ui.html', import.meta.url).pathname);
const child = spawn(chrome, [
  '--headless=new', '--disable-gpu', '--hide-scrollbars', '--no-first-run',
  '--no-default-browser-check', '--allow-file-access-from-files',
  `--remote-debugging-port=${port}`, `--user-data-dir=${profile}`, 'about:blank',
], { stdio: 'ignore' });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function getJson(url, opts) {
  for (let i = 0; i < 80; i++) {
    try { const r = await fetch(url, opts); if (r.ok) return await r.json(); } catch {}
    await sleep(100);
  }
  throw new Error('Chrome did not start');
}
let ws;
try {
  await getJson(`http://127.0.0.1:${port}/json/version`);
  const target = await getJson(`http://127.0.0.1:${port}/json/new?about:blank`, { method: 'PUT' });
  ws = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((res, rej) => { ws.onopen = res; ws.onerror = rej; });
  let nextId = 1;
  const pending = new Map();
  ws.onmessage = (ev) => {
    const msg = JSON.parse(ev.data);
    if (msg.id && pending.has(msg.id)) {
      const { res, rej } = pending.get(msg.id);
      pending.delete(msg.id);
      msg.error ? rej(new Error(JSON.stringify(msg.error))) : res(msg.result);
    }
  };
  const send = (method, params = {}) => new Promise((res, rej) => {
    const id = nextId++;
    pending.set(id, { res, rej });
    ws.send(JSON.stringify({ id, method, params }));
  });
  await send('Page.enable');
  await send('Runtime.enable');
  await send('Emulation.setDeviceMetricsOverride', {
    width: 1700, height: 1600, deviceScaleFactor: 1, mobile: false,
  });
  const result = {};
  for (const hash of hashes) {
    await send('Page.navigate', { url: `file://${proto}?h=${encodeURIComponent(hash)}#${hash}` });
    await sleep(900);
    const evalRes = await send('Runtime.evaluate', {
      expression: `(() => {
        const u = document.querySelector('#stage .ui');
        if (!u) return null;
        const ur = u.getBoundingClientRect();
        const k = ur.width / u.offsetWidth;
        const rel = (el) => {
          if (!el) return null;
          const r = el.getBoundingClientRect();
          const x = (r.left - ur.left) / k, y = (r.top - ur.top) / k;
          const w = r.width / k, h = r.height / k;
          return { x, y, w, h, top: y, bottom: y + h, left: x, right: x + w };
        };
        const q = (s) => rel(u.querySelector(s));
        const play = u.querySelector('.cta .bt') || u.querySelector('.cta');
        return {
          device: u.className,
          lg: q('.lg'), mt: q('.mt'), spec: q('.spec'),
          cta: q('.cta'), play: rel(play), acts: q('.acts'), pst: q('.pst'), seg: q('.seg'), segButton: q('.seg button'),
          back: q('.bk'), ui: rel(u),
        };
      })()`,
      returnByValue: true,
    });
    result[hash] = evalRes.result.value;
  }
  console.log(JSON.stringify(result));
} finally {
  try { ws?.close(); } catch {}
  child.kill('SIGKILL');
  await sleep(100);
  try { rmSync(profile, { recursive: true, force: true }); } catch {}
}
