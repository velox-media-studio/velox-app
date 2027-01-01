#!/usr/bin/env node
// Captures one prototype state at device resolution using headless Chrome.
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn } from 'node:child_process';

const args = Object.fromEntries(process.argv.slice(2).map((arg, i, all) => arg.startsWith('--') ? [arg.slice(2), all[i + 1]] : null).filter(Boolean));
const out = args.output;
const hash = args.hash ?? '#detail//phone/dark';
const width = Number(args.width ?? 393);
const height = Number(args.height ?? 852);
const scale = Number(args.scale ?? 3);
const root = path.resolve(import.meta.dirname, '../../..');
const chrome = '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
const profile = fs.mkdtempSync(path.join(os.tmpdir(), 'velox-proto-'));
const child = spawn(chrome, [
  '--headless=new', '--disable-gpu', '--no-sandbox', '--hide-scrollbars',
  '--remote-debugging-port=0', `--user-data-dir=${profile}`, '--window-size=1600,1400', 'about:blank'
], { stdio: 'ignore' });

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
async function waitForFile(file, timeout = 15000) {
  const start = Date.now();
  while (!fs.existsSync(file)) {
    if (Date.now() - start > timeout) throw new Error('Chrome did not start');
    await sleep(50);
  }
}

try {
  const portFile = path.join(profile, 'DevToolsActivePort');
  await waitForFile(portFile);
  const port = fs.readFileSync(portFile, 'utf8').split('\n')[0].trim();
  await sleep(300);
  const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  const page = targets.find((t) => t.type === 'page');
  if (!page) throw new Error('No page target');
  const ws = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = reject; });
  let nextId = 1;
  const pending = new Map();
  const events = new Map();
  ws.onmessage = (event) => {
    const msg = JSON.parse(event.data);
    if (msg.id && pending.has(msg.id)) {
      const { resolve, reject } = pending.get(msg.id);
      pending.delete(msg.id);
      msg.error ? reject(new Error(msg.error.message)) : resolve(msg.result);
    } else if (msg.method && events.has(msg.method)) {
      for (const fn of events.get(msg.method)) fn(msg.params);
      events.delete(msg.method);
    }
  };
  const send = (method, params = {}) => new Promise((resolve, reject) => {
    const id = nextId++;
    pending.set(id, { resolve, reject });
    ws.send(JSON.stringify({ id, method, params }));
  });
  const once = (method) => new Promise((resolve) => {
    const list = events.get(method) ?? [];
    list.push(resolve);
    events.set(method, list);
  });
  await send('Page.enable');
  await send('Runtime.enable');
  await send('Emulation.setDeviceMetricsOverride', { width: 1600, height: 1400, deviceScaleFactor: 1, mobile: false });
  const loaded = once('Page.loadEventFired');
  await send('Page.navigate', { url: `file://${root}/docs/prototype/ui.html${hash}` });
  await loaded;
  await sleep(450);
  const js = `(() => {
    const style = document.createElement('style');
    style.textContent = '*{animation:none!important;transition:none!important} body{margin:0!important;overflow:hidden!important} body > *:not(main){display:none!important} main > *:not(#stage){display:none!important} main{margin:0!important;padding:0!important;display:block!important} #stage{display:block!important;padding:0!important;margin:0!important;min-height:0!important;width:max-content!important;height:max-content!important} #stage .dev{box-shadow:none!important;border-radius:0!important} #stage .dev .ui{transform:none!important}';
    document.head.appendChild(style);
    document.getElementById('stage').style.setProperty('--s', '1');
    const ui = document.querySelector('#stage .ui');
    const rect = ui.getBoundingClientRect();
    return JSON.stringify({ x: rect.x, y: rect.y, width: rect.width, height: rect.height });
  })()`;
  const evaluated = await send('Runtime.evaluate', { expression: js, returnByValue: true });
  const rect = JSON.parse(evaluated.result.value);
  await sleep(120);
  const shot = await send('Page.captureScreenshot', {
    format: 'png',
    captureBeyondViewport: true,
    clip: { x: rect.x, y: rect.y, width: rect.width, height: rect.height, scale }
  });
  fs.mkdirSync(path.dirname(out), { recursive: true });
  fs.writeFileSync(out, Buffer.from(shot.data, 'base64'));
  ws.close();
} finally {
  child.kill('SIGKILL');
  try { fs.rmSync(profile, { recursive: true, force: true, maxRetries: 3, retryDelay: 100 }); } catch {}
}
