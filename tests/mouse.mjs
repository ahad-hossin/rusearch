// Presses the browser's own buttons with a real pointer: node tests/mouse.mjs path\to\rusearch.exe [folder for pictures] [settings.json]
// Takes over the pointer and keyboard while it runs.
import { execSync, spawn } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';

const [exe, shots, base] = process.argv.slice(2);
const wrap = process.env.E2E_WRAP;                 // Wine, with xdotool to point with
const D = fs.mkdtempSync(path.join(os.tmpdir(), 'rusearch-mouse-'));
if (shots) fs.mkdirSync(shots, { recursive: true });
const native = p => wrap ? 'Z:' + p.replaceAll('/', '\\') : p;
const sleep = ms => new Promise(r => setTimeout(r, ms));
let good = 0, bad = 0;
const ok = (name, c, more) => { c ? good++ : bad++; console.log(c ? 'ok  ' : 'FAIL', name, c ? '' : JSON.stringify(more) ?? ''); };
const wait = async (f, ms = 8000) => { const end = Date.now() + ms; let r; do { r = await f(); if (r) return r; await sleep(150); } while (Date.now() < end); return r; };

const server = http.createServer((q, a) => {
  const n = q.url.slice(1);
  a.setHeader('content-type', 'text/html');
  a.end(`<!doctype html><title>Page ${n}</title><body style="font:16px/1.6 sans-serif;max-width:600px;margin:40px auto"><h1>${n}</h1><p>Something to <a href="/peek">look at</a>.</p>${'<p>The path leaves the harbour and climbs quickly.</p>'.repeat(8)}`);
});
await new Promise(r => server.listen(0, '127.0.0.1', r));
const W = `http://127.0.0.1:${server.address().port}/`, PORT = 9300 + Math.floor(Math.random() * 90);
const cfg = { 'dns.with': 'system', 'engine.args': [], ...(base ? JSON.parse(fs.readFileSync(base, 'utf8')) : {}) };
cfg['engine.args'] = [...cfg['engine.args'], `--remote-debugging-port=${PORT}`];
fs.writeFileSync(path.join(D, 'settings.json'), JSON.stringify(cfg));

const launch = (...a) => { const all = [exe, '--data', native(D), ...a]; return wrap ? spawn(wrap, all, { stdio: 'ignore' }) : spawn(all[0], all.slice(1), { stdio: 'ignore' }); };
const run = c => new Promise(r => launch('--do', c).on('exit', r));
const pages = async () => { try { return (await (await fetch(`http://127.0.0.1:${PORT}/json`)).json()).filter(t => t.type === 'page'); } catch { return []; } };
const page = p => wait(async () => (await pages()).find(t => t.url.endsWith(p)), 20000);
async function js(p, expression) {
  const t = await page(p);
  if (!t) return { missing: p };
  const w = new WebSocket(t.webSocketDebuggerUrl);
  await new Promise(r => { w.onopen = r; });
  const m = await new Promise(r => { w.onmessage = e => r(JSON.parse(e.data)); w.send(JSON.stringify({ id: 1, method: 'Runtime.evaluate', params: { expression, returnByValue: true } })); setTimeout(() => r({ timeout: true }), 5000); });
  w.close();
  return m.result?.result?.value ?? m;
}
const seen = async p => (await pages()).some(t => t.url.endsWith(p)) && await js(p, 'document.visibilityState') === 'visible';
const tabs = () => { try { return JSON.parse(fs.readFileSync(path.join(D, 'session.json'), 'utf8')).wins.flatMap(w => w.tabs.map(t => t.url.replace(W, ''))); } catch { return []; } };

// ---- the pointer

