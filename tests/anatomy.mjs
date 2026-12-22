// Where Chromium's memory goes, by kind of process and by part: node tests/anatomy.mjs path\to\rusearch.exe [settings as JSON]
// Windows. A path that ends in "chrome" or "chromium" runs that alone, to try this script elsewhere.
import { execSync, spawn } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';

const [exe, extra = '{}'] = process.argv.slice(2);
const plain = /chrom(e|ium)$/.test(exe);
const D = fs.mkdtempSync(path.join(os.tmpdir(), 'rusearch-anatomy-'));
const sleep = ms => new Promise(r => setTimeout(r, ms));
const wait = async (f, ms = 20000) => { const end = Date.now() + ms; let r; do { r = await f(); if (r) return r; await sleep(40); } while (Date.now() < end); return r; };
// As memory.mjs has it, and with something from another site in it, as nearly every real page has.
const body = (n, port) => `<!doctype html><title>Page ${n}</title><div id=c></div><script>
  window.data = Array.from({ length: 200000 }, (_, i) => ({ i, s: 'row ' + i + ' of ${n}', v: [i, i * 2] }));
  c.innerHTML = Array.from({ length: 4000 }, (_, i) => '<p>Line ' + i + ' <a href="#' + i + '">link</a> with some words in it</p>').join('');
  for (let k = 0; k < 6; k++) { const v = document.createElement('canvas'); v.width = 1000; v.height = 600; const g = v.getContext('2d'); for (let y = 0; y < 600; y += 4) { g.fillStyle = 'hsl(' + (y + k * 40) + ' 60% 60%)'; g.fillRect(0, y, 1000, 4); } c.prepend(v); }
</script><iframe src="http://widget.test:${port}/frame" width=300 height=80></iframe>`;
const server = http.createServer((q, a) => { a.setHeader('content-type', 'text/html'); a.end(q.url === '/frame' ? '<p>A widget<script>window.d=Array.from({length:20000},(_, i)=>({i}))</script>' : body(q.url.slice(1), server.address().port)); });
await new Promise(r => server.listen(0, '0.0.0.0', r));
// Eight tabs on six sites.
const N = 8, at = i => `http://site${i % 6}.test:${server.address().port}/p${i}`;
const PORT = 9300 + Math.floor(Math.random() * 90), RULES = 'MAP *.test 127.0.0.1';
const set = JSON.parse(extra), more = set['engine.args'] ?? [];
const cfg = { 'dns.with': 'system', 'memory.give': false, 'privacy.https': false, ...set, 'engine.args': [`--remote-debugging-port=${PORT}`, `--host-resolver-rules="${RULES}"`, ...more] };
fs.writeFileSync(path.join(D, 'settings.json'), JSON.stringify(cfg));
const launch = (...a) => plain ? spawn(exe, ['--headless=new', '--no-sandbox', `--user-data-dir=${D}`, `--remote-debugging-port=${PORT}`, `--host-resolver-rules=${RULES}`, '--no-proxy-server', ...more, ...a], { stdio: 'ignore' }) : spawn(exe, ['--data', D, ...a], { stdio: 'ignore' });
const get = async (p, o) => { try { return await (await fetch(`http://127.0.0.1:${PORT}/json${p}`, o)).json(); } catch { return null; } };
const open = u => plain ? get('/new?' + u, { method: 'PUT' }) : new Promise(r => { const p = launch(u); const t = setTimeout(r, 15000); p.on('exit', () => { clearTimeout(t); r(); }); });
const loaded = i => wait(async () => ((await get('')) ?? []).find(t => t.type === 'page' && t.title === 'Page p' + i));

