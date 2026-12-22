// What pages cost, and whether they are still there when you come back: node tests/memory.mjs path\to\rusearch.exe [settings as JSON]
// Windows only. Takes about two minutes, most of it waiting for tabs to be paused.
import { execSync, spawn } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';

const [exe, extra = '{}'] = process.argv.slice(2);
const D = fs.mkdtempSync(path.join(os.tmpdir(), 'rusearch-memory-'));
let ended = 'still running';
const sleep = ms => new Promise(r => setTimeout(r, ms));
const wait = async (f, ms = 15000) => { const end = Date.now() + ms; let r; do { r = await f(); if (r) return r; await sleep(20); } while (Date.now() < end); return r; };
let hits = 0;
// A page of ordinary weight: a few thousand elements, some pictures drawn in place, 25 MB of script's own data, and a clock.
const body = n => `<!doctype html><title>Page ${n}</title><div id=c></div><script>
  window.born = Date.now(); window.ticks = 0; setInterval(() => ticks++, 250);
  window.data = Array.from({ length: 200000 }, (_, i) => ({ i, s: 'row ' + i + ' of ${n}', v: [i, i * 2] }));
  c.innerHTML = Array.from({ length: 4000 }, (_, i) => '<p>Line ' + i + ' <a href="#' + i + '">link</a> with some words in it</p>').join('');
  for (let k = 0; k < 6; k++) { const v = document.createElement('canvas'); v.width = 1000; v.height = 600; const g = v.getContext('2d'); for (let y = 0; y < 600; y += 4) { g.fillStyle = 'hsl(' + (y + k * 40) + ' 60% 60%)'; g.fillRect(0, y, 1000, 4); } c.prepend(v); }
</script>`;
const server = http.createServer((q, a) => { if (!q.url.includes('favicon')) hits++; a.setHeader('content-type', 'text/html'); a.end(body(q.url.slice(1))); });
await new Promise(r => server.listen(0, '0.0.0.0', r));
// Each its own site, as real tabs are.
const N = 8, sites = [...Array(N)].map((_, i) => `site${i}.test`), at = i => `http://${sites[i]}:${server.address().port}/p${i}`;
const PORT = 9300 + Math.floor(Math.random() * 90);
fs.writeFileSync(path.join(D, 'settings.json'), JSON.stringify({ 'dns.with': 'system', 'memory.freeze': 1, 'privacy.https': false, 'engine.args': [`--remote-debugging-port=${PORT}`, '--host-resolver-rules="MAP *.test 127.0.0.1"'], ...JSON.parse(extra) }));
const launch = (...a) => spawn(exe, ['--data', D, ...a], { stdio: 'ignore' });
const state = () => { console.log('     the first program:', ended); try { console.log('     ' + fs.readFileSync(path.join(D, 'crash.txt'), 'utf8').trim()); } catch {} try { if (process.platform === 'win32') console.log(execSync(`powershell -NoProfile -ExecutionPolicy Bypass -File "${path.join(import.meta.dirname, 'state.ps1')}"`, { timeout: 30000 }).toString().trimEnd()); } catch (e) { console.log('     no state:', e.message); } };
// Handing over takes a moment. When it takes long the program is stuck or gone, and nothing after it would mean anything.
const tell = (...a) => new Promise(r => { const p = launch(...a); const late = setTimeout(() => { console.log('FAIL the program no longer answers', a.join(' ')); state(); process.exit(1); }, 20000); p.on('exit', () => { clearTimeout(late); r(); }); });
const pages = async () => { try { return (await (await fetch(`http://127.0.0.1:${PORT}/json`)).json()).filter(t => t.type === 'page'); } catch { return []; } };
async function js(i, expression) {
  const t = await wait(async () => (await pages()).find(t => t.url.includes('/p' + i)));
  if (!t) return 'missing';
  const w = new WebSocket(t.webSocketDebuggerUrl); await new Promise(r => { w.onopen = r; });
  const m = await new Promise(r => { w.onmessage = e => r(JSON.parse(e.data)); w.send(JSON.stringify({ id: 1, method: 'Runtime.evaluate', params: { expression, returnByValue: true } })); setTimeout(() => r({}), 4000); });
  w.close(); return m.result?.result?.value;
}
// Our program and every Chromium process on its data folder: private memory, what is really in RAM, and what the whole PC has free.
const q = `$all=Get-CimInstance Win32_Process -Filter "Name='rusearch.exe' or Name='msedgewebview2.exe'"; $m=@($all|?{$_.CommandLine -like '*${path.basename(D)}*'}); '{0} {1} {2} {3}' -f [math]::Round(($m|measure PrivatePageCount -Sum).Sum/1MB),[math]::Round(($m|measure WorkingSetSize -Sum).Sum/1MB),$m.Count,[math]::Round((Get-CimInstance Win32_OperatingSystem).FreePhysicalMemory/1KB)`;
const coded = s => Buffer.from(s, 'utf16le').toString('base64');
function use() {
  const [priv, ram, n, free] = execSync(`powershell -NoProfile -EncodedCommand ${coded(q)}`).toString().trim().split(' ').map(Number);
  return { priv, ram, n, free };
}
const line = (name, u) => console.log(`     ${name.padEnd(34)} private ${String(u.priv).padStart(5)} MB   in RAM ${String(u.ram).padStart(5)} MB   PC has free ${String(u.free).padStart(6)} MB   ${u.n} processes`);
// The highest it gets in between, which is what a spike is.
let peak = 0;
const watch = spawn('powershell', ['-NoProfile', '-EncodedCommand', coded(`while($true){${q};Start-Sleep -Milliseconds 700}`)]);
watch.stdout.on('data', d => { for (const l of d.toString().trim().split(/\s*\n/)) peak = Math.max(peak, Number(l.split(' ')[0]) || 0); });
const top = name => { console.log(`     highest ${name}: private ${peak} MB`); peak = 0; };

