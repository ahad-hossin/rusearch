// Turns blocking off and on in a hurry, and sees that what is chosen in the end is what runs.
// node tests/switch.mjs path/to/rusearch.exe [rounds]
import http from 'http'; import fs from 'fs'; import os from 'os'; import path from 'path'; import { spawn } from 'child_process';
const [, , exe, rounds = '20'] = process.argv;
const sleep = ms => new Promise(r => setTimeout(r, ms));
const server = http.createServer((q, r) => { r.setHeader('content-type', 'text/html'); r.end('<!doctype html><title>page</title><p>hello'); });
await new Promise(r => server.listen(0, '127.0.0.1', r));
const D = fs.mkdtempSync(path.join(os.tmpdir(), 'rs-switch-')), PORT = 9700 + Math.floor(Math.random() * 90);
fs.writeFileSync(path.join(D, 'settings.json'), JSON.stringify({ 'dns.with': 'system', 'engine.args': [`--remote-debugging-port=${PORT}`] }));
const TRACE = path.join(D, 'trace.txt');
const launch = (...a) => spawn(exe, ['--data', D, ...a], { stdio: 'ignore', env: { ...process.env, RUSEARCH_TRACE: TRACE } });
const all = async () => { try { return await (await fetch(`http://127.0.0.1:${PORT}/json`)).json(); } catch { return []; } };
const wait = async (f, ms) => { const end = Date.now() + ms; let r; do { r = await f(); if (r) return r; await sleep(200); } while (Date.now() < end); return r; };
launch(`http://127.0.0.1:${server.address().port}/`);
if (!await wait(async () => (await all()).find(t => t.title === 'page'), 60000)) { console.log('FAIL no page'); process.exit(1); }
launch('--do', 'yours.settings');
const t = await wait(async () => (await all()).find(t => t.url.includes('invalid/settings')), 20000);
const w = new WebSocket(t.webSocketDebuggerUrl); await new Promise(r => { w.onopen = r; });
let n = 0; const back = new Map(); w.onmessage = e => { const m = JSON.parse(e.data); back.get(m.id)?.(m.result?.result?.value); };
const js = expression => new Promise(r => { back.set(++n, r); w.send(JSON.stringify({ id: n, method: 'Runtime.evaluate', params: { expression, returnByValue: true, awaitPromise: true } })); setTimeout(r, 5000); });
const ask = m => js(`new Promise(r => { const id = 'e' + Math.random(); const f = e => { if (e.data.id === id) { chrome.webview.removeEventListener('message', f); r(e.data); } };
  chrome.webview.addEventListener('message', f); chrome.webview.postMessage({ ...${JSON.stringify(m)}, id }); })`);
await sleep(1500);
const set = (key, value) => ask({ do: 'settings.set', key, value });
const note = async () => (await ask({ do: 'settings.get' }))?.ok?.notes?.['shield.engine'] ?? '';
// What Chromium itself says is running: the original has a background page, Lite a worker.
const running = async () => { const a = (await all()).map(t => t.url); return (a.some(u => /^chrome-extension:.*\/background\.html/.test(u)) ? 'original ' : '') + (a.some(u => /^chrome-extension:.*\/js\/background\.js/.test(u)) ? 'lite' : ''); };
const steady = async f => await f() && (await sleep(1500), await f());   // And stays so.
let bad = 0;
for (let i = 0; i < +rounds; i++) {
  const steps = [], from = fs.statSync(TRACE).size;
  for (let k = 0; k < 6; k++) {
    const s = Math.random() < 0.5 ? ['shield.on', k % 2 === 1] : ['shield.engine', ['ublock', 'builtin', 'both'][Math.floor(Math.random() * 3)]];
    await set(...s); const gap = [0, 0, 30, 150, 600][Math.floor(Math.random() * 5)]; await sleep(gap); steps.push(s.join('=') + '+' + gap);
  }
  const off = i % 3 === 2;
  await set('shield.engine', off ? 'builtin' : 'ublock'); await set('shield.on', true);
  const t0 = Date.now();
  const ok = off ? await wait(() => steady(async () => !await note() && !await running()), 25000) : await wait(() => steady(async () => (await note()).startsWith('Running: uBlock Origin 1') && await running() === 'original '), 25000);
  // What follows a wrong turn is more of the same: this shows how it came about.
  if (!ok && !bad++) console.log(fs.readFileSync(TRACE).subarray(from).toString());
  console.log(ok ? 'ok  ' : 'FAIL', off ? 'ours alone' : 'uBlock Origin', `after ${Date.now() - t0} ms`, ok ? '' : JSON.stringify([await note(), (await all()).map(t => t.type + ' ' + t.url.slice(0, 80)), steps]));
}
console.log(`     ${bad} of ${rounds} went wrong`);
launch('--do', 'file.quit'); await sleep(1500); server.close(); process.exit(bad ? 1 : 0);
