// Rusearch's own pages are out of reach of sites and extensions: node tests/scheme.mjs path\to\rusearch.exe
// Needs Node 22 or later. Uses a data folder and a web server of its own.
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';

const exe = process.argv[2], OURS = 'rusearch://app/', WAS = 'https://search.invalid/';
const sleep = ms => new Promise(r => setTimeout(r, ms));
let good = 0, bad = 0;
const ok = (name, c, more) => { c ? good++ : bad++; console.log(c ? 'ok  ' : 'FAIL', name, c ? '' : JSON.stringify(more) ?? ''); };
const server = http.createServer((q, a) => { a.setHeader('content-type', 'text/html'); a.end(`<!doctype html><title>Page ${q.url}</title>${q.url}`); });
await new Promise(r => server.listen(0, '127.0.0.1', r));
const W = `http://127.0.0.1:${server.address().port}`;
const D = fs.mkdtempSync(path.join(os.tmpdir(), 'rusearch-scheme-')), PORT = 9600 + Math.floor(Math.random() * 90);
// Stands where uBlock Origin is unpacked, so the program loads it by itself. Let into every site, as an ad blocker is.
const X = path.join(D, 'ublock', 'ublock');
fs.mkdirSync(X, { recursive: true });
fs.writeFileSync(path.join(X, 'manifest.json'), JSON.stringify({ manifest_version: 3, name: 'Scheme test', version: '1.0', permissions: ['scripting', 'tabs', 'debugger'], host_permissions: ['<all_urls>'],
  background: { service_worker: 'bg.js' }, content_scripts: [{ matches: ['<all_urls>'], js: ['cs.js'], run_at: 'document_start' }] }));
// Asking for anything keeps the worker from being put to sleep.
fs.writeFileSync(path.join(X, 'bg.js'), 'setInterval(() => chrome.runtime.getPlatformInfo(), 5000)');
fs.writeFileSync(path.join(X, 'cs.js'), `document.documentElement.dataset.cs = 'ran'`);
fs.writeFileSync(path.join(D, 'ublock', 'ublock.sha256'), '7f2eed1dd9ad6e8d50b7dedfd483c476afa4ae7284cf1dac00472f6460eeb50e');
// As a version before the scheme kept them.
fs.writeFileSync(path.join(D, 'settings.json'), JSON.stringify({ 'dns.with': 'system', 'start.home': WAS + 'bookmarks', 'engine.args': [`--remote-debugging-port=${PORT}`] }));
fs.writeFileSync(path.join(D, 'session.json'), JSON.stringify({ wins: [{ rect: [100, 100, 1000, 700], tabs: [{ url: WAS + 'settings', space: 1 }], active: { 1: 0 } }] }));
fs.writeFileSync(path.join(D, 'bookmarks.json'), JSON.stringify([{ url: WAS + 'history', title: 'Old', folder: '', added: 1 }]));

const p = spawn(exe, ['--data', D, '--do', 'yours.settings', W + '/web'], { stdio: 'ignore' });
const all = async () => { try { return await (await fetch(`http://127.0.0.1:${PORT}/json`)).json(); } catch { return []; } };
const wait = async (f, ms = 8000) => { const end = Date.now() + ms; let r; do { r = await f(); if (r) return r; await sleep(150); } while (Date.now() < end); return r; };
const find = (u, ms) => wait(async () => (await all()).find(t => t.url.includes(u)), ms);
const js = async (u, expression) => {
  const t = await find(u);
  if (!t) return { missing: u };
  const w = new WebSocket(t.webSocketDebuggerUrl);
  await new Promise(r => { w.onopen = r; });
  const m = await new Promise(r => { w.onmessage = e => { const m = JSON.parse(e.data); if (m.id === 1) r(m); };
    w.send(JSON.stringify({ id: 1, method: 'Runtime.evaluate', params: { expression, awaitPromise: true, returnByValue: true, userGesture: true } })); setTimeout(() => r({ timeout: true }), 8000); });
  w.close();
  return m.result?.result?.value ?? m;
};
const urls = async () => (await all()).filter(t => t.type === 'page').map(t => t.url);
const kept = () => { try { return JSON.parse(fs.readFileSync(path.join(D, 'settings.json'), 'utf8')); } catch { return {}; } };
// What a page of ours does to change a setting. Anywhere else nobody is to answer.
const set = value => `new Promise(r => { const c = globalThis.chrome?.webview; if (!c) return r('no line'); c.addEventListener('message', e => e.data.id === 'x' && r(e.data.ok ? 'answered' : 'refused'));
  c.postMessage({ do: 'settings.set', id: 'x', key: 'start.with', value: '${value}' }); setTimeout(r, 1200, 'silence'); })`;
const ask = m => js(OURS + 'settings', `new Promise(r => { chrome.webview.addEventListener('message', e => e.data.id === 'y' && r(e.data.ok)); chrome.webview.postMessage({ ...${JSON.stringify(m)}, id: 'y' }); setTimeout(r, 3000); })`);
// In the extension's worker: the tab at an address, and something done with it.
const ext = (u, body) => js('/bg.js', `(async () => { const t = (await chrome.tabs.query({})).find(t => (t.url ?? '').includes('${u}')); if (!t) return 'no such tab'; try { ${body} } catch (e) { return 'refused: ' + e.message; } })()`);
const script = (u, world) => ext(u, `return (await chrome.scripting.executeScript({ target: { tabId: t.id }, world: '${world}', func: () => ${set('newtab')} }))[0].result;`);

