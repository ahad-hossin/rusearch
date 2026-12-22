(function () {
  'use strict';
  const KEY = Symbol.for('rusearch.picker');
  if (typeof window[KEY] === 'function') { window[KEY](); return; }
  const host = window.chrome && window.chrome.webview;
  const tell = m => { try { host.postMessage(m); } catch (e) { } };
  if (!document.body) { tell({ picker: 'end' }); return; }

  // ---- A selector that finds this one element, today and next week.
  const esc = CSS.escape;
  const steady = c => /^[a-zA-Z][\w-]{1,39}$/.test(c) && !/\d{3,}/.test(c) && !/^(css|sc|jsx|jss|emotion|svelte|styles?)-/.test(c)
    && !/[-_][a-zA-Z]*\d[a-zA-Z\d]*$/.test(c) && !/^(is|has)-|^(active|open|show|shown|visible|hover|focus|selected|loaded|loading|fade|in|animate\w*)$/.test(c)
    && !(/[a-z][A-Z].*[A-Z]/.test(c) && /_{2,}/.test(c));
  const root = e => e.getRootNode();
  const only = (s, e) => { try { const f = root(e).querySelectorAll(s); return f.length === 1 && f[0] === e; } catch (x) { return false; } };
  const names = e => {
    const tag = esc(e.localName), out = [];
    if (e.id && steady(e.id)) out.push('#' + esc(e.id));
    for (const a of ['data-testid', 'data-test', 'data-qa', 'data-component', 'data-module', 'aria-label', 'name', 'role', 'title']) {
      const v = e.getAttribute(a);
      if (v && v.length < 60 && !/\d{3,}/.test(v)) out.push(`${tag}[${a}="${v.replace(/["\\]/g, '\\$&').replace(/\n/g, '\\a ')}"]`);
    }
    const cs = [...e.classList].filter(steady).slice(0, 6).map(c => '.' + esc(c));
    for (const c of cs) out.push(tag + c);
    for (let i = 0; i < cs.length; i++) for (let j = i + 1; j < cs.length; j++) out.push(tag + cs[i] + cs[j]);
    if (cs.length > 2) out.push(tag + cs.join(''));
    if (e.localName.includes('-')) out.push(tag);
    return out;
  };
  const step = e => {
    const p = e.parentNode, kin = p ? [...p.children].filter(x => x.localName === e.localName) : [e];
    return esc(e.localName) + (kin.length > 1 ? `:nth-of-type(${kin.indexOf(e) + 1})` : '');
  };
  const selectorOf = e => {
    const mine = names(e);
    for (const s of mine) if (only(s, e)) return s;
    // Its own name, or its place, under the nearest thing that has a name of its own.
    let path = step(e);
    for (let up = e.parentElement; up; up = up.parentElement) {
      const anchor = up === document.body ? 'body' : names(up).find(s => only(s, up));
      if (anchor) {
        for (const s of mine) if (only(anchor + ' ' + s, e)) return anchor + ' ' + s;
        if (only(anchor + ' > ' + path, e)) return anchor + ' > ' + path;
      }
      path = step(up) + ' > ' + path;
    }
    return only(path, e) ? path : '';
  };
  const labelOf = e => {
    const t = (e.getAttribute('aria-label') || e.getAttribute('alt') || e.innerText || e.getAttribute('title') || '').replace(/\s+/g, ' ').trim();
    return t ? (t.length > 60 ? t.slice(0, 59) + '…' : t) : '<' + e.localName + '>';
  };

  // ---- What is drawn. The shield takes every click, so nothing on the page reacts.
  const box = document.createElement('div');
  for (const [k, v] of Object.entries({ all: 'initial', display: 'block', position: 'fixed', inset: '0', width: '100%', height: '100%', 'max-width': 'none', 'max-height': 'none', margin: '0', padding: '0', border: '0', background: 'transparent', overflow: 'hidden', cursor: 'crosshair', 'z-index': '2147483647', 'pointer-events': 'auto' })) box.style.setProperty(k, v, 'important');
  box.tabIndex = -1;
  const shade = box.attachShadow({ mode: 'closed' }), sheet = new CSSStyleSheet();
  sheet.replaceSync(`:host{outline:0!important}
#ring{position:absolute;box-sizing:border-box;border:2px solid #2f6fed;background:#2f6fed2b;border-radius:3px;pointer-events:none}
#name,#help{position:absolute;font:12px/1.3 "Segoe UI Variable Text","Segoe UI",system-ui,sans-serif;background:#171717;color:#fff;pointer-events:none;white-space:nowrap}
#name{padding:4px 8px;border-radius:6px;max-width:min(420px,90vw);overflow:hidden;text-overflow:ellipsis}
#help{left:50%;bottom:20px;transform:translateX(-50%);padding:10px 16px;border-radius:10px;font-size:13px;box-shadow:0 4px 20px #0005,0 0 0 1px #fff3;max-width:94vw;white-space:normal;text-align:center}
[hidden]{display:none}`);
  shade.adoptedStyleSheets = [sheet];
  const el = id => { const e = document.createElement('div'); e.id = id; shade.append(e); return e; };
  const ring = el('ring'), name = el('name'), help = el('help');
  ring.hidden = name.hidden = true;

  let on = null, below = [], x = -1, y = -1, frame = 0;
  const done = [];
  const say = t => { help.textContent = t || 'Click to hide  ·  ↑ wider, ↓ narrower  ·  Z to undo  ·  Esc when done'; };
  say();
  const place = () => {
    if (on && !on.isConnected) on = null;
    ring.hidden = name.hidden = !on;
    if (!on) return;
    const r = on.getBoundingClientRect(), l = Math.max(0, r.left), t = Math.max(0, r.top);
    const w = Math.min(innerWidth, r.right) - l, h = Math.min(innerHeight, r.bottom) - t;
    ring.style.cssText = `left:${l}px;top:${t}px;width:${Math.max(0, w)}px;height:${Math.max(0, h)}px`;
    const cls = [...on.classList].find(steady);
    name.textContent = `${on.localName}${on.id && steady(on.id) ? '#' + on.id : cls ? '.' + cls : ''}  ${Math.round(r.width)} × ${Math.round(r.height)}`;
    name.style.left = Math.max(4, Math.min(l, innerWidth - name.offsetWidth - 4)) + 'px';
    name.style.top = (t >= 28 ? t - 26 : Math.min(t + 4, innerHeight - 28)) + 'px';
  };
  const whole = e => e === document.body || e === document.documentElement;
  const wider = e => { const p = e.parentElement; return p && !whole(p) && !p.contains(box) ? p : null; };
  const aim = () => {
    frame = 0;
    if (x < 0) return;
    let e = document.elementsFromPoint(x, y).find(n => n !== box);
    if (!e || whole(e) || e.contains(box)) { on = null; below = []; place(); return; }
    // A box that only wraps this one would be left behind empty: take it.
    for (let p; (p = wider(e));) {
      const a = e.getBoundingClientRect(), b = p.getBoundingClientRect();
      if (Math.abs(a.width - b.width) > 2 || Math.abs(a.height - b.height) > 2) break;
      e = p;
    }
    if (below.length && below.includes(e) && on.contains(e)) { place(); return; } // widened by hand: keep it
    on = e; below = []; place();
  };
  const soon = () => { if (!frame) frame = requestAnimationFrame(aim); };
  const hide = () => {
    if (!on || !on.isConnected) return;
    const selector = selectorOf(on);
    if (!selector) { say('This one can’t be told apart from others. Try ↑ for the box around it.'); return; }
    const css = new CSSStyleSheet();
    css.replaceSync(selector + '{display:none!important}');
    document.adoptedStyleSheets = [...document.adoptedStyleSheets, css];
    const label = labelOf(on);
    done.push({ selector, css });
    tell({ picker: 'hide', selector, label });
    say(); on = null; below = []; place(); soon();
  };
  const undo = () => {
    const last = done.pop();
    if (!last) return;
    document.adoptedStyleSheets = [...document.adoptedStyleSheets].filter(s => s !== last.css);
    tell({ picker: 'undo', selector: last.selector });
    say(); soon();
  };
  const eat = e => { e.preventDefault(); e.stopImmediatePropagation(); };
  const stop = new AbortController(), opt = { capture: true, signal: stop.signal, passive: false };
  const end = () => {
    stop.abort();
    if (frame) cancelAnimationFrame(frame);
    box.remove();
    try { delete window[KEY]; } catch (e) { }
    tell({ picker: 'end' });
  };
  addEventListener('pointermove', e => { x = e.clientX; y = e.clientY; e.stopImmediatePropagation(); soon(); }, opt);
  for (const t of ['mousemove', 'mouseover', 'mouseout', 'pointerover', 'pointerout', 'pointerdown', 'pointerup', 'mousedown', 'mouseup', 'dblclick', 'auxclick', 'keyup', 'keypress']) addEventListener(t, eat, opt);
  addEventListener('click', e => { eat(e); x = e.clientX; y = e.clientY; if (!on) aim(); hide(); box.focus({ preventScroll: true }); }, opt);
  addEventListener('contextmenu', e => { eat(e); end(); }, opt);
  addEventListener('scroll', soon, { capture: true, passive: true, signal: stop.signal });
  addEventListener('resize', soon, { signal: stop.signal });
  addEventListener('pagehide', end, { signal: stop.signal });
  addEventListener('keydown', e => {
    if (e.key === 'Escape') { eat(e); end(); return; }
    if (e.key.toLowerCase() === 'z' && !e.altKey) { eat(e); undo(); return; }
    if (e.ctrlKey || e.altKey || e.metaKey) return;
    if (e.key === 'ArrowUp' && on) { const p = wider(on); if (p) { below.push(on); on = p; } place(); }
    else if (e.key === 'ArrowDown' && on) {
      if (below.length) on = below.pop();
      else { const n = document.elementsFromPoint(x, y).find(n => n !== on && on.contains(n)); let c = n; while (c && c.parentElement !== on) c = c.parentElement; if (c) on = c; }
      place();
    } else if (e.key === 'Enter') hide();
    else if (/^(Page|Home|End| )/.test(e.key)) return;
    eat(e);
  }, opt);
  const dialogs = document.querySelectorAll('dialog:modal');
  (dialogs[dialogs.length - 1] || document.documentElement).append(box);
  try { box.popover = 'manual'; box.showPopover(); } catch (e) { }
  Object.defineProperty(window, KEY, { value: end, configurable: true });
  box.focus({ preventScroll: true });
})
