// Profiles keep their own bookmarks, history and sign-ins: node tests/profiles.mjs path\to\rusearch.exe
// Needs Node 22 or later and Windows. Uses a data folder and a web server of its own.
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';

const exe = process.argv[2];
let D = fs.mkdtempSync(path.join(os.tmpdir(), 'rusearch-profiles-'));
const at = (...p) => path.join(D, ...p);
const sleep = ms => new Promise(r => setTimeout(r, ms));
let good = 0, bad = 0;
const ok = (name, c, more) => { c ? good++ : bad++; console.log(c ? 'ok  ' : 'FAIL', name, c ? '' : JSON.stringify(more) ?? ''); };

const server = http.createServer((q, a) => { a.setHeader('content-type', 'text/html'); a.end(`<!doctype html><title>Page ${q.url.slice(1)}</title>${q.url}`); });
await new Promise(r => server.listen(0, '127.0.0.1', r));
const W = `http://127.0.0.1:${server.address().port}/`;
const PORT = 9500 + Math.floor(Math.random() * 400);

// What an earlier version left: no colours or pictures, one profile of its own, and one whose name is no name.
fs.writeFileSync(at('settings.json'), JSON.stringify({ 'dns.with': 'system', 'shield.on': false, 'engine.args': [`--remote-debugging-port=${PORT}`] }));
fs.writeFileSync(at('session.json'), JSON.stringify({ spaces: [{ id: 1, name: 'Home', profile: '' }, { id: 2, name: 'Work', profile: 'P2' }, { id: 3, name: 'Odd', profile: '..\\..\\odd' }, { id: 4, name: 'Before', profile: 'Space4' }], wins: [] }));
fs.writeFileSync(at('bookmarks.json'), JSON.stringify([{ url: 'https://old.example/', title: 'Old', added: 1 }]));
fs.writeFileSync(at('history.log'), `e\t${Math.floor(Date.now() / 1000)}\t3\t0\thttps://old.example/\tOld\n`);

const launch = (...a) => spawn(exe, ['--data', D, ...a], { stdio: 'ignore' });
const tell = (...a) => new Promise(r => { const p = launch(...a); const late = setTimeout(() => { console.log('FAIL the program no longer answers', a.join(' ')); process.exit(1); }, 20000); p.on('exit', () => { clearTimeout(late); r(); }); });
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
// Asks as one of the program's own pages would; the answer is for the profile that page is in.
const ask = (p, m) => js(p, `new Promise(r => { const id = 'e' + Math.random(); const f = e => { if (e.data.id === id) { chrome.webview.removeEventListener('message', f); r(e.data); } };
  chrome.webview.addEventListener('message', f); chrome.webview.postMessage({ ...${JSON.stringify(m)}, id }); })`);
const seen = p => js(p, 'document.visibilityState');
const read = f => { try { return fs.readFileSync(at(f), 'utf8'); } catch { return ''; } };
const json = f => { try { return JSON.parse(read(f)); } catch { return null; } };
const spaces = () => json('session.json')?.spaces ?? [];
const marks = async p => (await ask(p, { do: 'bookmarks.list' })).ok?.rows?.map(r => r.url) ?? 'no answer';
const visits = async p => (await ask(p, { do: 'history.list', q: '' })).ok?.rows?.map(r => r.url) ?? 'no answer';

