#!/usr/bin/env node
// Render every frame of a mockup to its own PNG.
//
//   node scripts/design/render-mockup.mjs <mockup.html> <out-dir> [--chrome <path>]
//
// A frame is a `.ph` element inside a `<figure>` whose grid has an id; the
// figure's caption starts with a code such as "1a". Each frame is written as
// `<grid id>-<code>.png` (e.g. home-1a.png). Uses the installed Chrome through
// the DevTools protocol: no npm dependency, no browser download.

import { spawn } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync, existsSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const args = process.argv.slice(2);
const chromeFlag = args.indexOf('--chrome');
const chromeArg = chromeFlag >= 0 ? args.splice(chromeFlag, 2)[1] : undefined;
const [mockup, outDir] = args;
if (!mockup || !outDir) {
  console.error('usage: node scripts/design/render-mockup.mjs <mockup.html> <out-dir> [--chrome <path>]');
  process.exit(1);
}

const CHROME_CANDIDATES = [
  chromeArg,
  process.env.CHROME_PATH,
  'C:/Program Files/Google/Chrome/Application/chrome.exe',
  'C:/Program Files (x86)/Google/Chrome/Application/chrome.exe',
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  '/usr/bin/google-chrome',
  '/usr/bin/chromium',
].filter(Boolean);
const chrome = CHROME_CANDIDATES.find((p) => existsSync(p));
if (!chrome) {
  console.error('Chrome not found; pass --chrome <path> or set CHROME_PATH');
  process.exit(1);
}

const profile = mkdtempSync(join(tmpdir(), 'render-mockup-'));
const proc = spawn(chrome, [
  '--headless=new',
  '--remote-debugging-port=0',
  `--user-data-dir=${profile}`,
  '--hide-scrollbars',
  '--no-first-run',
  'about:blank',
]);

const wsUrl = await new Promise((ok, fail) => {
  let buf = '';
  const timer = setTimeout(() => fail(new Error('Chrome did not start')), 20000);
  proc.stderr.on('data', (d) => {
    buf += d;
    const m = buf.match(/DevTools listening on (ws:\/\/\S+)/);
    if (m) {
      clearTimeout(timer);
      ok(m[1]);
    }
  });
  proc.on('exit', () => fail(new Error(`Chrome exited:\n${buf}`)));
});

const browser = new WebSocket(wsUrl);
await new Promise((ok) => browser.addEventListener('open', ok, { once: true }));
let nextId = 1;
const pending = new Map();
browser.addEventListener('message', (e) => {
  const msg = JSON.parse(e.data);
  if (msg.id && pending.has(msg.id)) {
    const { ok, fail } = pending.get(msg.id);
    pending.delete(msg.id);
    msg.error ? fail(new Error(JSON.stringify(msg.error))) : ok(msg.result);
  }
});
const send = (method, params = {}, sessionId) =>
  new Promise((ok, fail) => {
    const id = nextId++;
    pending.set(id, { ok, fail });
    browser.send(JSON.stringify({ id, method, params, sessionId }));
  });

try {
  const { targetId } = await send('Target.createTarget', { url: 'about:blank' });
  const { sessionId } = await send('Target.attachToTarget', { targetId, flatten: true });
  const page = (method, params) => send(method, params, sessionId);

  await page('Emulation.setDeviceMetricsOverride', {
    width: 1400,
    height: 1000,
    deviceScaleFactor: 2,
    mobile: false,
  });
  await page('Page.enable');
  await page('Page.navigate', { url: pathToFileURL(resolve(mockup)).href });

  const evaluate = async (expression) => {
    const { result, exceptionDetails } = await page('Runtime.evaluate', {
      expression,
      awaitPromise: true,
      returnByValue: true,
    });
    if (exceptionDetails) throw new Error(JSON.stringify(exceptionDetails));
    return result.value;
  };

  // Wait for the page script, web fonts and icon fonts.
  await evaluate(`new Promise((ok) => {
    const done = () => document.fonts.ready.then(() => setTimeout(ok, 1500));
    document.readyState === 'complete' ? done() : addEventListener('load', done);
  })`);

  const frames = await evaluate(`[...document.querySelectorAll('.grid[id] > figure')].map((fig) => {
    const grid = fig.parentElement.id;
    const caption = (fig.querySelector('figcaption b')?.textContent ?? '').trim();
    const code = caption.match(/^\\d+[a-z]/)?.[0];
    const ph = fig.querySelector('.ph');
    if (!code || !ph) return null;
    const r = ph.getBoundingClientRect();
    return { name: grid + '-' + code, caption, x: r.x + scrollX, y: r.y + scrollY, width: r.width, height: r.height };
  }).filter(Boolean)`);

  if (frames.length === 0) throw new Error('no frames found (.grid[id] > figure .ph with a coded caption)');

  const { contentSize } = await page('Page.getLayoutMetrics');
  mkdirSync(outDir, { recursive: true });
  const index = [];
  for (const f of frames) {
    const { data } = await page('Page.captureScreenshot', {
      format: 'png',
      captureBeyondViewport: true,
      clip: { x: f.x, y: f.y, width: f.width, height: f.height, scale: 1 },
    });
    writeFileSync(join(outDir, `${f.name}.png`), Buffer.from(data, 'base64'));
    index.push({ frame: f.name, caption: f.caption });
  }
  writeFileSync(join(outDir, 'index.json'), JSON.stringify(index, null, 2) + '\n');
  console.log(`rendered ${frames.length} frames to ${outDir} (page ${Math.round(contentSize.height)} px tall)`);
} finally {
  browser.close();
  proc.kill();
  await new Promise((ok) => setTimeout(ok, 300));
  rmSync(profile, { recursive: true, force: true });
}
