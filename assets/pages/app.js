'use strict';
// ---- talking to the browser
const host = window.chrome && window.chrome.webview;
const waiting = new Map(), pushes = {};
let lastId = 0;
function call(verb, more) {
  if (!host) return Promise.reject(new Error('This page only works inside Rusearch.'));
  return new Promise((ok, no) => {
    const id = ++lastId;
    waiting.set(id, [ok, no]);
    host.postMessage({ ...more, id, do: verb });
  });
}
if (host) host.addEventListener('message', e => {
  const m = e.data;
  if (!m || typeof m !== 'object') return;
  if (m.push) { if (pushes[m.push]) pushes[m.push](m); return; }
  const w = waiting.get(m.id);
  if (!w) return;
  waiting.delete(m.id);
  if (m.error !== undefined && m.error !== null) w[1](new Error(String(m.error))); else w[0](m.ok);
});

// ---- small tools
const $ = id => document.getElementById(id);
const main = $('main'), side = $('side');
function h(tag, props, ...kids) {
  const e = document.createElement(tag);
  for (const k in props) {
    const v = props[k];
    if (v === undefined || v === null || v === false) continue;
    if (k.startsWith('on')) e.addEventListener(k.slice(2), v);
    else if (k === 'class') e.className = v;
    else if (k in e && k !== 'list' && !k.includes('-')) e[k] = v;
    else e.setAttribute(k, v === true ? '' : v);
  }
  e.append(...kids.flat().filter(k => k !== null && k !== undefined && k !== false));
  return e;
}
const button = (text, onclick, cls, more) => h('button', { type: 'button', class: cls, onclick, ...more }, text);
const slug = s => s.toLowerCase().replace(/[^a-z0-9]+/g, '-');
const words = s => s.toLowerCase().split(/\s+/).filter(Boolean);
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
const lines = s => s.split('\n').map(x => x.trim()).filter(Boolean);
const plural = (n, one, many) => n.toLocaleString() + ' ' + (n === 1 ? one : many || one + 's');

let toastTimer;
function toast(text, action, run) {
  const t = $('toast');
  t.replaceChildren(h('span', {}, text), ...(action ? [button(action, () => { t.hidden = true; run(); })] : []));
  t.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { t.hidden = true; }, action ? 8000 : 4000);
}
const fail = e => toast(e.message);
/** Runs a verb and says so when it fails. Answers undefined then. */
const ask = (verb, more) => call(verb, more).catch(e => { fail(e); });

/** A button that wants a second press. */
function careful(text, sure, run, cls) {
  let armed = 0;
  const calm = () => { clearTimeout(armed); armed = 0; b.textContent = text; b.classList.remove('sure'); };
  const b = button(text, () => {
    if (armed) { calm(); run(); return; }
    b.textContent = sure; b.classList.add('sure');
    armed = setTimeout(calm, 4000);
  }, cls);
  b.addEventListener('blur', () => armed && calm());
  return b;
}

/** Adds a hundred rows at a time as the end comes near. `next` answers false at the end. */
function pager(box, next) {
  const end = h('div', { class: 'more' });
  box.after(end);
  let busy = false, over = false, eye;
  const near = () => end.isConnected && end.getBoundingClientRect().top < innerHeight + 800;
  const go = async () => {
    if (busy || over) return;
    busy = true;
    do { over = !(await next()); } while (!over && near());
    busy = false;
    if (over) { eye.disconnect(); end.remove(); }
  };
  eye = new IntersectionObserver(s => s.some(x => x.isIntersecting) && go(), { rootMargin: '800px' });
  eye.observe(end);
  go();
  return { stop() { over = true; eye.disconnect(); end.remove(); } };
}

const today = new Date();
const dayName = d => {
  const at = n => new Date(today.getFullYear(), today.getMonth(), today.getDate() - n).toDateString();
  if (d.toDateString() === at(0)) return 'Today';
  if (d.toDateString() === at(1)) return 'Yesterday';
  return d.toLocaleDateString(undefined, { weekday: 'long', day: 'numeric', month: 'long', year: d.getFullYear() === today.getFullYear() ? undefined : 'numeric' });
};
const clock = d => d.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' });
function size(n) {
  if (!(n > 0)) return '0 KB';
  let u = 0;
  n /= 1024;
  while (n >= 1000 && u < 3) { n /= 1024; u++; }
  return (n >= 100 || u === 0 ? Math.ceil(n) : n.toFixed(1)) + ' ' + ['KB', 'MB', 'GB', 'TB'][u];
}
const short = url => url.replace(/^https?:\/\/(www\.)?/, '').replace(/\/$/, '');

/** A link the browser opens in a tab: in front, or behind with Ctrl or the middle button. */
function link(url, title) {
  const go = (e, front) => { e.preventDefault(); ask('open', { url, front }); };
  return h('a', {
    class: 'link', href: /^(https?|file):/i.test(url) ? url : '#', title: title ? title + '\n' + url : url,
    onclick: e => go(e, !(e.ctrlKey || e.metaKey)), onauxclick: e => e.button === 1 && go(e, false),
  }, h('b', { class: 'cut' }, title || short(url)), title && h('span', { class: 'cut quiet small' }, short(url)));
}
const cross = (label, run, cls) => button('×', run, 'plain icon ' + (cls || ''), { title: label, 'aria-label': label });
function searchBox(hint, run) {
  let t;
  return h('input', {
    type: 'search', class: 'find', placeholder: hint, 'aria-label': hint, spellcheck: false, autocomplete: 'off',
    oninput: e => { clearTimeout(t); t = setTimeout(() => run(e.target.value), 80); },
    onkeydown: e => { if (e.key === 'Escape' && e.target.value) { e.preventDefault(); e.target.value = ''; run(''); } },
  });
}
/** The list down the left, a drop-down when narrow. rows: [id, label, depth] */
function sideList(label, rows, on, go) {
  const item = ([id, text, depth]) => h('a', {
    href: '#' + encodeURIComponent(id), class: depth ? 'in' + Math.min(depth, 3) : '', title: text, 'aria-current': id === on ? 'true' : null,
    onclick: e => { e.preventDefault(); go(id); },
  }, text);
  side.hidden = false;
  side.setAttribute('aria-label', label);
  side.replaceChildren(h('div', {}, rows.map(item)), h('select', { 'aria-label': label, onchange: e => go(e.target.value) },
    rows.map(([id, text, depth]) => h('option', { value: id, selected: id === on }, '\u2003'.repeat(depth || 0) + text))));
}
addEventListener('keydown', e => {
  const box = document.querySelector('.find');
  if (e.key === '/' && box && !e.ctrlKey && !e.altKey && !e.target.closest('input,textarea,select')) { e.preventDefault(); box.focus(); box.select(); }
});

