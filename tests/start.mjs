// How long a start takes, and what of: node tests/start.mjs path/to/rusearch.exe '{"shield.on":false}' '{}' …
// Each set of settings in a new folder, and then again in the same one.
import http from 'http'; import fs from 'fs'; import os from 'os'; import path from 'path'; import { spawn } from 'child_process';
const [, , exe, ...sets] = process.argv, sleep = ms => new Promise(r => setTimeout(r, ms));
let came; const server = http.createServer((q, r) => { if (q.url === '/') came?.(); r.setHeader('content-type', 'text/html'); r.end('<!doctype html><title>page</title><p>hello'); });
await new Promise(r => server.listen(0, '127.0.0.1', r));
const url = `http://127.0.0.1:${server.address().port}/`; let bad = 0;
for (const set of sets) {
  const D = fs.mkdtempSync(path.join(os.tmpdir(), 'rs-start-')), T = path.join(D, 'trace.txt');
  fs.writeFileSync(path.join(D, 'settings.json'), JSON.stringify({ 'dns.with': 'system', ...JSON.parse(set) }));
  for (const time of ['new', 'again']) {
    const env = { ...process.env, RUSEARCH_TRACE: T }, t0 = Date.now(), here = new Promise(r => { came = r; });
    const p = spawn(exe, ['--data', D, url], { stdio: 'ignore', env });
    const ok = await Promise.race([here.then(() => true), sleep(60000)]); if (!ok) bad++;
    console.log(ok ? 'ok  ' : 'FAIL', set, time, 'first page asked for after', Date.now() - t0, 'ms');
    await sleep(3000); console.log(fs.readFileSync(T, 'utf8')); fs.writeFileSync(T, '');
    spawn(exe, ['--data', D, '--do', 'file.quit'], { stdio: 'ignore' }); await Promise.race([new Promise(r => p.on('exit', r)), sleep(8000)]); await sleep(1500);
  }
}
process.exit(bad ? 1 : 0);
