// Drives the real program: node tests/e2e.mjs path\to\rusearch.exe [settings.json to start from]
// Needs Node 22 or later. Uses a data folder and a web server of its own.
import { execSync, spawn } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';

const [exe, base] = process.argv.slice(2);
const wrap = process.env.E2E_WRAP;                 // a program to run it with, such as Wine
const D = fs.mkdtempSync(path.join(os.tmpdir(), 'rusearch-e2e-'));
const native = p => wrap ? 'Z:' + p.replaceAll('/', '\\') : p;
let ended = 'still running';
const sleep = ms => new Promise(r => setTimeout(r, ms));
let good = 0, bad = 0;
const ok = (name, c, more) => { c ? good++ : bad++; console.log(c ? 'ok  ' : 'FAIL', name, c ? '' : JSON.stringify(more) ?? ''); };

const body = Buffer.alloc(300000, 7);
let gpc = '', adServed = 0;
const server = http.createServer((q, a) => {
  if (q.url === '/file.bin') { a.setHeader('content-disposition', 'attachment; filename=file.bin'); a.setHeader('content-length', body.length); return a.end(body); }
  if (q.url === '/ad.js') { if (q.headers.host.includes('doubleclick')) adServed++; a.setHeader('content-type', 'text/javascript'); return a.end('1'); }
  if (q.headers['sec-gpc']) gpc = q.headers['sec-gpc'];
  const n = q.url.slice(1);
  a.setHeader('content-type', 'text/html');
  a.end(`<!doctype html><title>Page ${n}</title><h1>${n}</h1><a href=/two>two</a> <a id=dl href=/file.bin download>file</a><script>ad = plain = 'waiting'</script>
    <script src="http://plain.test/ad.js" onload="plain='loaded'" onerror="plain='blocked'"></script>
    <script src="http://ad.doubleclick.net/ad.js" onload="ad='loaded'" onerror="ad='blocked'"></script>`);
});
await new Promise(r => server.listen(0, '127.0.0.1', r));
const W = `http://127.0.0.1:${server.address().port}/`;
const PORT = 9300 + Math.floor(Math.random() * 90);

const cfg = { 'dns.with': 'system', 'engine.args': [], 'downloads.folder': native(D), ...(base ? JSON.parse(fs.readFileSync(base, 'utf8')) : {}) };
cfg['engine.args'] = [...cfg['engine.args'], `--remote-debugging-port=${PORT}`,
  // The ad host answers, so an ad that doesn't load was blocked and not just out of reach.
  `--host-resolver-rules="MAP *.doubleclick.net 127.0.0.1:${server.address().port}, MAP plain.test 127.0.0.1:${server.address().port}"`];
fs.writeFileSync(path.join(D, 'settings.json'), JSON.stringify(cfg));

const launch = (...a) => { const all = [exe, '--data', native(D), ...a]; return wrap ? spawn(wrap, all, { stdio: 'ignore' }) : spawn(all[0], all.slice(1), { stdio: 'ignore' }); };
const state = () => { console.log('     the first program:', ended); try { console.log('     ' + fs.readFileSync(path.join(D, 'crash.txt'), 'utf8').trim()); } catch {} try { if (process.platform === 'win32') console.log(execSync(`powershell -NoProfile -ExecutionPolicy Bypass -File "${path.join(import.meta.dirname, 'state.ps1')}"`, { timeout: 30000 }).toString().trimEnd()); } catch (e) { console.log('     no state:', e.message); } };
// Handing over takes a moment. When it takes long the program is stuck or gone, and nothing after it would mean anything.
const tell = (...a) => new Promise(r => { const p = launch(...a); const late = setTimeout(() => { console.log('FAIL the program no longer answers', a.join(' ')); state(); process.exit(1); }, 20000); p.on('exit', () => { clearTimeout(late); r(); }); });
const run = c => tell('--do', c);
const pages = async () => { try { return (await (await fetch(`http://127.0.0.1:${PORT}/json`)).json()).filter(t => t.type === 'page'); } catch { return []; } };
const wait = async (f, ms = 8000) => { const end = Date.now() + ms; let r; do { r = await f(); if (r) return r; await sleep(150); } while (Date.now() < end); return r; };
const page = p => wait(async () => (await pages()).find(t => t.url.includes(p)));
async function js(p, expression) {
  const t = await page(p);
  if (!t) return { missing: p };
  const w = new WebSocket(t.webSocketDebuggerUrl);
  await new Promise(r => { w.onopen = r; });
  const m = await new Promise(r => {
    w.onmessage = e => r(JSON.parse(e.data));
    w.send(JSON.stringify({ id: 1, method: 'Runtime.evaluate', params: { expression, awaitPromise: true, returnByValue: true, userGesture: true } }));
    setTimeout(() => r({ timeout: true }), 6000);
  });
  w.close();
  return m.result?.result?.value ?? m;
}
const ask = m => js('invalid/settings', `new Promise(r => { const id = 'e' + Math.random(); const f = e => { if (e.data.id === id) { chrome.webview.removeEventListener('message', f); r(e.data); } };
  chrome.webview.addEventListener('message', f); chrome.webview.postMessage({ ...${JSON.stringify(m)}, id }); })`);