// Presses a button of the question the program asks. It is a window of that process.
const ps = spawn('powershell', ['-NoProfile', '-Command', '-'], { stdio: ['pipe', 'pipe', 'inherit'] });
let got = '', next;
ps.stdout.on('data', d => { got += d; const m = got.match(/([\s\S]*?)<<done>>\r?\n/); if (m) { got = got.slice(m[0].length); next?.(m[1].trim()); } });
const say = c => new Promise(r => { next = r; ps.stdin.write(c + '; "<<done>>"\n'); });
await say(`Add-Type -TypeDefinition 'using System;using System.Runtime.InteropServices;public class U{[DllImport("user32.dll")]public static extern bool PostMessage(IntPtr h,uint m,IntPtr w,IntPtr l);[DllImport("user32.dll",CharSet=CharSet.Unicode)]public static extern IntPtr FindWindowEx(IntPtr p,IntPtr a,string c,string n);[DllImport("user32.dll")]public static extern uint GetWindowThreadProcessId(IntPtr h,out uint p);}'`);
const question = pid => say(`$h=[IntPtr]0; $o=[uint32]0; do { $h=[U]::FindWindowEx([IntPtr]0,$h,'#32770',[NullString]::Value); [void][U]::GetWindowThreadProcessId($h,[ref]$o) } while ($h -ne 0 -and $o -ne ${pid}); [int64]$h`).then(h => +h || 0);
const answer = async (pid, button) => { const h = await wait(() => question(pid), 6000); if (h) await say(`[void][U]::PostMessage([IntPtr]${h},0x111,[IntPtr]${button},[IntPtr]0)`); return h; };
const OK = 1, CANCEL = 2;

let first = launch(W + 'one');
let gone = new Promise(r => first.on('exit', r));
ok('an older session opens', await wait(() => page('/one'), 30000));
ok('a profile from before, with sign-ins of its own, is given the bookmarks and history it used to show', await wait(() => json('bookmarks.Space4.json')?.[0]?.url === 'https://old.example/' && read('history.Space4.log').includes('https://old.example/')) && !fs.existsSync(at('bookmarks.P2.json')), fs.readdirSync(D));
ok('signed in there', await wait(async () => await js('/one', "document.readyState === 'complete' && (document.cookie = 'who=first; max-age=9999', document.cookie)") === 'who=first'));
await run('yours.bookmark');
ok('a bookmark goes beside the ones that were there', await wait(() => { const b = json('bookmarks.json'); return b?.length === 2 && b[0].url === 'https://old.example/' && b[1].url === W + 'one'; }), read('bookmarks.json'));
ok('and a visit beside the old ones', await wait(() => read('history.log').includes(W + 'one')) && read('history.log').includes('https://old.example/'), read('history.log'));

await run('spaces.next');
await tell(W + 'two');
ok('the next profile shows its own tab', await page('/two') && await wait(async () => await seen('/two') === 'visible') && await wait(async () => await seen('/one') === 'hidden'));
ok('it is not signed in', await js('/two', 'document.cookie') === '', await js('/two', 'document.cookie'));
await run('yours.history');
ok('its history page opens', await page('app/history'));
await sleep(500);
let r = await marks('app/history');
ok('it has no bookmarks', Array.isArray(r) && !r.length, r);
r = await wait(async () => { const v = await visits('app/history'); return Array.isArray(v) && v.includes(W + 'two') && v; });
ok('and only its own history', r && !r.includes(W + 'one') && !r.includes('https://old.example/'), r || await visits('app/history'));
r = await ask('app/history', { do: 'bookmarks.save', old: null, url: W + 'work', title: 'Work', folder: '' });
ok('a bookmark made there goes in a file of its own', r.ok && await wait(() => json('bookmarks.P2.json')?.some(b => b.url === W + 'work')) && json('bookmarks.json').length === 2, [r, read('bookmarks.P2.json'), read('bookmarks.json')]);
ok('and so do its visits', await wait(() => read('history.P2.log').includes(W + 'two')) && !read('history.P2.log').includes(W + 'one') && !read('history.log').includes(W + 'two'), [read('history.P2.log'), read('history.log')]);
r = await ask('app/history', { do: 'clear', what: ['cache'], since: 'hour' });
ok('its cache can be cleared, as the profile Chromium says it is', 'ok' in r, r);
ok('Chromium keeps it in a folder of that name', fs.existsSync(at('EBWebView', 'WV2Profile_p2')), fs.readdirSync(at('EBWebView')));