ok('the page kept at the old address is the one at the new', await find(OURS + 'settings', 30000) && await find('/web') && (await urls()).filter(u => u.includes('settings')).length === 1, await urls());
ok('with the extension running', await find('/bg.js', 40000) && await wait(async () => await js('/web', 'document.documentElement.dataset.cs') === 'ran'), await urls());
ok('a bookmark and a setting kept that way are read as search://', (await ask({ do: 'bookmarks.list' }))?.rows?.[0]?.url === 'search://history' && (await ask({ do: 'settings.raw' }))?.text?.includes('"search://bookmarks"'), await ask({ do: 'bookmarks.list' }));

ok('the extension scripts a site', await script('/web', 'MAIN') === 'silence' && await script('/web', 'ISOLATED') === 'no line', [await script('/web', 'MAIN'), await script('/web', 'ISOLATED')]);
for (const w of ['MAIN', 'ISOLATED']) { const r = await script(OURS, w); ok(`but not our page, ${w}`, String(r).startsWith('refused'), r); }
await js(OURS + 'settings', 'location.reload(), 1'); await sleep(1500);
ok('nor with a script of its own there', await js(OURS + 'settings', `document.documentElement.dataset.cs ?? 'none'`) === 'none');
const bug = u => ext(u, `await chrome.debugger.attach({ tabId: t.id }, '1.3'); await chrome.debugger.detach({ tabId: t.id }); return 'attached';`);
ok('nor as a debugger, which it is for a site', await bug('/web') === 'attached' && String(await bug(OURS)).startsWith('refused'), [await bug('/web'), await bug(OURS)]);
ok('so nothing changed', kept()['start.with'] === undefined, kept());

// Neither the extension nor a site brings one of our pages up.
await ext('/web', `await chrome.tabs.update(t.id, { url: '${OURS}settings#by-update' }); return 1;`);
await ext('/web', `await chrome.tabs.create({ url: '${OURS}history' }); return 1;`);
const fetched = await js('/bg.js', `Promise.all([{}, { mode: 'no-cors' }].map(o => fetch('${OURS}app.js', o).then(r => r.type + ' ' + r.status, () => 'failed')))`);
await sleep(1500);
ok('the extension opens none', await find('/web', 1) && !(await urls()).some(u => u.includes('by-update') || u.includes(OURS + 'history')), await urls());
ok('and fetches none', String(fetched) === 'failed,failed', fetched);
const part = await js('/web', `Promise.all([new Promise(r => { const s = document.createElement('script'); s.src = '${OURS}app.js'; s.onload = () => r('loaded'); s.onerror = () => r('failed'); document.head.append(s); }),
  fetch('${OURS}app.js').then(() => 'loaded', () => 'failed'), fetch('${OURS}app.js', { mode: 'no-cors' }).then(() => 'loaded', () => 'failed'),
  new Promise(r => { const f = document.createElement('iframe'); f.src = '${OURS}settings'; f.onload = () => { let n; try { n = f.contentDocument?.body?.childElementCount ?? 'hidden'; } catch { n = 'hidden'; } r('frame ' + n); }; document.body.append(f); setTimeout(r, 3000, 'frame nothing'); })])`);
ok('a site gets no part of one', Array.isArray(part) && part.slice(0, 3).every(x => x === 'failed') && !/frame [1-9]/.test(part[3]), part);
await js('/web', `window.open('${OURS}history'), 1`); await js('/web', `open('${OURS}history', '_blank', 'width=300,height=300'), 1`);
await sleep(800); await js('/web', `location.href = '${OURS}settings#by-site', 1`); await sleep(1500);
ok('and opens none', await find('/web', 1) && !(await urls()).some(u => u.includes('by-site') || u.includes(OURS + 'history')), await urls());

ok('the page itself still changes a setting', await js(OURS + 'settings', set('home')) === 'answered' && await wait(() => kept()['start.with'] === 'home'), kept());
await js(OURS + 'settings', `document.querySelector('a[href="/history"]').click(), 1`);
ok('and goes to another of ours', await find(OURS + 'history'), await urls());
// The old address is a site like any other now: no page of ours, and no line.
await js('/web', `location.href = '${WAS}settings', 1`); await sleep(2500);
const old = (await all()).find(t => t.type === 'page' && !t.url.startsWith(OURS) && !t.url.includes('/bg.js'));
ok('the old address is nothing of ours', old && await js(old.url, `document.getElementById('top') ? 'ours' : ${set('newtab')}`) !== 'ours' && kept()['start.with'] === 'home', [old?.url, kept()]);
ok('no crash note', !fs.existsSync(path.join(D, 'crash.txt')));
p.kill(); server.close();
try { fs.rmSync(D, { recursive: true, force: true, maxRetries: 5, retryDelay: 300 }); } catch {}
console.log(`${good} ok, ${bad} failed`);
process.exit(bad ? 1 : 0);
