// Do sites without https open? On real ones and on one that is only here, with the settings given.
// node tests/http.mjs path/to/rusearch.exe '{"privacy.https":false}' [base.json]
import http from 'http'; import fs from 'fs'; import os from 'os'; import path from 'path'; import { spawn } from 'child_process';
const [, , exe, extra = '{}', baseFile] = process.argv, wrap = process.env.E2E_WRAP;
const sleep = ms => new Promise(r => setTimeout(r, ms));
const server = http.createServer((q, r) => {
  if (q.url === '/slow.png') return setTimeout(() => r.end(), 500);
  r.setHeader('content-type', 'text/html'); r.end(q.headers.host.startsWith('jump') ? '<!doctype html><title>jump</title><img src="/slow.png"><script>location.href="http://deep-xq.com/online"</script>' : '<!doctype html><title>opened</title><p>hello'); });
// What isn't http is https being tried: it fails, but only after the page that led there is done.
server.on('clientError', (_, s) => setTimeout(() => s.destroy(), 1500));
await new Promise(r => server.listen(0, '0.0.0.0', r));
const D = fs.mkdtempSync(path.join(os.tmpdir(), 'rs-http-')), PORT = 9500 + Math.floor(Math.random() * 90);
const base = baseFile ? JSON.parse(fs.readFileSync(baseFile)) : {}, set = JSON.parse(extra);
fs.writeFileSync(path.join(D, 'settings.json'), JSON.stringify({ 'dns.with': 'system', ...base, ...set, 'engine.args': [...base['engine.args'] ?? [], ...set['engine.args'] ?? [], `--remote-debugging-port=${PORT}`, `--host-resolver-rules="MAP *-xq.com 127.0.0.1:${server.address().port}"`] }));
const launch = (...a) => { const p = wrap ? 'Z:' + D.replaceAll('/', '\\') : D; return wrap ? spawn(wrap, [exe, '--data', p, ...a], { stdio: 'ignore' }) : spawn(exe, ['--data', D, ...a], { stdio: 'ignore' }); };
const pages = async () => { try { return (await (await fetch(`http://127.0.0.1:${PORT}/json`)).json()).filter(t => t.type === 'page'); } catch { return []; } };
const text = async t => { const w = new WebSocket(t.webSocketDebuggerUrl); await new Promise(r => { w.onopen = r; }); w.send(JSON.stringify({ id: 1, method: 'Runtime.evaluate', params: { expression: 'location.href+" | "+document.title+" | "+(document.body?.innerText??"").slice(0,160).replace(/\\s+/g," ")', returnByValue: true } })); const m = await Promise.race([new Promise(r => { w.onmessage = e => r(JSON.parse(e.data)); }), sleep(3000)]); w.close(); return m?.result?.result?.value ?? 'no answer'; };
console.log('     settings', extra);
const there = (site, got) => /^http:\/\//.test(got) && !/ \|  \| $/.test(got) && (!ours.includes(site) || got.includes('| opened |'));
let bad = 0;
const ours = ['recipes-xq.com', 'jump-xq.com'], sites = wrap ? ours : [...ours, 'http.badssl.com', 'neverssl.com'];
for (const site of sites) {
  launch(`http://${site}/`); let got = '';
  for (let i = 0; i < 40; i++) { await sleep(500); const name = site.replace('jump', '(jump|deep)'), t = (await pages()).find(t => new RegExp(name).test(t.url + t.title)); if (!t) continue; got = await text(t); if (there(site, got)) break; }
  const ok = there(site, got); if (!ok && ours.includes(site)) bad++;   // The others are other people's, and may be down.
  console.log(ok ? 'ok  ' : ours.includes(site) ? 'FAIL' : '     not opened:', site, got || JSON.stringify((await pages()).map(t => [t.url, t.title])));
}
launch('--do', 'file.quit'); await sleep(1500); server.close(); process.exit(bad ? 1 : 0);