await run('spaces.previous');
ok('back in the first profile its tab is in front', await wait(async () => await seen('/one') === 'visible'));
ok('still signed in', await js('/one', 'document.cookie') === 'who=first', await js('/one', 'document.cookie'));
await run('yours.bookmarks');
ok('Bookmarks opens here, not in the other profile', await page('app/bookmarks') && await wait(async () => await seen('app/bookmarks') === 'visible') && await seen('app/history') === 'hidden');
await sleep(500);
r = await marks('app/bookmarks');
ok('with the first profile\'s bookmarks', Array.isArray(r) && r.length === 2 && r.includes(W + 'one') && !r.includes(W + 'work'), r);
r = await visits('app/bookmarks');
ok('and its history', Array.isArray(r) && r.includes(W + 'one') && r.includes('https://old.example/') && !r.includes(W + 'two'), r);

r = await ask('app/bookmarks', { do: 'clear', what: ['cache'], since: 'hour' });
ok('the first profile\'s cache can be cleared too', 'ok' in r, r);
ok('which leaves the other signed-in profile alone', await js('/one', 'document.cookie') === 'who=first');

await tell(W + 'nine'); await page('/nine');
await run('file.closeTab');
await wait(async () => !(await pages()).some(t => t.url.includes('/nine')));
await run('spaces.next');
await wait(async () => await seen('app/history') === 'visible');
await run('file.reopen');
await sleep(1000);
ok('a tab closed in one profile doesn\'t come back in another', !(await pages()).some(t => t.url.includes('/nine')) && await seen('app/history') === 'visible', (await pages()).map(t => t.url));
await run('spaces.previous');
await wait(async () => await seen('app/bookmarks') === 'visible');
await run('file.reopen');
ok('but does in its own', await page('/nine') && await wait(async () => await seen('/nine') === 'visible'), (await pages()).map(t => t.url));

await run('spaces.delete');
ok('the first profile can\'t be removed', !(await wait(() => question(first.pid), 1500)) && spaces().length === 4, spaces());
await wait(() => spaces().length === 4 && /^P\d+$/.test(spaces()[2].profile));
ok('a name that is no name was replaced, and nothing written outside', /^P\d+$/.test(spaces()[2]?.profile) && !fs.existsSync(path.join(D, '..', '..', 'odd')) && !fs.readdirSync(D).some(f => f.includes('odd')), [spaces(), fs.readdirSync(D)]);
ok('an older session got no fields it didn\'t have', spaces().every(s => !('colour' in s) && !('picture' in s)), spaces());

await run('spaces.next');
await wait(async () => await seen('app/history') === 'visible');
await run('spaces.delete');
ok('removing asks first', await answer(first.pid, CANCEL));
await sleep(700);
ok('and saying no keeps everything', spaces().length === 4 && fs.existsSync(at('bookmarks.P2.json')) && fs.existsSync(at('history.P2.log')), spaces());
await run('spaces.delete');
ok('saying yes removes the profile', await answer(first.pid, OK) && await wait(() => spaces().length === 3 && !spaces().some(s => s.id === 2)), spaces());
ok('with its bookmarks and history', await wait(() => !fs.existsSync(at('bookmarks.P2.json')) && !fs.existsSync(at('history.P2.log'))), fs.readdirSync(D));
ok('and its tabs', await wait(async () => !(await pages()).some(t => t.url.includes('/two') || t.url.includes('app/history'))), (await pages()).map(t => t.url));
ok('the first profile keeps its own', json('bookmarks.json')?.length === 2 && read('history.log').includes(W + 'one') && read('history.log').includes('https://old.example/') && fs.existsSync(at('EBWebView', 'Default')), [read('bookmarks.json'), read('history.log')]);
ok('and is what the window shows', await wait(async () => await seen('/one') === 'visible' || await seen('/nine') === 'visible' || await seen('app/bookmarks') === 'visible'));
ok('the profile from before got its copy once, and nothing since', json('bookmarks.Space4.json')?.length === 1 && !read('history.Space4.log').includes(W + 'one'), read('bookmarks.Space4.json'));