let point;
if (wrap) {
  const x = c => execSync('xdotool ' + c).toString();
  point = {
    async size() { const id = x('search --onlyvisible --class rusearch').trim().split('\n')[0]; const g = x('getwindowgeometry ' + id); const [, w, h] = g.match(/(\d+)x(\d+)/); const [, l, t] = g.match(/Position: (-?\d+),(-?\d+)/); return [w, h, l, t].map(Number); },
    async move(a, b) { x(`mousemove ${a} ${b}`); }, async click(alt) { x(alt ? 'keydown alt click 1 keyup alt' : 'click 1'); },
    async type(t) { x(`type ${t}`); x('key Return'); }, async key() { x('key Escape'); },
    async shot(n) { execSync(`import -window root ${shots}/${n}.png`); },
  };
} else {
  // One PowerShell for the whole run; starting it takes a second each time.
  const ps = spawn('powershell', ['-NoProfile', '-Command', '-'], { stdio: ['pipe', 'pipe', 'inherit'] });
  let got = '', next;
  ps.stdout.on('data', d => { got += d; const m = got.match(/([\s\S]*?)<<done>>\r?\n/); if (m) { got = got.slice(m[0].length); next?.(m[1].trim()); } });
  const say = c => new Promise(r => { next = r; ps.stdin.write(c + '; "<<done>>"\n'); });
  await say(`Add-Type -AssemblyName System.Windows.Forms, System.Drawing; Add-Type 'using System;using System.Text;using System.Runtime.InteropServices;public struct R{public int l,t,r,b;}public class U{
[DllImport("user32.dll")]public static extern bool SetProcessDPIAware();[DllImport("user32.dll",CharSet=CharSet.Unicode)]public static extern IntPtr FindWindow(string c,string n);[DllImport("user32.dll")]public static extern bool GetClientRect(IntPtr h,out R r);[DllImport("user32.dll")]public static extern bool ClientToScreen(IntPtr h,ref R r);[DllImport("user32.dll")]public static extern bool SetCursorPos(int x,int y);[DllImport("user32.dll")]public static extern void mouse_event(uint f,int x,int y,uint d,IntPtr e);[DllImport("user32.dll")]public static extern void keybd_event(byte k,byte s,uint f,IntPtr e);}'.Replace("\`n",""); [void][U]::SetProcessDPIAware()`.replace(/\n/g, ' '));
  point = {
    async size() { return (await say(`$h=[U]::FindWindow('Rusearch',[NullString]::Value); $r=New-Object R; $o=New-Object R; [void][U]::GetClientRect($h,[ref]$r); [void][U]::ClientToScreen($h,[ref]$o); "$($r.r) $($r.b) $($o.l) $($o.t)"`)).split(' ').map(Number); },
    async move(a, b) { await say(`[void][U]::SetCursorPos(${a},${b}); [U]::mouse_event(1,1,0,0,0); [U]::mouse_event(1,-1,0,0,0)`); },
    async click(alt) { await say(`${alt ? '[U]::keybd_event(18,0,0,0);' : ''} [U]::mouse_event(2,0,0,0,0); Start-Sleep -Milliseconds 40; [U]::mouse_event(4,0,0,0,0); ${alt ? '[U]::keybd_event(18,0,2,0)' : ''}`); },
    async type(t) { await say(`[Windows.Forms.SendKeys]::SendWait('${t}{ENTER}')`); }, async key() { await say(`[Windows.Forms.SendKeys]::SendWait('{ESC}')`); },
    async shot(n) { await say(`$s=[Windows.Forms.SystemInformation]::VirtualScreen; $b=New-Object Drawing.Bitmap $s.Width,$s.Height; $g=[Drawing.Graphics]::FromImage($b); $g.CopyFromScreen($s.Left,$s.Top,0,0,$b.Size); $b.Save('${path.resolve(shots)}\\${n}.png'); $g.Dispose(); $b.Dispose()`); },
  };
}
const shot = async n => { if (shots) try { await point.shot(n); } catch (e) { console.log('no picture', n, String(e).slice(0, 200)); } };

// ---- what is where, at 100%: the defaults in settings.rs

const first = launch(W + 'a0'); const gone = new Promise(r => first.on('exit', r));
await page('a0'); await sleep(2500);
const [w, h, l, t] = await point.size();
console.log(`     window ${w} x ${h} at ${l}, ${t}`);
const press = async (x, y, alt) => { await point.move(l + x, t + y); await sleep(150); await point.click(alt); };
const row = i => 36 + 14 + 31 * i, bar = 18;
const AT = { back: [22, bar], forward: [50, bar], reload: [78, bar], address: [(208 + w) / 2 | 0, bar], settings: [22, h - 22], downloads: [50, h - 22], max: [w - 63, bar], min: [w - 105, bar] };

