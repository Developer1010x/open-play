// Opens the browser page in headless Chrome, types the code and waits for video.
//
// Used by the ignored test `chrome_plays_the_real_stream` in src/browser.rs.
// Usage: node browser_check.mjs <url> <code-file> <work-dir>
// Exit 0 and one JSON line on success. Otherwise exit 1 and the page's text.

import { spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

const [url, codeFile, workDir] = process.argv.slice(2);
const port = 9300 + Math.floor(Math.random() * 500);
const chrome = spawn(
  'google-chrome',
  [
    '--headless=new',
    '--disable-gpu',
    '--ignore-certificate-errors',
    '--autoplay-policy=no-user-gesture-required',
    `--remote-debugging-port=${port}`,
    `--user-data-dir=${path.join(workDir, 'profile')}`,
    '--no-first-run',
    '--no-default-browser-check',
    'about:blank',
  ],
  { stdio: 'ignore' },
);

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function until(what, check, ms) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    try {
      const value = await check();
      if (value) return value;
    } catch (e) { /* not ready yet */ }
    await sleep(250);
  }
  throw new Error(`timed out waiting for ${what}`);
}

let ws;
let page = '';
async function finish(code, text) {
  console.log(text);
  try { ws && ws.close(); } catch (e) { /* closing anyway */ }
  chrome.kill();
  process.exit(code);
}

try {
  const target = await until('Chrome', async () => {
    const list = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
    return list.find((t) => t.type === 'page');
  }, 20000);

  ws = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = reject; });
  let id = 0;
  const waiting = new Map();
  ws.onmessage = (event) => {
    const message = JSON.parse(event.data);
    if (message.id && waiting.has(message.id)) {
      waiting.get(message.id)(message);
      waiting.delete(message.id);
    }
  };
  const call = (method, params = {}) => new Promise((resolve) => {
    const n = ++id;
    waiting.set(n, resolve);
    ws.send(JSON.stringify({ id: n, method, params }));
  });
  const run = async (expression) =>
    (await call('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true }))
      .result?.result?.value;
  page = () => run("document.getElementById('title').textContent + ' | ' + document.getElementById('msg').textContent");

  await call('Page.enable');
  await call('Page.navigate', { url });

  await until('the code box', () => run("!document.getElementById('codeform').hidden"), 60000);
  const code = await until('the code', () => fs.existsSync(codeFile) && fs.readFileSync(codeFile, 'utf8').trim(), 30000);
  await run(`document.getElementById('code').value = '${code.replace(/\D/g, '')}';
             document.getElementById('codeform').requestSubmit(); true`);

  await until('video', () => run(`(() => {
    const v = document.getElementById('video');
    return v.videoWidth > 0 && v.currentTime > 1;
  })()`), 60000);
  const info = await run(`(() => {
    const v = document.getElementById('video');
    return { width: v.videoWidth, height: v.videoHeight, seconds: v.currentTime,
             frames: v.getVideoPlaybackQuality().totalVideoFrames };
  })()`);
  await finish(0, JSON.stringify(info));
} catch (e) {
  let text = '';
  try { text = await page(); } catch (_) { /* no page */ }
  await finish(1, `${e.message}; page says: ${text}`);
}
