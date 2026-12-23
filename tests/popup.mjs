// An extension's popup, from its toolbar icon: node tests/popup.mjs path\to\rusearch.exe
// Needs Node 22 or later. Uses data folders and a web server of its own.
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';

const exe = process.argv[2];
const sleep = ms => new Promise(r => setTimeout(r, ms));
let good = 0, bad = 0;
const ok = (name, c, more) => { c ? good++ : bad++; console.log(c ? 'ok  ' : 'FAIL', name, c ? '' : JSON.stringify(more) ?? ''); };
const server = http.createServer((q, a) => { a.setHeader('content-type', 'text/html'); a.end(`<!doctype html><title>Page ${q.url}</title>${q.url}`); });
await new Promise(r => server.listen(0, '127.0.0.1', r));
const W = `http://127.0.0.1:${server.address().port}`;

// With leave to see addresses and without: what the popup is told about the page under it must not hang on that.
for (const permissions of [['tabs'], []]) {
  const D = fs.mkdtempSync(path.join(os.tmpdir(), 'rusearch-popup-'));
  const PORT = 9500 + Math.floor(Math.random() * 90);
  // Stands where uBlock Origin is unpacked, so the program loads it by itself.
  const X = path.join(D, 'ublock', 'ublock');
  fs.mkdirSync(X, { recursive: true });
  for (const [f, t] of Object.entries({
    'manifest.json': JSON.stringify({ manifest_version: 3, name: 'Popup test', version: '1.0', permissions, action: { default_popup: '/popup.html' }, icons: { 48: 'icon.svg' } }),
    'icon.svg': '<svg xmlns="http://www.w3.org/2000/svg"/>',
    'popup.html': `<!doctype html><title>popup</title><body style="margin:0;width:300px;height:120px"><a id=link target=_blank href="${W}/linked">link</a><script type=module src=popup.js></script>`,
    'popup.js': `const me = (await chrome.tabs.getCurrent()).id, ids = t => t.map(x => x.id === me ? 'popup' : x.id), active = { active: true, currentWindow: true };
      window.got = { here: ids(await chrome.tabs.query({ active: true, windowId: chrome.windows.WINDOW_ID_CURRENT })), promise: ids(await chrome.tabs.query(active)), last: ids(await chrome.tabs.query({ active: true, lastFocusedWindow: true })),
        callback: await new Promise(r => chrome.tabs.query(active, t => r(ids(t)))), url: (await chrome.tabs.query(active))[0]?.url, all: (await chrome.tabs.query({})).length,
        none: (await chrome.tabs.query({ ...active, url: 'https://nowhere.example/*' }).catch(e => 'refused')), 
        // Rusearch's own pages ask for things this way, and are answered.
        talks: await new Promise(r => { if (!chrome.webview) return r('nothing there'); chrome.webview.addEventListener('message', () => r('answered'));
          try { chrome.webview.postMessage({ do: 'settings.get', id: 'x' }); } catch { return r('refused'); } setTimeout(r, 500, 'silence'); }) };`,
  })) fs.writeFileSync(path.join(X, f), t);
  fs.writeFileSync(path.join(D, 'ublock', 'ublock.sha256'), '7f2eed1dd9ad6e8d50b7dedfd483c476afa4ae7284cf1dac00472f6460eeb50e');
  fs.writeFileSync(path.join(D, 'settings.json'), JSON.stringify({ 'dns.with': 'system', 'engine.args': [`--remote-debugging-port=${PORT}`] }));

  const launch = (...a) => spawn(exe, ['--data', D, ...a], { stdio: 'ignore' });
  const run = c => new Promise(r => launch('--do', c).on('exit', r));
  const pages = async () => { try { return (await (await fetch(`http://127.0.0.1:${PORT}/json`)).json()).filter(t => t.type === 'page'); } catch { return []; } };
  const wait = async (f, ms = 8000) => { const end = Date.now() + ms; let r; do { r = await f(); if (r) return r; await sleep(150); } while (Date.now() < end); return r; };
  const page = p => wait(async () => (await pages()).find(t => t.url.includes(p)));
  const js = async (p, expression) => {
    const t = await page(p);
    if (!t) return { missing: p };
    const w = new WebSocket(t.webSocketDebuggerUrl);
    await new Promise(r => { w.onopen = r; });
    const m = await new Promise(r => { w.onmessage = e => r(JSON.parse(e.data)); w.send(JSON.stringify({ id: 1, method: 'Runtime.evaluate', params: { expression, awaitPromise: true, returnByValue: true, userGesture: true } })); setTimeout(() => r({ timeout: true }), 6000); });
    w.close();
    return m.result?.result?.value ?? m;
  };
  const gone = () => wait(async () => (await pages()).length && !(await pages()).some(t => t.url.includes('popup.html')));
  // Opened again at once, it would be taken for the press that closed it.
  const open = async () => { await sleep(500); await run('yours.extension'); return page('popup.html'); };
  const kept = f => { try { return fs.readFileSync(path.join(D, f), 'utf8'); } catch { return ''; } };

  console.log(permissions.length ? 'allowed to see addresses' : 'not allowed to see addresses');
  const first = launch(W + '/behind', W + '/under');
  const ended = new Promise(r => first.on('exit', r));
  ok('opens two pages', await wait(() => page('/under'), 30000) && await page('/behind'));
  await sleep(300); const under = await wait(async () => { const v = await js('/under', 'document.visibilityState'); return typeof v === 'string' && v; });
  // The extension goes in a moment after the first page.
  const popup = await wait(open, 40000);
  ok('the popup opens', popup, (await pages()).map(t => t.url));
  const got = await wait(async () => { const g = await js('popup.html', 'window.got'); return g?.all && g; });
  const tabs = (await js('popup.html', 'chrome.tabs.query({})')) ?? [];
  const opener = tabs.find?.(t => t.title === 'Page /under' || t.url === W + '/under')?.id;
  ok('its page is as large as it asks', await wait(async () => await js('popup.html', '[innerWidth, innerHeight].join()') === '300,120'), await js('popup.html', '[innerWidth, innerHeight].join()'));
  ok('the active tab is the page under it, by promise', under === 'visible' && got?.promise?.length === 1 && got.promise[0] !== 'popup' && (!opener || got.promise[0] === opener), [under, got, opener]);
  ok('and by callback, and in the window last used', String(got?.callback) === String(got?.promise) && String(got?.here) === String(got?.promise) && String(got?.last) === String(got?.promise), got);
  if (permissions.length) ok('with its address', got?.url === W + '/under' && opener, [got, tabs]);
  ok('what else is asked of it still counts', got?.none?.length === 0 && got.all >= 3, got);
  ok('it has no line to the program', got?.talks && got.talks !== 'answered', got);
  await js('popup.html', `chrome.tabs.create({ url: '${W}/made' }), 1`);
  ok('a tab it makes is a tab', await page('/made') && await gone(), (await pages()).map(t => t.url));
  await open(); await js('popup.html', `chrome.tabs.create({ url: 'popup.html?tab' }), 1`);
  const own = await wait(async () => { const g = await js('popup.html?tab', 'window.got'); return g?.talks && g; });
  ok('its own page is a tab too, with no line either', own && own.talks !== 'answered', own);
  await run('file.closeTab');
  ok('which closes as one', await gone(), (await pages()).map(t => t.url));
  await open(); await js('popup.html', `window.open('${W}/opened'), 1`);
  ok('so is a window it opens', await page('/opened') && await gone(), (await pages()).map(t => t.url));
  await open(); await js('popup.html', `document.getElementById('link').click(), 1`);
  ok('and a link to a new one', await page('/linked') && await gone(), (await pages()).map(t => t.url));
  await open(); await js('popup.html', `location.href = 'https://search.invalid/settings', 1`);
  ok("it can't open Rusearch's own pages", await gone() && !(await pages()).some(t => t.url.includes('search.invalid')), (await pages()).map(t => t.url));
  const before = (await pages()).length;
  ok('it opens again', await open());
  await js('popup.html', 'window.close(), 1');
  ok('and closes itself', await gone() && (await pages()).length === before - 0, (await pages()).map(t => t.url));
  await open(); await js('popup.html', `document.body.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true })), 1`);
  ok('Escape closes it', await gone(), (await pages()).map(t => t.url));
  await sleep(2000);
  ok('it is no tab and no visit', kept('session.json').includes('/made') && !kept('session.json').includes('popup.html') && !kept('history.log').includes('popup.html'), kept('session.json'));
  ok('no crash note', !fs.existsSync(path.join(D, 'crash.txt')), kept('crash.txt'));
  await run('file.quit');
  ok('quits', await Promise.race([ended.then(() => true), sleep(12000)]));
  first.kill();
  try { fs.rmSync(D, { recursive: true, force: true, maxRetries: 5, retryDelay: 300 }); } catch {}
}
server.close();
console.log(`${good} ok, ${bad} failed`);
process.exit(bad ? 1 : 0);