const PAGES = [['history', 'History'], ['bookmarks', 'Bookmarks'], ['downloads', 'Downloads'], ['extensions', 'Extensions'], ['sites', 'Sites'], ['settings', 'Settings']];
const here = location.pathname.slice(1).replace(/\/$/, '') || 'settings';

// ---- settings
const settingsPage = () => {
  let S, defs, cmds, sections, on, query = '', dirty = 0;
  const EXTRA = [['shortcuts', 'Shortcuts'], ['clear-data', 'Clear data'], ['advanced', 'Advanced'], ['about', 'About']];
  const FINDABLE = [
    ['clear-data', 'Clear browsing data', 'History, cookies, cache, saved passwords, form entries and downloads'],
    ['advanced', 'Edit settings as text', 'JSON, all at once'],
    ['advanced', 'Export or import settings', 'A file you can keep or move to another PC'],
    ['advanced', 'Reset all settings', 'Everything back to how it came'],
    ['about', 'Make Rusearch your default browser', 'Opens Windows settings'],
    ['about', 'Version and memory', ''],
  ];
  const results = h('div');
  const find = searchBox('Search settings and shortcuts', q => { query = q; draw(); });
  document.title = 'Settings';

  function take(s) {
    s.profile ??= S?.profile;
    S = s;
    defs = new Map(s.settings.map(d => [d.key, d]));
    cmds = new Map(s.keys.map(c => [c.id, c]));
    sections = [...new Set(s.settings.map(d => d.page))].map(p => [slug(p), p]).concat(EXTRA);
    restartBar();
  }
  function restartBar() {
    const bar = $('restart');
    if (bar.hidden === !S.restart) return;
    bar.hidden = !S.restart;
    bar.replaceChildren(h('span', {}, 'Restart to finish'), button('Restart now', () => ask('restart')));
  }

  // -- one setting
  function row(d) {
    const id = 'c-' + d.key, bad = h('p', { class: 'bad', role: 'alert', hidden: true });
    let sent;
    const send = async value => {
      dirty++; sent = value;
      try {
        const r = await call('settings.set', { key: d.key, value });
        d.value = value;
        bad.hidden = true; box.removeAttribute('aria-invalid');
        if (r && r.restart) { S.restart = true; restartBar(); }
        if (r && r.notes) { S.notes = r.notes; for (const n of document.querySelectorAll('.note')) n.textContent = r.notes[n.closest('.row').id.slice(2)] || ''; }
      } catch (e) {
        bad.textContent = e.message; bad.hidden = false; box.setAttribute('aria-invalid', 'true');
      }
      dirty--; sent = undefined;
      mark();
    };
    // While dragging, at most one change every 60 ms, and always the last one.
    let held, timer = 0;
    const drag = v => { held = v; if (!timer) timer = setTimeout(() => { timer = 0; if (!same(held, d.value)) send(held); }, 60); };
    const once = v => { if (!same(v, sent) && (!same(v, d.value) || !bad.hidden)) send(v); }; // Enter and leaving both tell
    let box, kids, put, tall = false, wide = false;
    const typed = (v, read) => { // text goes when you leave the field, press Enter, or leave the page
      box.addEventListener('change', () => once(read()));
      box.flush = () => { if (!same(read(), d.value)) once(read()); };
      if (box.localName === 'input') box.addEventListener('keydown', e => { if (e.key === 'Enter') box.flush(); });
      put = v;
    };
    if (d.type === 'bool') {
      box = h('input', { type: 'checkbox', class: 'switch', role: 'switch', id, onchange: () => send(box.checked).then(() => { box.checked = d.value; }) });
      put = v => { box.checked = v; };
      kids = [box];
    } else if (d.type === 'int') {
      wide = true;
      const fit = n => Math.min(d.max, Math.max(d.min, Math.round(n)));
      const bar = h('input', { type: 'range', min: d.min, max: d.max, step: d.step, 'aria-label': d.title, oninput: () => { box.value = bar.value; drag(+bar.value); } });
      box = h('input', { type: 'number', id, min: d.min, max: d.max, step: d.step });
      const read = () => box.value === '' ? d.value : fit(+box.value);
      typed(v => { box.value = v; bar.value = v; }, read);
      box.addEventListener('change', () => put(read()));
      kids = [bar, box, h('span', { class: 'unit' }, d.unit)];
    } else if (d.type === 'choice') {
      box = h('select', { id, onchange: () => send(box.value) }, d.options.map(([v, t]) => h('option', { value: v }, t)));
      put = v => { box.value = v; };
      kids = [box];
    } else if (d.type === 'color') {
      const tidy = s => {
        s = s.trim().toLowerCase();
        if (/^#?[0-9a-f]{3}$/.test(s)) s = s.replace(/[0-9a-f]/g, '$&$&');
        return /^[0-9a-f]{6}$/.test(s) ? '#' + s : s;
      };
      const well = h('input', { type: 'color', 'aria-label': d.title + ', pick', oninput: () => { box.value = well.value; drag(well.value); } });
      box = h('input', { type: 'text', id, class: 'hex code', placeholder: 'automatic', spellcheck: false, maxLength: 7 });
      typed(v => { box.value = v; if (v) well.value = v; well.title = v || 'Automatic'; }, () => tidy(box.value));
      box.addEventListener('change', () => { box.value = tidy(box.value); if (/^#[0-9a-f]{6}$/.test(box.value)) well.value = box.value; });
      kids = [well, box];
    } else if (d.type === 'list') {
      tall = true;
      box = h('textarea', { id, class: 'code', placeholder: d.hint, spellcheck: false });
      typed(v => { box.value = v.join('\n'); box.rows = Math.min(12, Math.max(3, v.length + 1)); }, () => lines(box.value));
      kids = [box];
    } else if (d.key === 'start.hotkey') {
      const rec = recorder(() => d.value, async k => { await send(k); put(d.value); return bad.hidden ? '' : bad.textContent; }, null);
      box = rec.button; box.id = id;
      put = rec.draw;
      kids = [box];
    } else {
      wide = true;
      box = h('input', { type: 'text', id, placeholder: d.hint, spellcheck: false, autocomplete: 'off' });
      typed(v => { box.value = v; }, () => box.value.trim());
      kids = [box];
      if (d.type === 'folder' || d.type === 'file') kids.push(button('Choose…', async () => {
        const p = await ask('pick', { folder: d.type === 'folder' });
        if (p) { put(p); once(p); }
      }));
    }
    const undo = button('↺', async () => {
      clearTimeout(timer); timer = 0;
      const s = await ask('settings.reset', { key: d.key });
      if (!s) return;
      const now = s.settings.find(x => x.key === d.key);
      S.restart = s.restart; restartBar();
      d.value = now.value; put(d.value); bad.hidden = true; box.removeAttribute('aria-invalid'); mark();
      box.focus();
    }, 'plain icon undo', { title: 'Back to how it came', 'aria-label': 'Reset ' + d.title });
    const e = h('div', { class: 'row' + (tall ? ' tall' : '') + (wide ? ' wide' : ''), id: 'r-' + d.key },
      h('div', { class: 'what' }, h('label', { htmlFor: id }, d.title, d.restart && h('span', { class: 'tag' }, 'after a restart')),
        d.detail && h('p', { id: 'd-' + d.key }, d.detail), h('p', { class: 'note' }, (S.notes || {})[d.key] || ''), bad),
      h('div', { class: 'has' }, undo, kids));
    if (d.detail) box.setAttribute('aria-describedby', 'd-' + d.key);
    const mark = () => e.classList.toggle('changed', !same(d.value, d.default));
    put(d.value); mark();
    return e;
  }

  // -- shortcuts
  // keyCode, not code: on Windows it is the virtual key the browser itself will
  // see, so what you press is what works on every keyboard layout.
  const NAMES = { 9: 'Tab', 13: 'Enter', 27: 'Escape', 32: 'Space', 33: 'PageUp', 34: 'PageDown', 35: 'End', 36: 'Home', 37: 'Left', 38: 'Up', 39: 'Right', 40: 'Down', 45: 'Insert', 46: 'Delete', 8: 'Backspace', 186: ';', 187: '=', 188: ',', 189: '-', 190: '.', 191: '/', 192: '`', 219: '[', 220: '\\', 221: ']', 222: "'", 107: 'Plus', 109: 'Minus' };
  const nameOf = c => NAMES[c] || (c >= 112 && c <= 135 ? 'F' + (c - 111) : (c >= 48 && c <= 57) || (c >= 65 && c <= 90) ? String.fromCharCode(c) : '');
  const comboOf = (e, name) => (e.ctrlKey ? 'Ctrl+' : '') + (e.altKey ? 'Alt+' : '') + (e.shiftKey ? 'Shift+' : '') + name;
  let recording = null;
  function recorder(value, save, say) {
    const b = button('', () => recording === b ? stop() : start(), 'key');
    const draw = () => {
      const v = value();
      b.textContent = recording === b ? 'Press the keys' : v || 'None';
      b.classList.toggle('on', recording === b);
      b.classList.toggle('none', !v && recording !== b);
    };
    const start = () => {
      if (recording) recording.stop();
      recording = b; call('keys.record', { on: true }).catch(() => {}); if (say) say(''); draw();
    };
    const stop = () => { if (recording !== b) return; recording = null; call('keys.record', { on: false }).catch(() => {}); draw(); };
    b.stop = stop;
    b.addEventListener('blur', stop);
    b.addEventListener('keyup', e => { if (recording === b) e.preventDefault(); }); // Space would press the button again
    b.addEventListener('keydown', async e => {
      if (recording !== b) return;
      const mods = e.ctrlKey || e.altKey || e.shiftKey || e.metaKey;
      if (e.keyCode === 9 && !e.ctrlKey && !e.altKey) return; // Tab moves on, and that stops it
      e.preventDefault(); e.stopPropagation();
      if ([16, 17, 18, 91, 92, 93, 229].includes(e.keyCode)) { b.textContent = comboOf(e, '…'); return; }
      if (e.repeat) return;
      if (e.keyCode === 27 && !mods) return stop();
      if ((e.keyCode === 8 || e.keyCode === 46) && !mods) { stop(); return save(''); }
      const name = e.metaKey ? '' : nameOf(e.keyCode);
      if (!name) { b.textContent = "Can't use that key"; return; }
      if (!e.ctrlKey && !e.altKey && !/^F\d+$/.test(name)) { b.textContent = 'Add Ctrl or Alt'; return; }
      stop();
      save(comboOf(e, name));
    });
    draw();
    return { button: b, draw };
  }
  addEventListener('blur', () => recording && recording.stop());

  // Defaults are written by hand, "Alt+Shift+D" or "Shift+Alt+D"; keys come back in one order.
  const tidyKey = k => {
    const p = k.split(/\+(?=.)/), last = p.pop();
    return ['Ctrl', 'Alt', 'Shift'].filter(m => p.includes(m)).map(m => m + '+').join('') + last;
  };
  function keyRow(c) {
    const note = h('p', { class: 'bad', role: 'alert', hidden: true });
    const say = (text, ...more) => { note.replaceChildren(text, ...more); note.hidden = !text; };
    const mark = () => { rec.draw(); e.classList.toggle('changed', c.key !== tidyKey(c.default)); };
    const save = async key => {
      const other = key && S.keys.find(o => o !== c && o.key === key);
      if (other) {
        say(`${key} already runs “${other.title}”. `, button('Use it here instead', async () => {
          try {
            await call('keys.set', { cmd: other.id, key: '' });
            other.key = '';
            const r = document.getElementById('r-' + other.id);
            if (r) r.mark();
          } catch (e) { return say(e.message); }
          save(key);
        }));
        return;
      }
      try { await call('keys.set', { cmd: c.id, key }); c.key = key; say(''); } catch (x) { say(x.message); }
      mark();
    };
    const rec = recorder(() => c.key, save, say);
    rec.button.setAttribute('aria-label', 'Change the key for ' + c.title);
    const e = h('div', { class: 'row', id: 'r-' + c.id },
      h('div', { class: 'what' }, h('span', { class: 'name' }, c.title), note),
      h('div', { class: 'has' },
        button('↺', () => save(tidyKey(c.default)), 'plain icon undo', { title: 'Back to ' + (c.default || 'none'), 'aria-label': 'Reset the key for ' + c.title }),
        rec.button));
    e.mark = mark;
    mark();
    return e;
  }

  // -- sections
  const group = (title, rows) => [h('h2', {}, title), ...rows];
  function grouped(list, by, make) {
    const out = new Map();
    for (const x of list) { const g = by(x); if (!out.has(g)) out.set(g, []); out.get(g).push(make(x)); }
    return [...out].flatMap(([g, rows]) => group(g, rows));
  }
  const paint = {
    shortcuts: () => [
      h('p', { class: 'quiet' }, 'Press a key’s button, then the new keys. Backspace leaves none, Esc changes nothing.'),
      grouped(S.keys, c => c.section, keyRow),
      h('div', { class: 'acts' }, careful('Reset all shortcuts', 'Press again to reset them all', async () => { const s = await ask('keys.reset'); if (s) { take(s); draw(); toast('Shortcuts reset'); } })),
    ],
    'clear-data': () => {
      const kinds = [['history', 'History', true], ['downloads', 'The list of downloads', true, 'Your files stay'], ['cookies', 'Cookies and site data', false, 'Signs you out of sites'], ['cache', 'Cached images and files', true], ['passwords', 'Saved passwords', false], ['autofill', 'Addresses and form entries', false]];
      const boxes = kinds.map(([v, , yes]) => h('input', { type: 'checkbox', value: v, checked: yes, onchange: () => { go.disabled = !boxes.some(b => b.checked); } }));
      const since = h('select', { 'aria-label': 'From' }, [['hour', 'The last hour'], ['day', 'The last day'], ['week', 'The last week'], ['all', 'All time']].map(([v, t]) => h('option', { value: v }, t)));
      const go = careful('Clear', 'Press again to clear', async () => {
        go.disabled = true;
        const r = await call('clear', { what: boxes.filter(b => b.checked).map(b => b.value), since: since.value }).then(() => true, fail);
        go.disabled = false;
        if (r) toast('Cleared');
      });
      return [h('div', { class: 'checks' }, kinds.map(([, t, , more], i) => h('label', {}, boxes[i], h('span', {}, t, more && h('span', { class: 'quiet small' }, ' · ' + more))))),
        h('div', { class: 'acts' }, since, go),
        ...(S.profile ? [h('p', { class: 'quiet small' }, `Clears the profile “${S.profile}” only. Each profile has its own history, cookies and passwords; the list of downloads is shared.`)] : []),
        h('p', { class: 'quiet small' }, 'To clear things each time you quit, see ', h('a', { href: '#key=privacy.exitHistory' }, 'What is kept'), '.')];
    },
    advanced: () => {
      const bad = h('p', { class: 'bad', role: 'alert' });
      const text = h('textarea', { class: 'code', rows: 16, spellcheck: false, 'aria-label': 'Settings as JSON', oninput: () => { save.disabled = false; } });
      const load = async () => { const r = await ask('settings.raw'); if (r) { text.value = r.text; save.disabled = true; bad.textContent = ''; } };
      const save = button('Save', async () => {
        try { JSON.parse(text.value); } catch (e) { bad.textContent = 'Not valid JSON: ' + e.message; return; }
        try { take(await call('settings.setRaw', { text: text.value })); toast('Saved'); load(); } catch (e) { bad.textContent = e.message; }
      }, 'main', { disabled: true });
      load();
      return [
        group('As text', [h('p', { class: 'quiet small' }, 'Only what you changed is written here. Take a line out and that setting goes back to how it came.'),
          h('div', { class: 'acts' }, text), bad, h('div', { class: 'acts' }, save, button('Undo edits', load))]),
        group('Move to another PC', [h('div', { class: 'acts' },
          button('Export…', async () => { const r = await ask('settings.export'); if (r && r.path) toast('Saved to ' + r.path); }),
          button('Import…', async () => { const s = await ask('settings.import'); if (s && s.settings) { take(s); draw(); toast('Settings imported'); } }))]),
        group('Start over', [h('div', { class: 'acts' }, careful('Reset all settings', 'Press again to reset everything', async () => { const s = await ask('settings.reset', { all: true }); if (s) { take(s); draw(); toast('Settings reset'); } }))]),
      ];
    },
    about: () => {
      const a = S.about || {}, list = h('dl');
      const KIND = { own: 'Rusearch itself', browser: 'Chromium itself', gpu: 'Graphics', renderer: 'Pages and extensions', utility: 'Helpers', other: 'Other' };
      const fill = () => list.replaceChildren(...[
        ['Rusearch', S.version], ['Engine', S.engine], ['Tabs open', a.tabs], ['Pages loaded', a.live], ['Memory in use', a.memoryMB === undefined ? undefined : Math.round(a.memoryMB).toLocaleString() + ' MB'],
        ...(a.memoryBy || []).map(p => [(KIND[p.kind] || p.kind) + (p.n > 1 ? ' (' + p.n + ')' : ''), p.mb.toLocaleString() + ' MB', 'sub']),
      ].filter(x => x[1] !== undefined).flatMap(([t, v, c]) => [h('dt', { class: c }, t), h('dd', {}, String(v))]));
      fill();
      return [list, h('div', { class: 'acts' }, button('Make default browser…', () => ask('default.browser'), 'main'),
        button('Refresh', async () => { const s = await ask('settings.get'); if (s) { take(s); draw(); } })),
        h('p', { class: 'quiet small' }, 'Based on Search by driceroland, under the MIT licence.')];
    },
  };

  function draw(focusKey) {
    if (recording) recording.stop();
    flush();
    const q = words(query);
    sideList('Sections', sections, q.length ? '' : on, id => { query = find.value = ''; if (location.hash === '#' + id) { on = id; draw(); } else location.hash = id; scrollTo(0, 0); });
    if (q.length) {
      const hit = (...t) => { const all = t.join(' ').toLowerCase(); return q.every(w => all.includes(w)); };
      const a = S.settings.filter(d => hit(d.title, d.detail, d.key, d.page, d.group, d.type === 'choice' ? d.options.map(o => o[1]).join(' ') : ''));
      const b = S.keys.filter(c => hit(c.title, c.section, c.key, c.id, 'shortcut'));
      const c = FINDABLE.filter(f => hit(f[1], f[2]));
      results.replaceChildren(...grouped(a, d => d.page + ' · ' + d.group, row), ...grouped(b, x => 'Shortcuts · ' + x.section, keyRow),
        ...(c.length ? group('Also', c.map(([to, t, more]) => h('div', { class: 'row' }, h('div', { class: 'what' }, h('span', { class: 'name' }, t), more && h('p', {}, more)), button('Go', () => { query = find.value = ''; if (on === to) draw(); else location.hash = to; })))) : []));
      if (!results.childNodes.length) results.append(h('p', { class: 'empty' }, `Nothing matches “${query.trim()}”.`));
      return;
    }
    const title = sections.find(s => s[0] === on)[1];
    results.replaceChildren(h('h1', {}, title), ...(paint[on] ? paint[on]() : grouped(S.settings.filter(d => d.page === title), d => d.group, row)).flat());
    if (focusKey) {
      const e = document.getElementById('r-' + focusKey);
      if (e) { e.scrollIntoView({ block: 'center' }); e.classList.add('lit'); const c = e.querySelector('.has input,.has select,.has textarea,.key'); if (c) c.focus({ preventScroll: true }); }
    }
  }
  /** Sends what is typed but not yet left, before its field goes. */
  function flush() { for (const e of results.querySelectorAll('input,textarea')) if (e.flush) e.flush(); }
  function route() {
    const a = decodeURIComponent(location.hash.slice(1));
    let focus = null;
    query = find.value = '';
    if (a.startsWith('key=')) {
      focus = a.slice(4);
      on = defs.has(focus) ? slug(defs.get(focus).page) : cmds.has(focus) ? 'shortcuts' : sections[0][0];
    } else on = sections.some(s => s[0] === a) ? a : a === 'clear' ? 'clear-data' : sections[0][0];
    draw(focus);
  }
  /** Something else may have changed a setting: a drag, a menu, another window. */
  async function refresh() {
    const busy = document.activeElement;
    if (dirty || recording || on === 'advanced' || (busy && results.contains(busy) && busy.matches('input:not([type=checkbox]),textarea,select'))) return;
    const s = await call('settings.get').catch(() => null);
    if (!s || dirty) return;
    const changed = !same([s.settings, s.keys], [S.settings, S.keys]);
    take(s);
    if (changed) { const y = scrollY; draw(); scrollTo(0, y); }
  }
  addEventListener('hashchange', route);
  addEventListener('pagehide', flush);
  document.addEventListener('visibilitychange', () => document.hidden ? flush() : S && refresh());
  pushes.settings = () => S && refresh();
  main.append(find, results);
  call('settings.get').then(s => { take(s); route(); }, e => main.append(h('p', { class: 'empty' }, e.message)));
};

// ---- history
const historyPage = () => {
  let list, q = '', turn = 0;
  const box = h('div');
  const find = searchBox('Search history', v => { q = v.trim(); start(); });
  function start() {
    if (list) list.stop();
    const mine = ++turn;
    let count = 0, day = '', into = null, first = true;
    list = pager(box, async () => {
      const r = await ask('history.list', { q, skip: count });
      if (mine !== turn) return false;
      if (first) { box.replaceChildren(); first = false; }
      if (!r) return false;
      for (const e of r.rows) {
        const at = new Date(e.last * 1000), d = dayName(at);
        if (d !== day) { day = d; into = h('section', { class: 'group' }, h('h2', {}, d)); box.append(into); }
        const line = h('div', { class: 'item' }, h('time', { dateTime: at.toISOString() }, clock(at)), link(e.url, e.title),
          cross('Remove from history', async () => {
            if (await call('history.remove', { url: e.url }).then(() => true, fail)) {
              if (mine === turn) count--;
              const group = line.parentNode, next = line.nextElementSibling || line.previousElementSibling;
              line.remove();
              if (next && next.querySelector('button')) next.querySelector('button').focus();
              if (group.childElementCount === 1) group.remove();
            }
          }, 'late'));
        into.append(line);
      }
      count += r.rows.length;
      if (!count) box.append(h('p', { class: 'empty' }, q ? `Nothing matches “${q}”.` : 'Pages you visit are listed here.'));
      return r.more && r.rows.length > 0;
    });
  }
  main.append(h('div', { class: 'head' }, h('h1', {}, 'History'), h('a', { href: '/settings#clear-data', class: 'quiet' }, 'Clear browsing data…')), find, box);
  find.focus();
  start();
};

// ---- bookmarks
const bookmarksPage = () => {
  let rows = [], folder = null, q = '', list;
  const box = h('div'), extra = h('div');
  const find = searchBox('Search bookmarks', v => { q = v; draw(); });
  const inside = (f, of) => f === of || f.startsWith(of + '/');
  const names = h('datalist', { id: 'folders' });
  const load = async () => { const r = await ask('bookmarks.list'); if (r) { rows = r.rows; draw(); } };
  function folders() {
    const all = new Set();
    for (const r of rows) { let at = ''; for (const p of r.folder.split('/').filter(Boolean)) { at = at ? at + '/' + p : p; all.add(at); } }
    return [...all].sort((a, b) => a.localeCompare(b, undefined, { sensitivity: 'base', numeric: true }));
  }
  function draw() {
    if (list) list.stop();
    const all = folders();
    if (folder && !all.includes(folder)) folder = null;
    names.replaceChildren(...all.map(f => h('option', { value: f })));
    if (all.length) sideList('Folders', [['*', 'All bookmarks'], ['-', 'In no folder']].concat(all.map(f => ['/' + f, f.split('/').pop(), f.split('/').length - 1])),
      folder === null ? '*' : folder === '' ? '-' : '/' + folder, id => { folder = id === '*' ? null : id === '-' ? '' : id.slice(1); draw(); scrollTo(0, 0); });
    else side.hidden = true;
    const w = words(q);
    const shown = rows.filter(r => (folder === null || (folder === '' ? !r.folder : inside(r.folder, folder))) && w.every(x => (r.title + ' ' + r.url + ' ' + r.folder).toLowerCase().includes(x)));
    const by = new Map();
    for (const r of shown) { if (!by.has(r.folder)) by.set(r.folder, []); by.get(r.folder).push(r); }
    const flat = [...by].sort((a, b) => a[0].localeCompare(b[0], undefined, { sensitivity: 'base', numeric: true })).flatMap(x => x[1]);
    box.replaceChildren();
    if (!flat.length) { box.append(h('p', { class: 'empty' }, w.length ? `Nothing matches “${q.trim()}”.` : 'No bookmarks yet. Ctrl+D keeps the page you’re on, or bring yours from another browser.')); return; }
    let at = 0, last = null, into;
    list = pager(box, async () => {
      for (const r of flat.slice(at, at + 100)) {
        if (r.folder !== last) { last = r.folder; into = h('section', { class: 'group' }, h('h2', {}, last ? last.split('/').join(' / ') : 'In no folder')); box.append(into); }
        into.append(item(r));
      }
      at += 100;
      return at < flat.length;
    });
  }
  function item(r) {
    const line = h('div', { class: 'item' }, link(r.url, r.title),
      h('div', { class: 'acts late' }, button('Edit', () => { const f = form(r, () => f.replaceWith(line)); line.replaceWith(f); f.querySelector('input').focus(); }, 'plain'),
        cross('Remove bookmark', async () => {
          if (!await call('bookmarks.remove', { url: r.url }).then(() => true, fail)) return;
          await load();
          toast('Bookmark removed', 'Undo', async () => { await ask('bookmarks.save', { old: null, url: r.url, title: r.title, folder: r.folder }); load(); });
        })));
    return line;
  }
  function form(r, close) {
    const input = (v, more) => h('input', { type: 'text', value: v, spellcheck: false, autocomplete: 'off', ...more });
    const title = input(r ? r.title : '', { spellcheck: true }), url = input(r ? r.url : '', { placeholder: 'https://' }), into = input(r ? r.folder : folder || '', { list: 'folders', placeholder: 'None. A/B puts B inside A' });
    const bad = h('p', { class: 'bad', role: 'alert', hidden: true });
    const save = async () => {
      let u = url.value.trim();
      if (!u) { bad.textContent = 'An address is needed.'; bad.hidden = false; url.focus(); return; }
      if (!/^[a-z][a-z0-9+.-]*:/i.test(u) || /^[^/:]+:\d+(\/|$)/.test(u)) u = 'https://' + u;
      const clean = into.value.split('/').map(x => x.trim()).filter(Boolean).join('/');
      try { await call('bookmarks.save', { old: r ? r.url : null, url: u, title: title.value.trim() || short(u), folder: clean }); close(); load(); } catch (e) { bad.textContent = e.message; bad.hidden = false; }
    };
    return h('div', { class: 'card', onkeydown: e => { if (e.key === 'Enter' && e.target.localName === 'input') save(); else if (e.key === 'Escape') { e.preventDefault(); close(); } } },
      h('label', {}, h('span', {}, 'Name'), title), h('label', {}, h('span', {}, 'Address'), url), h('label', {}, h('span', {}, 'Folder'), into), bad,
      h('div', { class: 'acts' }, button('Save', save, 'main'), button('Cancel', close)));
  }
  const added = r => { if (r && r.added !== undefined) { toast(r.added ? plural(r.added, 'bookmark') + ' added' : 'Nothing new to add'); extra.replaceChildren(); load(); } };
  const open = make => { if (extra.firstChild) extra.replaceChildren(); else extra.append(make()); };
  const add = () => { const f = form(null, () => extra.replaceChildren()); extra.replaceChildren(f); f.querySelector('input').focus(); };
  const bring = () => open(() => {
    const from = h('div', { class: 'acts' }, h('span', { class: 'quiet' }, 'Looking for browsers…'));
    ask('bookmarks.browsers').then(r => {
      const all = (r && r.rows) || [];
      from.replaceChildren(...all.map(b => button(b.name, async e => { const t = e.currentTarget; t.disabled = true; added(await ask('bookmarks.importBrowser', { index: b.index })); t.disabled = false; })),
        ...(all.length ? [] : [h('span', { class: 'quiet' }, 'No other browser was found on this PC.')]));
    });
    return h('div', { class: 'card' }, h('div', {}, 'From a browser on this PC'), from, h('div', {}, 'From a file another browser exported'),
      h('div', { class: 'acts' }, button('Choose a file…', async () => added(await ask('bookmarks.importFile')))));
  });
  main.append(h('div', { class: 'head' }, h('h1', {}, 'Bookmarks'), button('Add', add), button('Import…', bring),
    button('Export…', async () => { const r = await ask('bookmarks.export'); if (r && r.path) toast('Saved to ' + r.path); })), extra, find, box, names);
  document.addEventListener('visibilitychange', () => { if (!document.hidden && !document.querySelector('.card')) load(); });
  pushes.bookmarks = () => { if (!document.querySelector('.card')) load(); };
  // The bookmark bar's Edit comes here as #edit=address. The hash is dropped so that the same one can come again.
  const edit = () => {
    const m = /^#edit=(.+)/.exec(location.hash);
    if (!m) return;
    history.replaceState(null, '', location.pathname);
    let url; try { url = decodeURIComponent(m[1]); } catch { return; }
    const r = rows.find(x => x.url === url);
    if (!r) return;
    const f = form(r, () => extra.replaceChildren()); extra.replaceChildren(f); scrollTo(0, 0); f.querySelector('input').focus();
  };
  addEventListener('hashchange', () => load().then(edit));
  load().then(edit);
};

// ---- downloads
const downloadsPage = () => {
  const box = h('div'), lineOf = new Map();
  const clear = button('Clear list', async () => { await ask('downloads.clear'); load(); });
  let shown = 100, latest = [];
  const more = button('Show more', () => { shown += 100; draw(latest); });
  const act = (id, what) => ask('downloads.do', { item: id, what }).then(load);
  const load = async () => { const r = await ask('downloads.list'); if (r) draw(r.rows); };
  const live = r => r.state === 'running' || r.state === 'paused';
  function note(r) {
    const got = r.total > 0 ? size(r.got) + ' of ' + size(r.total) : size(r.got);
    if (r.state === 'running') {
      const left = r.speed > 0 && r.total > r.got ? (r.total - r.got) / r.speed : 0;
      const wait = !left ? '' : left < 60 ? ' · ' + plural(Math.ceil(left), 'second') + ' left' : left < 3600 ? ' · ' + plural(Math.ceil(left / 60), 'minute') + ' left' : ' · ' + plural(Math.ceil(left / 3600), 'hour') + ' left';
      return got + (r.speed > 0 ? ' · ' + size(r.speed) + '/s' : '') + wait;
    }
    if (r.state === 'paused') return 'Paused · ' + got;
    const when = r.when ? ' · ' + dayName(new Date(r.when * 1000)) + ', ' + clock(new Date(r.when * 1000)) : '';
    if (r.state === 'done') return (r.exists ? size(r.total > 0 ? r.total : r.got) : 'No longer in its folder') + when;
    return (r.state === 'failed' ? 'Failed' : 'Cancelled') + when;
  }
  function make(r) {
    const b = (t, what, cls) => button(t, () => act(r.id, what), cls);
    const acts = r.state === 'running' ? [b('Pause', 'pause'), b('Cancel', 'cancel')] : r.state === 'paused' ? [b('Resume', 'resume'), b('Cancel', 'cancel')]
      : r.state === 'done' ? (r.exists ? [b('Open', 'open'), b('Show in folder', 'show', 'plain')] : [b('Download again', 'retry')]) : [b('Try again', 'retry')];
    const info = h('p', {}), bar = live(r) ? h('progress', { 'aria-label': r.name }) : null;
    const e = h('div', { class: 'item dl' }, h('div', { class: 'what' }, h('span', { class: 'cut' + (r.state === 'done' && !r.exists ? ' gone' : ''), title: r.path || r.name }, r.name), bar, info,
      h('p', { class: 'cut', title: r.url }, short(r.url))), h('div', { class: 'acts' }, acts, live(r) ? null : cross('Remove from the list', () => act(r.id, 'remove'))));
    e.kind = r.state + r.exists;
    e.fill = r => { info.textContent = note(r); if (bar) { if (r.total > 0) { bar.max = r.total; bar.value = r.got; } else if (r.state === 'running') bar.removeAttribute('value'); else { bar.max = 1; bar.value = 0; } } };
    return e;
  }
  function draw(rows) {
    latest = rows;
    clear.disabled = !rows.some(r => !live(r));
    more.hidden = rows.length <= shown;
    const want = rows.slice(0, shown), ids = new Set(want.map(r => r.id));
    for (const [id, e] of lineOf) if (!ids.has(id)) { e.remove(); lineOf.delete(id); }
    let at = box.firstChild;
    if (at && at.className === 'empty') { at.remove(); at = null; }
    for (const r of want) {
      let e = lineOf.get(r.id);
      if (!e || e.kind !== r.state + r.exists) {
        const n = make(r), had = e && e.contains(document.activeElement);
        if (e) { if (at === e) at = n; e.replaceWith(n); }
        lineOf.set(r.id, e = n);
        if (had) { const f = n.querySelector('button'); if (f) f.focus(); }
      }
      e.fill(r);
      if (at === e) at = e.nextSibling; else box.insertBefore(e, at);
    }
    if (!want.length) box.append(h('p', { class: 'empty' }, 'Files you download are listed here.'));
  }
  pushes.downloads = m => draw(m.rows);
  main.append(h('div', { class: 'head' }, h('h1', {}, 'Downloads'), h('a', { href: '/settings#key=downloads.folder', class: 'quiet' }, 'Change folder'), clear), box, h('div', { class: 'acts' }, more));
  document.addEventListener('visibilitychange', () => document.hidden || load());
  load();
};

// ---- extensions
const extensionsPage = () => {
  const box = h('div'), bad = h('p', { class: 'bad', role: 'alert' });
  const off = h('p', { hidden: true }, 'Extensions are turned off. ', h('a', { href: '/settings#key=engine.extensions' }, 'Turn them on'), ' and restart.');
  const field = h('input', { type: 'text', class: 'grow', placeholder: 'A Chrome Web Store link or ID', 'aria-label': 'A Chrome Web Store link or ID', spellcheck: false, autocomplete: 'off', onkeydown: e => e.key === 'Enter' && add.click() });
  const work = async (b, verb, more) => {
    bad.textContent = ''; b.disabled = true;
    const text = b.textContent; b.textContent = 'Adding…';
    try { await call(verb, more); if (verb === 'extensions.add') field.value = ''; } catch (e) { bad.textContent = e.message; }
    b.disabled = false; b.textContent = text;
    load();
  };
  const add = button('Add', () => field.value.trim() ? work(add, 'extensions.add', { text: field.value.trim() }) : field.focus(), 'main');
  const folder = button('Add a folder…', () => work(folder, 'extensions.addFolder'));
  const load = async () => {
    const r = await ask('extensions.list');
    if (!r) return;
    off.hidden = r.possible;
    add.disabled = folder.disabled = field.disabled = !r.possible;
    box.replaceChildren(...r.rows.map((x, i) => {
      const sw = h('input', { type: 'checkbox', class: 'switch', role: 'switch', id: 'x' + i, checked: x.enabled, disabled: !r.possible,
        onchange: () => call('extensions.enable', { item: x.id, on: sw.checked }).catch(e => { fail(e); sw.checked = !sw.checked; }) });
      return h('div', { class: 'row' }, h('div', { class: 'what' }, h('label', { htmlFor: 'x' + i }, x.name), h('p', { class: 'code' }, x.id)),
        h('div', { class: 'has' }, careful('Remove', 'Press again', async () => { await ask('extensions.remove', { item: x.id }); load(); }, 'plain'), sw));
    }));
    if (!r.rows.length) box.append(h('p', { class: 'empty' }, 'No extensions yet.'));
  };
  const store = 'https://chromewebstore.google.com/';
  main.append(h('div', { class: 'head' }, h('h1', {}, 'Extensions')), h('p', { class: 'quiet' }, 'Find one in the ', h('a', { href: store, onclick: e => { e.preventDefault(); ask('open', { url: store, front: true }); } }, 'Chrome Web Store'), ' and paste its link here.'),
    off, h('div', { class: 'acts' }, h('div', { class: 'what' }, field), add, folder), bad, box);
  pushes.extensions = load;
  load();
};

// ---- sites
const sitesPage = () => {
  const box = h('div'), extra = h('div');
  let rows = [];
  const tidy = s => s.trim().toLowerCase().replace(/^[a-z]+:\/\//, '').replace(/[/?#].*$/, '').replace(/^www\./, '').replace(/:\d+$/, '');
  const about = r => [r.hide && r.hide.length && plural(r.hide.length, 'thing') + ' hidden', r.css && 'own CSS', r.js && 'own JavaScript', r.zoom && 'zoom ' + r.zoom + '%', r.dark === true && 'darkened', r.dark === false && 'never darkened'].filter(Boolean).join(' · ');
  const load = async () => {
    const r = await ask('sites.list');
    if (!r) return;
    rows = r.rows;
    box.replaceChildren(...rows.map(item));
    if (!rows.length) box.append(h('p', { class: 'empty' }, 'When you hide something on a site, zoom it or darken it, it is remembered here.'));
  };
  function item(r) {
    const line = h('div', { class: 'row' }, h('div', { class: 'what' }, h('span', { class: 'name' }, r.site), h('p', {}, about(r))),
      h('div', { class: 'has' }, button('Edit', () => edit(r, line)), careful('Forget', 'Press again', async () => { await ask('sites.remove', { site: r.site }); load(); }, 'plain')));
    return line;
  }
  function edit(r, line) {
    const f = form(r, () => line ? f.replaceWith(line) : f.remove());
    if (line) line.replaceWith(f); else extra.replaceChildren(f);
    f.querySelector('input,textarea').focus();
  }
  function form(r, close) {
    const area = (v, n, hint) => h('textarea', { class: 'code', rows: Math.min(14, Math.max(n, (v || '').split('\n').length + 1)), value: v || '', spellcheck: false, placeholder: hint });
    const site = h('input', { type: 'text', value: r ? r.site : '', placeholder: 'example.com', spellcheck: false, autocomplete: 'off' });
    const hide = area(r && r.hide ? r.hide.join('\n') : '', 2, '.newsletter'), css = area(r && r.css, 3, 'body { max-width: 60em }'), js = area(r && r.js, 3, '');
    const zoom = h('input', { type: 'number', min: 25, max: 500, step: 5, value: r && r.zoom ? r.zoom : '', placeholder: 'As other sites' });
    const dark = h('select', {}, [['', 'As other sites'], ['on', 'Always darken'], ['off', 'Never darken']].map(([v, t]) => h('option', { value: v, selected: v === (r && r.dark === true ? 'on' : r && r.dark === false ? 'off' : '') }, t)));
    const bad = h('p', { class: 'bad', role: 'alert' });
    const save = async () => {
      const name = tidy(site.value);
      if (!name) { bad.textContent = 'Which site? Such as example.com.'; site.focus(); return; }
      if ((!r || r.site !== name) && rows.some(x => x.site === name)) { bad.textContent = name + ' is already in the list.'; return; }
      const z = Math.round(+zoom.value);
      try {
        await call('sites.save', { site: name, hide: lines(hide.value), css: css.value.trim(), js: js.value.trim(), zoom: z ? Math.min(500, Math.max(25, z)) : null, dark: dark.value === 'on' ? true : dark.value === 'off' ? false : null });
        if (r && r.site !== name) await call('sites.remove', { site: r.site });
        close(); load(); toast('Saved. Reload the site to see it');
      } catch (e) { bad.textContent = e.message; }
    };
    const field = (t, c) => h('label', {}, h('span', {}, t), c);
    return h('div', { class: 'card', onkeydown: e => { if (e.key === 'Escape') { e.preventDefault(); close(); } else if (e.key === 'Enter' && (e.ctrlKey || e.target.localName === 'input')) save(); } },
      field('Site', site), field('Hidden, one CSS selector a line', hide), field('CSS added to its pages', css), field('JavaScript run on its pages', js),
      h('div', { class: 'pair' }, field('Zoom, %', zoom), field('Dark mode', dark)), bad, h('div', { class: 'acts' }, button('Save', save, 'main'), button('Cancel', close)));
  }
  main.append(h('div', { class: 'head' }, h('h1', {}, 'Sites'), button('Add a site', () => edit(null, null))), h('p', { class: 'quiet' }, 'What you changed on each site.'), extra, box);
  document.addEventListener('visibilitychange', () => { if (!document.hidden && !document.querySelector('.card')) load(); });
  load().then(() => {
    const want = decodeURIComponent(location.hash.replace(/^#(site=)?/, ''));
    if (!want) return;
    const i = rows.findIndex(r => r.site === want);
    if (i >= 0) edit(rows[i], box.children[i]); else { edit(null, null); extra.querySelector('input').value = want; }
  });
};

$('top').append(...PAGES.map(([id, t]) => h('a', { href: '/' + id, 'aria-current': id === here ? 'page' : null }, t)));
const mine = $('top').querySelector('[aria-current]');
if (mine) $('top').scrollLeft = mine.offsetLeft + mine.offsetWidth + 10 - innerWidth;
document.title = (PAGES.find(p => p[0] === here) || [0, 'Rusearch'])[1];
({ settings: settingsPage, history: historyPage, bookmarks: bookmarksPage, downloads: downloadsPage, extensions: extensionsPage, sites: sitesPage }[here] || (() => main.append(h('p', { class: 'empty' }, 'There is no such page.'))))();
