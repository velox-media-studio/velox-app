#!/usr/bin/env node
// Generates Debug-only sample artwork from the approved prototype SVG generators.
import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import { execFileSync } from 'node:child_process';
import vm from 'node:vm';

const root = path.resolve(import.meta.dirname, '../../..');
const html = fs.readFileSync(path.join(root, 'docs/prototype/ui.html'), 'utf8');
const script = html.match(/<script>([\s\S]*)<\/script>/)[1];
const start = script.indexOf('const W=1600');
const end = script.indexOf('\nlet css=');
const mStart = script.indexOf('const M={');
const mEnd = script.indexOf('\nconst I={');
const ctx = vm.createContext({});
vm.runInContext(script.slice(start, end) + script.slice(mStart, mEnd) + '\nthis.__out={A,M};', ctx);
const { A, M } = ctx.__out;

const outRoot = path.join(root, 'apps/apple/DebugAssets/SampleAssets.xcassets');
fs.rmSync(outRoot, { recursive: true, force: true });
fs.mkdirSync(outRoot, { recursive: true });
fs.writeFileSync(path.join(outRoot, 'Contents.json'), JSON.stringify({ info: { author: 'xcode', version: 1 } }, null, 2));

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'velox-art-'));
const chromium = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const ids = Object.keys(A);

function chromeShot(htmlPath, png, w, h, transparent = false) {
  const args = ['--headless=new', '--disable-gpu', '--hide-scrollbars', '--no-sandbox', '--force-device-scale-factor=1', `--window-size=${w},${h}`, `--screenshot=${png}`];
  if (transparent) args.push('--default-background-color=00000000');
  args.push('file://' + htmlPath);
  execFileSync(chromium, args, { stdio: ['ignore', 'ignore', 'pipe'] });
}

for (const id of ids) {
  const [defs, body] = A[id]();
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="1600" height="1000" viewBox="0 0 1600 1000"><defs>${defs}</defs>${body}</svg>`;
  const htmlPath = path.join(tmp, `${id}.html`);
  fs.writeFileSync(htmlPath, `<!doctype html><style>html,body{margin:0;background:#000}svg{display:block}</style>${svg}`);
  const png = path.join(tmp, `${id}.png`);
  chromeShot(htmlPath, png, 1600, 1000);
  const setDir = path.join(outRoot, `art_${id}.imageset`);
  fs.mkdirSync(setDir, { recursive: true });
  execFileSync('/opt/homebrew/bin/ffmpeg', ['-y', '-loglevel', 'error', '-i', png, '-q:v', '6', '-f', 'image2', path.join(setDir, `art_${id}.jpg`)]);
  fs.writeFileSync(path.join(setDir, 'Contents.json'), JSON.stringify({ images: [{ filename: `art_${id}.jpg`, idiom: 'universal' }], info: { author: 'xcode', version: 1 } }, null, 2));
}

// Title logo images (two samples have artwork logos; the rest use system type).
const logoIds = ['fog', 'lantern'];
for (const id of logoIds) {
  const m = M[id];
  const font = m.f === 'serif' ? 'Songti SC' : m.f === 'kai' ? 'Kaiti SC' : 'PingFang SC';
  const size = 150;
  const chars = [...m.t].length;
  const w = Math.round(size * chars * 1.08 + 40);
  const h = Math.round(size * 1.42);
  const color = m.lc || m.c;
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}"><text x="20" y="${Math.round(size * 1.02)}" font-family="${font}" font-size="${size}" font-weight="${m.w || 700}" letter-spacing="3" fill="${color}">${m.t}</text></svg>`;
  const htmlPath = path.join(tmp, `title-${id}.html`);
  fs.writeFileSync(htmlPath, `<!doctype html><style>html,body{margin:0;background:transparent}svg{display:block}</style>${svg}`);
  const png = path.join(tmp, `title-${id}.png`);
  chromeShot(htmlPath, png, w, h, true);
  const setDir = path.join(outRoot, `title_${id}.imageset`);
  fs.mkdirSync(setDir, { recursive: true });
  execFileSync('python3', ['-c', `
from PIL import Image
im=Image.open(${JSON.stringify(png)}).convert('RGBA')
bb=im.getbbox()
im=im.crop(bb)
pad=8
out=Image.new('RGBA',(im.width+pad*2,im.height+pad*2),(0,0,0,0))
out.alpha_composite(im,(pad,pad))
out.save(${JSON.stringify(path.join(setDir, `title_${id}.png`))})
`]);
  fs.writeFileSync(path.join(setDir, 'Contents.json'), JSON.stringify({ images: [{ filename: `title_${id}.png`, idiom: 'universal' }], info: { author: 'xcode', version: 1 } }, null, 2));
}
fs.rmSync(tmp, { recursive: true, force: true });
const total = execFileSync('du', ['-sk', outRoot], { encoding: 'utf8' }).trim();
console.log(`generated ${ids.length} artworks + ${logoIds.length} logos, ${total}`);
