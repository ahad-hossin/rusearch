// Rusearch's own blocker in the real program: node tests/blocker.mjs path\to\rusearch.exe [builtin|ublock|off] [base settings.json]
// `builtin` checks what it does. All of them time a small page, to compare what each adds to every load.
import { spawn } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';

const [exe, engine = 'builtin', base] = process.argv.slice(2), wrap = process.env.E2E_WRAP;
const D = fs.mkdtempSync(path.join(os.tmpdir(), 'rusearch-blocker-'));
const sleep = ms => new Promise(r => setTimeout(r, ms));
const wait = async (f, ms = 15000) => { const end = Date.now() + ms; let r; do { r = await f(); if (r) return r; await sleep(50); } while (Date.now() < end); return r; };
let bad = 0;
const ok = (name, c, more) => { if (!c) bad++; console.log(c ? 'ok  ' : 'FAIL', name, c ? '' : JSON.stringify(more) ?? ''); };

const list = `! what the checks below look for
page.test##.by-site
page.test##.card:has-text(/Sponsored/)
page.test##.up:upward(2)
page.test##.gone:remove()
page.test##+js(set, cfg.ads, false)
page.test##+js(acs, document.title, evilMark)
page.test##+js(nostif, detector)
page.test##+js(no-fetch-if, url:/api-ad)
page.test##+js(json-prune, a.ads, a.ok)
page.test##+js(rmnt, script, killMe)
sub.page.test#@#+js(set, cfg.ads, false)
page.test#@#.excused
##.excused
##.general
##.late
##[data-loose]
||trk.test^
@@||trk.test/ok.js$script
/adthing/*$script
||swap.test/gpt.js$script,redirect=googletagservices_gpt.js
||page.test^$removeparam=junk
||pop.test^$popup
/[z-a]xx/$script
`;
const page = `<!doctype html><title>t</title><script>
window.cfg={ads:true};window.got={cfg:cfg.ads};onmessage=e=>e.data==='?'&&parent.postMessage(got.cfg,'*');setTimeout(function(){/*detector*/got.timer='ran'},10);
fetch('/api-ad').then(r=>r.text()).then(t=>got.fetch=t);got.json=JSON.stringify(JSON.parse('{"a":{"ads":[1],"ok":1}}'));
</script><script>document.title;/*evilMark*/got.evil='ran'</script><script>/*killMe*/got.kill='ran'</script>
<script src="http://trk.test/a.js"></script><script src="http://trk.test/ok.js"></script><script src="/adthing/x.js"></script><script src="http://swap.test/gpt.js"></script>
<div class=by-site>1</div><div class=card>Sponsored</div><div class=card id=keep>Normal</div><section id=sec><p><span class=up>u</span></p></section><b class=gone>g</b>
<div class=excused>a</div><div class=general>b</div><div data-loose>c</div><script>setTimeout(()=>document.body.insertAdjacentHTML('beforeend','<div class=late>x</div>'),600)</script>`;
const server = http.createServer((q, a) => {
  const u = q.url;
  if (u.includes('.js')) { a.setHeader('content-type', 'text/javascript'); return a.end(`(window.loaded=window.loaded||[]).push(${JSON.stringify(q.headers.host + u)})`); }
  if (u.startsWith('/api')) return a.end('REAL');
  a.setHeader('content-type', 'text/html'); a.end(u.startsWith('/plain') ? '<!doctype html><title>plain</title><p>hello' : page);
});
await new Promise(r => server.listen(0, '0.0.0.0', r));
const PORT = 9400 + Math.floor(Math.random() * 90), url = 'https://lists.test/checks.txt', here = `127.0.0.1:${server.address().port}`;
fs.mkdirSync(path.join(D, 'lists'));
fs.writeFileSync(path.join(D, 'lists', crypto.createHash('sha256').update(url).digest('hex').slice(0, 24) + '.txt'), list);
const theirs = base ? JSON.parse(fs.readFileSync(base)) : {};
fs.writeFileSync(path.join(D, 'settings.json'), JSON.stringify({ 'dns.with': 'system', ...theirs, 'privacy.https': false, 'shield.on': engine !== 'off', 'shield.engine': engine === 'ublock' ? 'ublock' : 'builtin', 'shield.lists': engine === 'builtin' ? [url] : [],
  'engine.args': [...theirs['engine.args'] ?? [], `--remote-debugging-port=${PORT}`, `--host-resolver-rules="MAP *.test ${here},MAP *-xq.com ${here}"`, '--disable-features=HttpsUpgrades'] }));
const p = D => process.platform === 'win32' ? D : 'Z:' + D.replaceAll('/', '\\');
const launch = (...a) => wrap ? spawn(wrap, [exe, '--data', p(D), ...a], { stdio: 'ignore' }) : spawn(exe, ['--data', D, ...a], { stdio: 'ignore' });
const targets = async () => { try { return await (await fetch(`http://127.0.0.1:${PORT}/json`)).json(); } catch { return []; } };
const pages = async () => (await targets()).filter(t => t.type === 'page');