const tabs = () => { try { return JSON.parse(fs.readFileSync(path.join(D, 'session.json'), 'utf8')).wins.flatMap(w => w.tabs.map(t => t.url)); } catch { return []; } };
const seen = p => js(p, 'document.visibilityState');

let first = launch(W + 'one');
first.on('exit', c => { ended = 'ended with 0x' + (c >>> 0).toString(16); });
let gone = new Promise(r => first.on('exit', r));
ok('opens a page', await wait(() => page('/one'), 30000));
await tell(W + 'two');
ok('a second start hands over to the first', await page('/two'));
ok('the tab in front shows', await wait(async () => await seen('/two') === 'visible'));
ok('the one behind is hidden', await wait(async () => await seen('/one') === 'hidden'));
await run('tabs.previous');
ok('changes tab', await wait(async () => await seen('/one') === 'visible'));
await run('yours.settings');
ok('settings open', await page('invalid/settings'));
await sleep(500);
let r = await ask({ do: 'settings.get' });
const all = r.ok?.settings ?? [];
console.log('    ', all.length, 'settings;', r.ok?.engine, JSON.stringify(r.ok?.about), JSON.stringify(r.ok?.notes));
ok('settings are listed', all.length > 100, r);
const by = r.ok?.about?.memoryBy ?? [];
ok('memory is told by kind of process', ['own', 'browser', 'renderer'].every(k => by.some(p => p.kind === k)) && Math.abs(by.reduce((s, p) => s + p.mb, 0) - r.ok?.about?.memoryMB) <= by.length, r.ok?.about);
const engine = parseInt(r.ok?.engine?.match(/\d+/)?.[0] ?? '0');
r = await ask({ do: 'settings.set', key: 'no.such', value: 1 });
ok('a wrong setting is refused', r.error, r);
const failed = [];
for (const d of all) {
  if (/^(engine|dns)\.|hotkey|fullscreen|folder/i.test(d.key)) continue;
  const v = typeof d.default === 'boolean' ? !d.value : d.options ? d.options.at(-1)[0] : typeof d.default === 'number' ? d.default : undefined;
  if (v === undefined) continue;
  const a = await ask({ do: 'settings.set', key: d.key, value: v });
  if (!('ok' in a)) failed.push([d.key, a]);
}
ok('every switch and choice can be changed while running', !failed.length, failed.slice(0, 4));
r = await ask({ do: 'settings.setRaw', text: JSON.stringify(cfg) });
ok('settings load from text', r.ok, r);
await js('/two', "document.getElementById('dl').click()");
r = await wait(async () => { const x = await ask({ do: 'downloads.list' }); return x.ok?.rows?.[0]?.state === 'done' && x; });
ok('downloads a file', r && fs.existsSync(path.join(D, 'file.bin')) && fs.statSync(path.join(D, 'file.bin')).size === body.length, r);

if (engine >= 119) {
  r = await wait(async () => { const x = await ask({ do: 'settings.get' }); return x.ok?.notes?.['shield.engine']?.startsWith('Running') && x; }, 45000);
  ok('uBlock Origin runs', r, (await ask({ do: 'settings.get' })).ok?.notes);
  console.log('    ', r?.ok?.notes?.['shield.engine'] ?? 'built-in blocker only');
  await sleep(8000);                               // it reads its lists
}
adServed = 0;
await tell(W + 'three');
r = await wait(async () => { const x = await js('/three', '[plain, ad].join()'); return typeof x === 'string' && !x.includes('waiting') && x; });
ok('an ad script is blocked, an ordinary one is not', r === 'loaded,blocked' && !adServed, [r, adServed]);
if (engine >= 119) ok('Global Privacy Control is sent', gpc === '1', gpc);