for (const count of [1, 8]) {
  const n = `with ${count} tab${count > 1 ? 's' : ''}: `, last = 'a' + (count - 1);
  for (let i = tabs().length || 1; i < count; i++) { await press(100, row(i)); await sleep(350); await point.type(W + 'a' + i); await page('a' + i); await sleep(250); }
  ok(n + 'New tab', await wait(() => tabs().length === count), tabs());
  await shot(count + '-tabs');
  await js(last, 'window.mark = 1'); await press(...AT.reload);
  ok(n + 'Reload', await wait(async () => await js(last, 'typeof mark') === 'undefined'));
  await sleep(400); await press(...AT.address); await sleep(400); await shot(count + '-address'); await point.type(W + 'b');
  ok(n + 'the address', await wait(() => tabs().includes('b')), tabs());
  await sleep(500); await press(...AT.back);
  ok(n + 'Back', await wait(() => tabs().includes(last)), tabs());
  await sleep(500); await press(...AT.forward);
  ok(n + 'Forward', await wait(() => tabs().includes('b')), tabs());
  await sleep(500); await press(...AT.back); await wait(() => tabs().includes(last));
  const lost = [];
  for (let i = 0; i < count; i++) await js('a' + i, 'window.mark = 1');
  for (let i = 0; i < count; i++) { await press(100, row(i)); if (!await wait(() => seen('a' + i), 5000)) lost.push(['not shown', i]); else if (await js('a' + i, 'typeof mark') !== 'number') lost.push(['reloaded', i]); }
  ok(n + 'every tab comes up, none reloads', !lost.length, lost);
  await press(100, row(count)); await sleep(350); await point.type(W + 'c'); await page('/c'); await sleep(500);
  await point.move(l + 100, t + row(count)); await sleep(300); await press(190, row(count));
  ok(n + 'closing a tab', await wait(() => !tabs().includes('c') && tabs().length === count), tabs());
}
const spot = JSON.parse(await js('a7', "(r => JSON.stringify([r.left + r.width / 2, r.top + r.height / 2]))(document.querySelector('a').getBoundingClientRect())"));
const pane = [212, 36, w - 6, h - 6];              // the page's card
const peek = async () => { await press(pane[0] + spot[0] | 0, pane[1] + spot[1] | 0, true); return wait(async () => (await pages()).some(p => p.url.endsWith('/peek')), 6000); };
const wide = Math.round((pane[2] - pane[0]) * 0.82), tall = Math.round((pane[3] - pane[1]) * 0.94);
const tools = [Math.round((pane[0] + pane[2] + wide) / 2) + 8 + 19, Math.round((pane[1] + pane[3] - tall) / 2) + 19];
const noPeek = async () => !(await pages()).some(p => p.url.endsWith('/peek'));
// Under Wine the page's own window gets no clicks, so there the preview is left to e2e.mjs.
if (!wrap) {
  await sleep(500);
  ok('Alt and a click opens a preview', await peek()); await sleep(900); await shot('preview');
  await press(...tools); ok('its Close button', await wait(noPeek, 5000)); await sleep(400);
  await peek(); await sleep(900); await point.key(); ok('Escape closes it', await wait(noPeek, 5000)); await sleep(400);
  await peek(); await sleep(900); await press(tools[0], tools[1] + 64); ok('its Split button', await wait(async () => await seen('/peek') && await seen('a7')) && await wait(() => tabs().includes('peek'))); await sleep(500); await shot('split');
  await run('file.closeTab'); await wait(noPeek); await sleep(600);
  await peek(); await sleep(900); await press(tools[0], tools[1] + 32); ok('its Keep button', await wait(() => tabs().includes('peek')), tabs()); await sleep(600); await shot('kept');
}
await press(...AT.downloads); ok('Downloads', await wait(async () => (await pages()).some(p => p.url.includes('invalid/downloads'))));
await press(...AT.settings); ok('Settings', await wait(async () => (await pages()).some(p => p.url.includes('invalid/settings')))); await sleep(1200); await shot('settings');
await press(...AT.max); await sleep(900); const big = await point.size(); ok('Maximise', big[0] > w || big[1] > h, [w, h, big]); await shot('maximised');
await run('file.quit'); ok('quits', await Promise.race([gone.then(() => true), sleep(12000)]));
server.close();
try { fs.rmSync(D, { recursive: true, force: true, maxRetries: 5, retryDelay: 300 }); } catch {}
console.log(`${good} ok, ${bad} failed`);
process.exit(bad ? 1 : 0);