const t0 = Date.now();
launch('http://www.page.test/?junk=1&k=2');
const first = await wait(async () => (await pages()).find(t => t.title === 't'), 60000);
if (!first) { console.log('FAIL no page', await targets()); process.exit(1); }
console.log('     first page after', Date.now() - t0, 'ms, lists read and rules made');
const ws = new WebSocket(first.webSocketDebuggerUrl); await new Promise(r => { ws.onopen = r; });
let n = 0; const waiting = new Map(); ws.onmessage = e => { const m = JSON.parse(e.data); waiting.get(m.id)?.(m.result); waiting.delete(m.id); };
const send = (method, params = {}) => new Promise(r => { waiting.set(++n, r); ws.send(JSON.stringify({ id: n, method, params })); setTimeout(() => r({}), 1500); });
const js = async expression => (await send('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true })).result?.value;
const go = async to => { const said = (await send('Page.navigate', { url: to }))?.errorText ?? ''; await wait(() => js(`document.readyState==='complete'&&location.href.startsWith(${JSON.stringify(to.split('?')[0])})`), 5000) || console.log('     did not arrive', to, said, await js('location.href+" "+document.readyState')); };
const seen = () => js(`JSON.stringify({url:location.search,got,loaded:window.loaded||[],gpt:typeof googletag==='object'&&!!googletag.apiReady,...Object.fromEntries(['.by-site','.card','#keep','#sec','.gone','.excused','.general','.late','[data-loose]'].map(s=>{const e=document.querySelector(s);return [s,e?getComputedStyle(e).display!=='none':'gone']}))})`).then(JSON.parse);
const chromium = parseInt((await send('Browser.getVersion')).product?.split('/')[1] ?? (await js('navigator.userAgent')).match(/Chrome\/(\d+)/)[1]);
console.log('     Chromium', chromium);

if (engine === 'builtin') {
  const extension = chromium >= 119;   // Before it, scripts of ours can come after the page's first.
  await sleep(1500); let v = await seen(); const first1 = v;
  ok('trackers are blocked, and an exception lets one through', JSON.stringify(v.loaded) === '["trk.test/ok.js"]' || !extension && !v.loaded.some(x => x.startsWith('trk.test/a')), v);
  ok('hides what a list names on a site', v['.by-site'] === false, v);
  ok('hides what a list names everywhere', v['.general'] === false && v['[data-loose]'] === false, v);
  ok('and what comes later', v['.late'] === false, v);
  ok('and not what the site is excused from', v['.excused'] === true, v);
  ok('finds by text, and by what is inside', v['.card'] === false && v['#keep'] === true && v['#sec'] === false && v['.gone'] === 'gone', v);
  if (extension) {
    v = first1;
  ok('scripts are disarmed before the page starts', v.got.cfg === false && !v.got.evil && !v.got.timer && v.got.fetch === '' && v.got.json === '{"a":{"ok":1}}' && !v.got.kill, v);
  let late = 0; for (let i = 0; i < 30; i++) { await go(`http://${i % 2 ? 'www.page' : 'other'}.test/?${i}`); const c = await js('got.cfg'); if (c !== !(i % 2)) late++; }
  ok('every time', late === 0, late);
  await go('http://sub.page.test/'); await sleep(300); v = await seen();
  ok('an exception on part of a site holds there', v.got.cfg === true && !v.got.evil, v);
  await go('http://other.test/plain'); await js(`document.body.innerHTML='<iframe src="http://www.page.test/"></iframe>'`); await sleep(1200);
  const inner = await js(`new Promise(r=>{onmessage=e=>r(e.data);frames[0].postMessage('?','*');setTimeout(()=>r('no answer'),1000)})`);
  ok('in frames too', inner === false, inner);
    v = first1;
    ok('a param is dropped from the address', v.url === '?k=2', v);
    ok('a stand-in answers for an ad script', v.gpt === true, v);
  }
  await go('http://other.test/'); await sleep(1000); v = await seen();
  ok('another site is left as it is', v['.by-site'] === true && v.got.evil === 'ran' && v['.excused'] === false, v);
  const before = (await pages()).length;
  await send('Runtime.evaluate', { expression: `window.open('http://pop.test/');1`, userGesture: true }); await sleep(1500);
  ok('a window for an ad does not open', (await pages()).length === before, (await pages()).map(t => t.url));
  await send('Runtime.evaluate', { expression: `window.open('http://fine.test/plain');1`, userGesture: true });
  ok('any other does', await wait(async () => (await pages()).length === before + 1, 8000), (await pages()).map(t => t.url));
}
if (engine === 'ublock') console.log('     uBlock Origin', await wait(async () => (await targets()).some(t => t.url.startsWith('chrome-extension://') && /background/.test(t.url)), 40000) ? 'is running' : 'is NOT running'), await sleep(8000);
const names = ['recipes', 'gardenhouse', 'mylibrary', 'news-daily', 'bigshop', 'weather', 'travel'], all = [], parsed = [];
await go('http://recipes-xq.com/plain'); console.log('     a plain .com', await js('document.title'), await js('document.body.innerText.slice(0,300)'));
const end = Date.now() + 60000;
for (let i = 0; i < 70 && Date.now() < end; i++) {
  await go(`http://${names[i % 7]}.test/plain?${i}`);
  const [a, b] = JSON.parse(await js(`(()=>{const n=performance.getEntriesByType('navigation')[0];return JSON.stringify([n.loadEventEnd||n.domComplete,n.domInteractive-n.responseStart])})()`));
  all.push(a); parsed.push(b);
}
ok('pages that are timed do load', all.length === 70 && await js('document.title') === 'plain', all.length);
const middle = a => a.sort((x, y) => x - y)[a.length >> 1].toFixed(1);
console.log(`     ${engine}: a small page loads in ${middle(all)} ms, of which reading it ${middle(parsed)} ms (middle of ${all.length})`);
launch('--do', 'file.quit'); await sleep(1500); server.close();
process.exit(bad ? 1 : 0);