function processes() {
  let rows;
  if (process.platform === 'win32') {
    const q = `@(Get-CimInstance Win32_Process -Filter "Name='rusearch.exe' or Name='msedgewebview2.exe'"|?{$_.CommandLine -like '*${path.basename(D)}*'}|select ProcessId,Name,CommandLine,PrivatePageCount,WorkingSetSize)|ConvertTo-Json -Compress`;
    rows = JSON.parse(execSync(`powershell -NoProfile -EncodedCommand ${Buffer.from(q, 'utf16le').toString('base64')}`, { maxBuffer: 1 << 26 }).toString()).map(p => ({ pid: p.ProcessId, name: p.Name, cmd: p.CommandLine, priv: p.PrivatePageCount / 1048576 }));
  } else rows = fs.readdirSync('/proc').filter(x => /^\d+$/.test(x)).flatMap(pid => { try { const cmd = fs.readFileSync(`/proc/${pid}/cmdline`, 'latin1').replaceAll('\0', ' '); if (!cmd.includes(D)) return []; return [{ pid: +pid, name: '', cmd, priv: +fs.readFileSync(`/proc/${pid}/smaps_rollup`, 'latin1').match(/Private_Dirty: *(\d+)/)[1] / 1024 }]; } catch { return []; } });
  for (const p of rows) {
    const type = p.cmd.match(/--type=([\w-]+)/)?.[1], sub = p.cmd.match(/--utility-sub-type=([\w.]+)/)?.[1];
    p.kind = p.name === 'rusearch.exe' ? 'Rusearch itself' : p.cmd.includes('--extension-process') ? 'extensions' : type === 'renderer' ? 'pages' : type === 'utility' ? 'helper ' + (sub?.split('.').at(-1) ?? '') : type ?? 'browser';
  }
  return rows;
}
function table(title) {
  const by = {}; let all = 0;
  for (const p of processes()) { const k = by[p.kind] ??= { n: 0, mb: 0 }; k.n++; k.mb += p.priv; all += p.priv; }
  console.log(`     ${title}: ${Math.round(all)} MB private`);
  for (const [k, v] of Object.entries(by).sort((a, b) => b[1].mb - a[1].mb)) console.log(`       ${k.padEnd(28)} ${String(Math.round(v.mb)).padStart(5)} MB  in ${v.n}`);
}
// Chromium's own account of itself.
async function parts() {
  const v = await get('/version'); if (!v?.webSocketDebuggerUrl) return console.log('     no account from Chromium');
  const w = new WebSocket(v.webSocketDebuggerUrl); await new Promise((r, x) => { w.onopen = r; w.onerror = x; });
  let id = 0; const back = {}, events = []; let over; const done = new Promise(r => { over = r; });
  w.onmessage = m => { const d = JSON.parse(m.data); if (d.id) back[d.id]?.(d); else if (d.method === 'Tracing.dataCollected') events.push(...d.params.value); else if (d.method === 'Tracing.tracingComplete') over(); };
  const call = (method, params = {}) => new Promise(r => { back[++id] = r; w.send(JSON.stringify({ id, method, params })); setTimeout(() => r({ error: 'late' }), 20000); });
  const s = await call('Tracing.start', { traceConfig: { includedCategories: ['disabled-by-default-memory-infra'], excludedCategories: ['*'], memoryDumpConfig: { triggers: [] } } });
  const r = await call('Tracing.requestMemoryDump', { levelOfDetail: 'detailed' });
  await call('Tracing.end'); await Promise.race([done, sleep(20000)]); w.close();
  if (s.error || !r.result?.success) return console.log('     no account from Chromium', JSON.stringify(s.error ?? r));
  const kinds = Object.fromEntries(processes().map(p => [p.pid, p.kind])), sum = {};
  for (const e of events) {
    const a = e.args?.dumps?.allocators; if (e.ph !== 'v' || !a) continue;
    const k = sum[kinds[e.pid] ?? 'other'] ??= {};
    const size = x => parseInt(a[x]?.attrs?.size?.value ?? '0', 16) / 1048576;
    const names = Object.keys(a);
    for (const top of new Set(names.map(n => n.split('/')[0]))) {
      if (top === 'global' || top === 'blink_objects') continue;   // the second is another view of blink_gc
      // The highest names that give a size, so that nothing is counted under its parent as well.
      const sized = names.filter(n => n.split('/')[0] === top && a[n].attrs?.size), set = new Set(sized);
      const heads = sized.filter(n => { const q = n.split('/'); while (q.pop() && q.length) if (set.has(q.join('/'))) return false; return true; });
      const mb = heads.reduce((m, n) => m + size(n), 0); if (mb >= 0.1) k[top] = (k[top] ?? 0) + mb;
    }
  }
  for (const [k, p] of Object.entries(sum)) console.log(`       inside ${k}: ` + Object.entries(p).sort((a, b) => b[1] - a[1]).slice(0, 12).map(([n, m]) => `${n} ${m.toFixed(1)}`).join(', '));
}
async function speed() {
  const t = ((await get('')) ?? []).find(t => t.type === 'page' && t.title === 'Page p' + (N - 1)); if (!t) return;
  const w = new WebSocket(t.webSocketDebuggerUrl); await new Promise(r => { w.onopen = r; });
  const run = `(() => { const t = f => { const r = []; for (let k = 0; k < 5; k++) { const s = performance.now(); f(); r.push(performance.now() - s); } return Math.round(r.sort((a, b) => a - b)[2]); };
    return 'numbers ' + t(() => { let x = 1; for (let i = 0; i < 6e7; i++) x = (x * 31 + i) | 0; window.x = x; }) + ' ms, objects ' + t(() => { for (let k = 0; k < 8; k++) window.y = Array.from({ length: 150000 }, (_, i) => ({ i, s: 'a' + i })); window.y = 0; }) + ' ms, layout ' + t(() => { for (let i = 0; i < 12; i++) { c.style.width = 400 + i * 20 + 'px'; c.offsetHeight; } }) + ' ms'; })()`;
  const m = await new Promise(r => { w.onmessage = e => r(JSON.parse(e.data)); w.send(JSON.stringify({ id: 1, method: 'Runtime.evaluate', params: { expression: run, returnByValue: true } })); setTimeout(() => r({}), 30000); });
  w.close(); console.log('     speed:', m.result?.result?.value ?? 'no answer');
}

console.log('     settings', extra);
const t0 = Date.now(); const first = launch(at(0));
if (!await loaded(0)) { console.log('FAIL no first page'); process.exit(1); }
console.log('     first page after', Date.now() - t0, 'ms');
await sleep(12000); table('1 page');
for (let i = 1; i < N; i++) { await open(at(i)); if (!await loaded(i)) console.log('FAIL page', i, 'did not load'); }
await sleep(7000); table(N + ' pages'); await parts(); await speed();
if (plain) first.kill(); else await Promise.race([new Promise(r => launch('--do', 'file.quit').on('exit', r)), sleep(8000)]);
server.close(); process.exit(0);
