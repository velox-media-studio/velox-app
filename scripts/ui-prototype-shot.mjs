#!/usr/bin/env node
// Screenshots the device screen of docs/prototype/ui.html at a given hash using
// headless Chrome + CDP. Usage: node ui-prototype-shot.mjs <hash> <out.png>
import { spawn } from 'node:child_process';
import { writeFileSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

const [, , hash, out] = process.argv;
if (!hash || !out) {
  console.error('usage: ui-prototype-shot.mjs <hash> <out.png>');
  process.exit(2);
}
const chrome = process.env.CHROME || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
const port = 9300 + Math.floor(Math.random() * 500);
const profile = mkdtempSync(join(tmpdir(), 'velox-chrome-'));
const proto = resolve(new URL('../docs/prototype/ui.html', import.meta.url).pathname);
const child = spawn(chrome, [
  '--headless=new', '--disable-gpu', '--hide-scrollbars', '--no-first-run',
  '--no-default-browser-check', '--allow-file-access-from-files',
  `--remote-debugging-port=${port}`, `--user-data-dir=${profile}`, 'about:blank',
], { stdio: 'ignore' });

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function getJson(url, opts) {
  for (let i = 0; i < 60; i++) {
    try { const r = await fetch(url, opts); if (r.ok) return await r.json(); } catch {}
    await sleep(150);
  }
  throw new Error('Chrome did not start: ' + url);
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
  const url = `file://${proto}#${hash}`;
  await send('Page.navigate', { url });
  await sleep(1200);
  const evalRes = await send('Runtime.evaluate', {
    expression: `(() => {
      const ui = document.querySelector('#stage .ui');
      if (!ui) return null;
      const r = ui.getBoundingClientRect();
      return { x: r.left, y: r.top + window.scrollY, width: r.width, height: r.height };
    })()`,
    returnByValue: true,
  });
  const clip = evalRes.result.value;
  if (!clip) throw new Error('prototype screen not found for #' + hash);
  const shot = await send('Page.captureScreenshot', {
    format: 'png',
    captureBeyondViewport: true,
    clip: { x: clip.x, y: clip.y, width: clip.width, height: clip.height, scale: 1 },
  });
  writeFileSync(out, Buffer.from(shot.data, 'base64'));
  console.log(`prototype ${hash} -> ${out} (${Math.round(clip.width)}x${Math.round(clip.height)})`);
} finally {
  try { ws?.close(); } catch {}
  child.kill('SIGKILL');
  await sleep(100);
  try { rmSync(profile, { recursive: true, force: true }); } catch {}
}