console.log('     settings', extra);
const t0 = Date.now();
const first = launch(at(0)); first.on('exit', c => { ended = 'ended with 0x' + (c >>> 0).toString(16); });
await wait(async () => (await pages()).some(t => t.title === 'Page p0'), 40000);
console.log('     first page after', Date.now() - t0, 'ms');
await sleep(2500); line('1 page', use());
for (let i = 1; i < N; i++) { await tell(at(i)); await js(i, 'born'); await sleep(500); }
await sleep(3000); const full = use(); line(N + ' pages', full);
const born = []; for (let i = 0; i < N; i++) born.push(await js(i, 'born'));
const before = hits;
const walk = async name => {
  let reloaded = 0, ms = [];
  for (let i = N - 1; i >= 0; i--) {                // backwards through the row
    const s = Date.now(); if (i < N - 1) await tell('--do', 'tabs.previous');
    await wait(async () => await js(i, 'document.visibilityState') === 'visible'); ms.push(Date.now() - s);
    if (await js(i, 'born') !== born[i]) reloaded++;
  }
  ms.sort((a, b) => a - b);
  console.log(`     ${name}: ${reloaded} of ${N} reloaded, ${hits - before} requests; middle time ${ms[N / 2]} ms, worst ${ms[N - 1]} ms (starting a second program to ask for it included)`);
  return reloaded;
};
let bad = await walk('going through them'); line('after that', use()); top('while opening and going through them');
await tell('--do', 'tabs.previous'); await sleep(500);              // back round to the last
await sleep(95000);
const t1 = []; for (let i = 0; i < N; i++) t1.push(await js(i, 'ticks')); await sleep(2000);
const t2 = []; for (let i = 0; i < N; i++) t2.push(await js(i, 'ticks'));
console.log(`     paused: ${t1.filter((x, i) => x === t2[i]).length} of ${N - 1} hidden`);
line('after a minute and a half', use());
top('while they rested'); bad += await walk('going through them again'); line('after that', use()); await sleep(1500); top('while coming back'); watch.kill();
await tell('--do', 'file.quit'); await sleep(1500); server.close();
console.log(bad ? `FAIL ${bad} pages had to load again` : 'ok   no page had to load again');
process.exit(bad ? 1 : 0);