// Previews. The program only opens one while someone is at the keyboard, so a harmless key is pressed first.
// Windows is asked how long ago it saw anyone, which is what the program goes by.
const key = `Add-Type -Name U -Namespace W -MemberDefinition '[DllImport("user32.dll")] public static extern void keybd_event(byte k, byte s, uint f, System.UIntPtr e); [DllImport("user32.dll")] public static extern bool GetLastInputInfo(ref L l); public struct L { public uint cb; public uint t; }';
  [W.U]::keybd_event(0x7E, 0, 0, [UIntPtr]::Zero); [W.U]::keybd_event(0x7E, 0, 2, [UIntPtr]::Zero); Start-Sleep -Milliseconds 30; $l = New-Object W.U+L; $l.cb = 8; [void][W.U]::GetLastInputInfo([ref]$l); [Environment]::TickCount - $l.t`;
let idle = '';
const press = () => { const out = execSync(wrap ? 'xdotool key shift' : `powershell -NoProfile -EncodedCommand ${Buffer.from(key, 'utf16le').toString('base64')}`).toString().trim(); idle = `last seen ${out} ms before, ${new Date().toISOString()}`; };
async function altClick(p, selector) {
  const { x, y } = JSON.parse(await js(p, `(r => JSON.stringify({ x: r.left + r.width / 2, y: r.top + r.height / 2 }))(document.querySelector('${selector}').getBoundingClientRect())`));
  const w = new WebSocket((await page(p)).webSocketDebuggerUrl);
  await new Promise(r => { w.onopen = r; });
  await js(p, "window.clicks = []; addEventListener('click', e => clicks.push([e.altKey, e.isTrusted, e.composedPath()[0].localName]), { capture: true }); 1");
  press();
  for (const type of ['mousePressed', 'mouseReleased']) w.send(JSON.stringify({ id: 1, method: 'Input.dispatchMouseEvent', params: { type, x, y, button: 'left', clickCount: 1, modifiers: 1 } }));
  await sleep(300); w.close();
}
await tell(W + 'under'); await page('/under'); await sleep(1500);
await js('/under', "document.querySelector('a').href = '/peek'");
await altClick('/under', 'a');
ok('a preview opens over the page', await page('/peek') && await wait(async () => await seen('/peek') === 'visible') && await seen('/under') === 'visible');
if (!(await pages()).some(t => t.url.includes('/peek'))) console.log('     clicks that got past the browser:', JSON.stringify(await js('/under', 'clicks')), idle, new Date().toISOString());
const [inner, outer] = [await js('/peek', 'innerWidth'), await js('/under', 'innerWidth')];
ok('smaller than the page', inner < outer, [inner, outer]);
await sleep(700);
ok('and is not a tab yet', !tabs().includes(W + 'peek'), tabs());
await run('preview.close');
ok('it closes', await wait(async () => !(await pages()).some(t => t.url.includes('/peek'))));
await altClick('/under', 'a'); await page('/peek'); await sleep(600);
await run('preview.open');
ok('it can be kept as a tab, at full size', await wait(async () => tabs().includes(W + 'peek') && await js('/peek', 'innerWidth') === outer), [tabs(), await js('/peek', 'innerWidth'), outer]);

const tall = () => js('/peek', 'innerHeight');
const high = await tall();
r = await ask({ do: 'bookmarks.save', old: null, url: W + 'kept', title: 'Kept', folder: '' });
ok('the first bookmark brings the bookmark bar', r.ok && await wait(async () => await tall() < high), [r, high, await tall()]);
await run('view.bookmarkBar');
ok('which can be hidden', await wait(async () => await tall() === high), [high, await tall()]);

await tell(W + 'four'); await page('/four');
await run('file.closeTab');
ok('closes a tab', await wait(async () => !tabs().includes(W + 'four')));
await run('file.reopen');
ok('brings it back', await wait(async () => tabs().includes(W + 'four')), tabs());
await run('tabs.sleepOthers');
ok('other tabs give up their pages', await wait(async () => (await pages()).length <= 2), await pages());
await sleep(1200);
const before = JSON.stringify(tabs());
await run('file.quit');
ok('quits', await Promise.race([gone.then(() => true), sleep(12000)]));
first = launch(); gone = new Promise(r => first.on('exit', r));
await wait(async () => (await pages()).length, 20000); await sleep(1500);
ok('the session comes back', JSON.stringify(tabs()) === before, [before, tabs()]);
ok('with only the tab in front loaded', (await pages()).length === 1, (await pages()).map(t => t.url));
await run('file.quit'); await Promise.race([gone, sleep(12000)]);
server.close();
try { fs.rmSync(D, { recursive: true, force: true, maxRetries: 5, retryDelay: 300 }); } catch {}
console.log(`${good} ok, ${bad} failed`);
process.exit(bad ? 1 : 0);