await sleep(2200);
console.log('     before quitting:', fs.existsSync(at('EBWebView', 'WV2Profile_p2')) ? 'Chromium still has the folder' : 'Chromium deleted the folder itself', JSON.stringify(json('state.json')?.gone));
await run('file.quit');
ok('quits', await Promise.race([gone.then(() => true), sleep(12000)]));
first = launch(); gone = new Promise(r => first.on('exit', r));
await wait(async () => (await pages()).length, 20000); await sleep(1500);
ok('the next start deletes what Chromium kept for it', !fs.existsSync(at('EBWebView', 'WV2Profile_p2')) && !(json('state.json')?.gone ?? []).length, [fs.readdirSync(at('EBWebView')), json('state.json')?.gone]);
ok('and nothing of the first profile', fs.existsSync(at('EBWebView', 'Default')) && json('bookmarks.json')?.length === 2 && read('history.log').includes(W + 'one'), read('bookmarks.json'));
await tell(W + 'one');
ok('whose sign-in is still there', await page('/one') &&await wait(async () => await js('/one', 'document.cookie') === 'who=first'), await js('/one', 'document.cookie'));
await run('file.quit'); await Promise.race([gone, sleep(12000)]);
try { fs.rmSync(D, { recursive: true, force: true, maxRetries: 5, retryDelay: 300 }); } catch {}

// A session cut short, as a full disk or a crash leaves one, with a profile it no longer names.
D = fs.mkdtempSync(path.join(os.tmpdir(), 'rusearch-profiles-'));
const CUT = '{"spaces":[{"id":1,"name":"Home","profile":""},{"id":7,"na';
const KEPT = JSON.stringify([{ url: 'https://kept.example/', title: 'Kept', added: 1 }]);
fs.writeFileSync(at('settings.json'), JSON.stringify({ 'dns.with': 'system', 'shield.on': false, 'engine.args': [`--remote-debugging-port=${PORT}`] }));
fs.writeFileSync(at('session.json'), CUT);
fs.writeFileSync(at('bookmarks.P7.json'), KEPT);
fs.writeFileSync(at('history.P7.log'), `e\t${Math.floor(Date.now() / 1000)}\t3\t0\thttps://kept.example/\tKept\n`);
first = launch(W + 'cut'); gone = new Promise(r => first.on('exit', r));
ok('a session that makes no sense still opens', await wait(() => page('/cut'), 30000));
ok('it is set aside as it was', await wait(() => read('session.json.damaged') === CUT), read('session.json.damaged'));
ok('the profile it no longer names comes back, with its files as they were', await wait(() => spaces().some(s => s.profile === 'P7')) && read('bookmarks.P7.json') === KEPT && read('history.P7.log').includes('kept.example'), [spaces(), fs.readdirSync(D)]);
await run('spaces.new');
const field = await wait(async () => +(await say(`$h=[IntPtr]0; $o=[uint32]0; do { $h=[U]::FindWindowEx([IntPtr]0,$h,'RusearchPanel',[NullString]::Value); [void][U]::GetWindowThreadProcessId($h,[ref]$o) } while ($h -ne 0 -and $o -ne ${first.pid}); [int64][U]::FindWindowEx($h,[IntPtr]0,'EDIT',[NullString]::Value)`)) || 0);
await sleep(400);
for (const c of 'Crash') await say(`[void][U]::PostMessage([IntPtr]${field},0x102,[IntPtr]${c.charCodeAt(0)},[IntPtr]0)`);
await say(`[void][U]::PostMessage([IntPtr]${field},0x100,[IntPtr]13,[IntPtr]0)`);
await sleep(700);
first.kill();
await Promise.race([gone, sleep(5000)]);
ok('a profile is in the session as soon as it is made, whatever happens next', field && spaces().some(s => s.name === 'Crash' && /^P\d+$/.test(s.profile)) && spaces().some(s => s.profile === 'P7'), [field, spaces()]);
ps.stdin.end();
server.close();
try { fs.rmSync(D, { recursive: true, force: true, maxRetries: 5, retryDelay: 300 }); } catch {}
console.log(`${good} ok, ${bad} failed`);
process.exit(bad ? 1 : 0);
