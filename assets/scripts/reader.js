(function (o) {
  'use strict';
  const KEY = Symbol.for('rusearch.reader');
  try {
    const open = window[KEY];
    if (typeof open === 'function') { open(); return false; }
    if (!document.body) return null;

    const SKIP = /^(script|style|noscript|template|nav|aside|footer|form|button|input|select|textarea|label|iframe|object|embed|canvas|dialog|menu|svg|head|link|meta)$/;
    const NOISE = /(^|[\s_-])(comments?|disqus|related|recommend(ed|ations)?|promos?|sidebar|newsletter|subscribe|share|sharing|social|advert(isement)?s?|ads?|breadcrumbs?|cookies?|paywall|popup|modal|toc|navbox|menu)([\s_-]|$)/i;
    const ROLE = /^(navigation|banner|complementary|contentinfo|search|menu|menubar|toolbar|dialog|alertdialog|button)$/;
    const low = e => (e.localName || '').toLowerCase();
    const named = e => (e.getAttribute('class') || '') + ' ' + (e.getAttribute('id') || '');
    const MAIN = 'article,main,[role=main],[itemprop=articleBody]';
    const noise = e => {
      if (e.matches(MAIN + ',body')) return false;
      if (ROLE.test(e.getAttribute('role') || '') || e.getAttribute('aria-hidden') === 'true') return true;
      return NOISE.test(named(e)) && !e.querySelector(MAIN);
    };

    // ---- Which part is the article: the most prose, less what of it is links.
    const BLOCK = 'p,pre,blockquote,li,dd,td,div,section,article,main,figure,body';
    const blocks = new Map(), bad = new Map();
    const inNoise = e => { // remembered for each element, so this stays linear
      const path = [];
      let r = false;
      for (let x = e; x && x !== document.body; x = x.parentElement) {
        if (bad.has(x)) { r = bad.get(x); break; }
        path.push(x);
        if (SKIP.test(low(x)) || noise(x)) { r = true; break; }
      }
      for (const x of path) bad.set(x, r);
      return r;
    };
    const walk = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    for (let t; (t = walk.nextNode());) {
      const n = t.data.trim().length, at = t.parentElement;
      if (!n || !at || inNoise(at)) continue;
      const block = at.closest(BLOCK) || document.body;
      let b = blocks.get(block);
      if (!b) blocks.set(block, b = [0, 0]);
      b[0] += n;
      if (at.closest('a')) b[1] += n;
    }
    const score = new Map();
    for (const [block, [all, linked]] of blocks) {
      const tag = low(block), prose = /^(p|pre|blockquote)$/.test(tag);
      const counts = prose ? all >= 20 : all - linked >= 80;
      for (let e = prose || tag === 'li' ? block.parentElement : block; e; e = e.parentElement) {
        let s = score.get(e);
        if (!s) score.set(e, s = { text: 0, all: 0, link: 0, n: 0 });
        s.all += all; s.link += linked;
        if (counts) { s.text += all * (prose ? 1 : 0.7); s.n += prose ? 1 : all > 600 ? 2 : 1; }
        if (e === document.body) break;
      }
    }
    const worth = e => {
      const s = score.get(e);
      return s && s.n >= 2 && s.text >= 400 ? s.text * (1 - s.link / s.all) : 0;
    };
    let article = document.body, mark = worth(article);
    if (!mark) return null;
    // Down into the box that holds nearly all of it, stopping at a real article.
    while (!article.matches('article,[itemprop=articleBody]')) {
      let best = null, top = 0;
      for (const c of article.children) { const w = worth(c); if (w > top) { top = w; best = c; } }
      if (!best || top * (best.matches(MAIN) ? 1.6 : 1.25) < mark) break;
      article = best; mark = top;
    }
    if (mark < 300) return null;

    // ---- A clean copy, built element by element from a list of what is allowed.
    const KEEP = new Set('p h1 h2 h3 h4 h5 h6 ul ol li dl dt dd blockquote q cite pre code kbd samp var em strong b i u s del ins mark small sub sup abbr time br hr wbr figure figcaption table caption thead tbody tfoot tr th td colgroup col details summary a img picture video audio div section span ruby rt rp'.split(' '));
    const web = (v, more) => {
      try { const u = new URL(v, document.baseURI); return /^https?:$/.test(u.protocol) || (more && more.test(u.protocol)) ? u.href : ''; } catch (e) { return ''; }
    };
    const kidsOf = e => {
      if (e.shadowRoot) return e.shadowRoot.childNodes;
      if (low(e) === 'slot') { const a = e.assignedNodes(); if (a.length) return a; }
      return e.childNodes;
    };
    const picture = img => {
      let src = img.currentSrc || img.getAttribute('src') || '';
      if (!src || /^data:/i.test(src) && src.length < 400 || (img.complete && img.naturalWidth > 0 && img.naturalWidth <= 2)) {
        for (const a of ['data-src', 'data-original', 'data-lazy-src', 'data-lazy', 'data-full-src', 'data-hi-res-src', 'data-image', 'data-echo']) {
          if (img.getAttribute(a)) { src = img.getAttribute(a); break; }
        }
        const set = !src && (img.getAttribute('data-srcset') || img.getAttribute('srcset'));
        if (set) src = set.trim().split(/,\s+/).pop().trim().split(/\s+/)[0];
      }
      const own = src === (img.currentSrc || img.getAttribute('src'));
      src = web(src, /^(data|blob):$/);
      if (!src || own && img.naturalWidth > 0 && img.naturalWidth <= 2) return null; // a tracking dot
      const n = document.createElement('img');
      n.alt = img.getAttribute('alt') || ''; n.decoding = 'async';
      const w = img.getBoundingClientRect().width;
      if (w > 0 && w <= 48) { n.className = 'tiny'; n.width = Math.round(w); }
      n.src = src;
      return n;
    };
    // Drawings and formulas: shapes only, with nothing that loads, runs or links.
    const foreign = (e, depth) => {
      const n = document.createElementNS(e.namespaceURI, e.localName);
      for (const a of e.attributes) {
        if (/^on|href|^style$|^id$|^class$|^src/i.test(a.name) || /url\(\s*['"]?(?!#)|javascript:/i.test(a.value)) continue;
        try { n.setAttribute(a.name, a.value); } catch (x) { }
      }
      for (const c of e.childNodes) {
        if (c.nodeType === 3) n.append(c.data);
        else if (c.nodeType === 1 && depth < 40 && c.namespaceURI === e.namespaceURI && !/^(script|style|foreignObject|image|use|a|animate.*|set|annotation(-xml)?)$/i.test(c.localName)) n.append(foreign(c, depth + 1));
      }
      return n;
    };
    let heading = null;
    const copy = (node, into, depth) => {
      if (node.nodeType === 3) { into.append(node.data); return; }
      if (node.nodeType !== 1 || node === heading || depth > 200) return;
      const tag = low(node);
      if (/^(math|svg)$/.test(tag)) {
        const r = node.getBoundingClientRect();
        if (tag === 'math') into.append(foreign(node, 0));
        else if (r.width >= 120 && r.height >= 60 && !node.closest('a,button')) {
          const n = foreign(node, 0);
          if (!n.hasAttribute('viewBox')) n.setAttribute('viewBox', `0 0 ${Math.round(r.width)} ${Math.round(r.height)}`);
          n.setAttribute('width', Math.round(r.width)); n.removeAttribute('height');
          into.append(n);
        }
        return;
      }
      const formula = node.matches('.katex,mjx-container,.MathJax,.mwe-math-element') && node.querySelector('math');
      if (formula) { into.append(foreign(formula, 0)); return; }
      if (tag === 'noscript') return;
      if (tag === 'iframe') {
        const u = web(node.getAttribute('src') || node.getAttribute('data-src') || '');
        if (/^https:\/\/(www\.)?(youtube(-nocookie)?\.com|player\.vimeo\.com|w\.soundcloud\.com|open\.spotify\.com)\//.test(u)) {
          const p = document.createElement('p'), a = document.createElement('a');
          a.href = u.replace(/youtube(-nocookie)?\.com\/embed\/([\w-]+).*/, 'youtube.com/watch?v=$2');
          a.textContent = '▶ ' + (node.title || new URL(u).hostname.replace(/^www\./, ''));
          p.append(a); into.append(p);
        }
        return;
      }
      if (tag === 'button' && !node.querySelector('img,picture')) return;
      if (tag !== 'button' && SKIP.test(tag) && !(tag === 'form' && node.querySelectorAll('p').length > 2)) return;
      if (noise(node)) return;
      const look = getComputedStyle(node);
      if (look.display === 'none' || look.visibility === 'hidden') {
        // An article's folded-away rest is still the article.
        if (look.display !== 'none' || node.querySelectorAll('p').length < 2) { if (!/^(source|track|br|wbr|col|colgroup)$/.test(tag)) return; }
      } else if (/hidden|clip/.test(look.overflow) || look.clip !== 'auto') {
        const r = node.getBoundingClientRect();
        if (r.width <= 1 && r.height <= 1 && tag !== 'img') return; // for screen readers only
      }
      if (tag === 'img') { const n = picture(node); if (n) into.append(n); return; }
      if (tag === 'video' || tag === 'audio') {
        const n = document.createElement(tag), inner = node.querySelector('source');
        const src = web(node.currentSrc || node.getAttribute('src') || (inner && inner.getAttribute('src')) || '');
        if (!src) return;
        n.controls = true; n.preload = 'none'; n.src = src;
        if (node.poster) n.poster = web(node.poster);
        into.append(n);
        return;
      }
      let n = into;
      if (KEEP.has(tag) && !/^(picture|span|div|section)$/.test(tag)) {
        n = document.createElement(tag === 'h1' ? 'h2' : tag);
        if (tag === 'a') {
          const raw = node.getAttribute('href') || '', to = raw.startsWith('#') ? raw : web(raw, /^(mailto|tel):$/);
          if (to) n.setAttribute('href', to);
        }
        for (const a of ['colspan', 'rowspan', 'start', 'reversed', 'value', 'datetime', 'open', 'lang', 'dir', 'scope']) if (node.hasAttribute(a)) n.setAttribute(a, node.getAttribute(a));
      } else if (tag !== 'span' && !/^inline/.test(look.display) && tag !== 'picture') n = document.createElement('div');
      if (node.id) { if (n === into) { n = document.createElement('span'); } n.id = node.id; }
      for (const c of kidsOf(node)) copy(c, n, depth + 1);
      if (n === into) return;
      const empty = !n.textContent.trim() && !n.querySelector('img,video,audio,svg,math,hr,br');
      if (empty && !/^(br|hr|wbr|td|th|col|colgroup)$/.test(low(n)) && !n.id) return;
      if (tag === 'table') { const w = document.createElement('div'); w.className = 'wide'; w.append(n); n = w; }
      into.append(n);
    };

    const meta = n => { const m = document.querySelector(`meta[property="${n}"],meta[name="${n}"]`); return m ? (m.getAttribute('content') || '').trim() : ''; };
    const before = (a, b) => !!(a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING);
    for (const h of document.querySelectorAll('h1')) {
      const t = h.textContent.trim();
      if (t && (article.contains(h) || before(h, article)) && !h.closest('nav,aside,footer')) { heading = h; if (article.contains(h)) break; }
    }
    const title = (heading && heading.textContent.replace(/\s+/g, ' ').trim()) || meta('og:title') || document.title;
    let by = meta('author');
    if (!by || /^https?:/.test(by)) {
      const e = document.querySelector('[rel=author],[itemprop=author],[class*=byline i]');
      by = e ? e.textContent.replace(/\s+/g, ' ').trim() : '';
    }
    if (by.length > 120) by = '';

    const page = document.createElement('article');
    // The picture an article opens with is often just outside it.
    if (heading && !article.contains(heading)) {
      for (const i of document.querySelectorAll('figure img,picture img')) {
        if (!before(i, article) || article.contains(i)) break;
        if (i.getBoundingClientRect().width >= 400 && !i.closest('nav,aside,footer,header[role=banner]')) { const n = picture(i); if (n) page.append(n); break; }
      }
    }
    for (const c of kidsOf(article)) copy(c, page, 0);
    if (page.textContent.trim().length < 250) return null;

    // ---- Shown over the page, which stays as it was underneath.
    const num = (v, d, a, b) => { v = Number(v); return v ? Math.min(b, Math.max(a, v)) : d; };
    o = o || {};
    const line = num(o.line, 160, 1, 300), dark = !!o.dark;
    const font = String(o.font || 'Georgia').replace(/["\\;{}<>\n]/g, '');
    const box = document.createElement('div');
    for (const [k, v] of Object.entries({ all: 'initial', display: 'block', position: 'fixed', inset: '0', width: '100%', height: '100%', 'max-width': 'none', 'max-height': 'none', margin: '0', padding: '0', border: '0', 'z-index': '2147483647', overflow: 'hidden', background: dark ? '#1c1c1c' : '#fff' })) box.style.setProperty(k, v, 'important');
    const root = box.attachShadow({ mode: 'closed' });
    // One scrollbar, the article's.
    const html = document.documentElement, was = html.style.overflow;
    html.style.setProperty('overflow', 'hidden', 'important');
    const sheet = new CSSStyleSheet();
    sheet.replaceSync(`
:host{color-scheme:${dark ? 'dark' : 'light'}}
*{box-sizing:border-box}
#scroll{position:absolute;inset:0;overflow:auto;overscroll-behavior:contain;outline:0;
 --ink:${dark ? '#e0e0e0' : '#171717'};--quiet:${dark ? '#a0a0a0' : '#6b6b6b'};--rule:${dark ? '#333' : '#e6e6e6'};--code:${dark ? '#2a2a2a' : '#f5f5f5'};
 background:${dark ? '#1c1c1c' : '#fff'};color:var(--ink);font:400 ${num(o.size, 20, 8, 80)}px/${line > 10 ? line / 100 : line} "${font}",Georgia,serif;overflow-wrap:break-word}
#page{max-width:${num(o.width, 680, 200, 3000) + 48}px;margin:0 auto;padding:64px 24px 140px}
h1,h2,h3,h4,h5,h6,#from,figcaption,caption,table,#close{font-family:"Segoe UI Variable Text","Segoe UI",system-ui,sans-serif}
h1{font-size:1.65em;line-height:1.22;font-weight:600;margin:0 0 .4em;letter-spacing:-.01em}
#from{font-size:.7em;color:var(--quiet);margin:0 0 2.6em}
h2,h3{font-size:1.15em;line-height:1.3;font-weight:600;margin:2em 0 .6em}h4,h5,h6{font-size:.95em;line-height:1.4;margin:1.8em 0 .5em}
p{margin:0 0 1.25em}a{color:inherit;text-underline-offset:3px;text-decoration-color:var(--quiet)}a:not([href]){text-decoration:none}
img,video,svg{display:block;max-width:100%;height:auto;margin:1.5em auto;border-radius:6px}img.tiny{display:inline;margin:0;vertical-align:middle;border-radius:0}
svg{color:var(--ink)}audio{width:100%}figure{margin:1.8em 0}figure img{margin:0 auto}
figcaption,caption{font-size:.72em;line-height:1.5;color:var(--quiet);margin-top:.7em;text-align:left}
pre,code,kbd,samp{font-family:"Cascadia Mono",Consolas,monospace;font-size:.82em}pre{background:var(--code);padding:14px 16px;border-radius:8px;overflow:auto;line-height:1.5;tab-size:4;margin:0 0 1.5em}
pre code{font-size:1em}:not(pre)>code{background:var(--code);padding:.1em .35em;border-radius:4px}
blockquote{margin:1.5em 0;padding-left:1.1em;border-left:2px solid var(--rule);color:var(--quiet)}
ul,ol{margin:0 0 1.25em;padding-left:1.4em}li{margin:.3em 0}li>ul,li>ol,li>p{margin-bottom:.3em}
hr{border:0;border-top:1px solid var(--rule);margin:2.4em 0}.wide{overflow-x:auto;margin:1.5em 0}
table{border-collapse:collapse;font-size:.78em;line-height:1.5}th,td{border-bottom:1px solid var(--rule);padding:8px 14px 8px 0;text-align:left;vertical-align:top}th{font-weight:600}summary{cursor:pointer}
#close{position:absolute;top:14px;right:26px;font-size:13px;line-height:1;padding:9px 12px;border-radius:8px;border:1px solid var(--rule,#8884);background:${dark ? '#262626' : '#fff'};color:${dark ? '#a0a0a0' : '#6b6b6b'};cursor:pointer}
#close:hover{color:${dark ? '#ededed' : '#171717'}}:focus-visible{outline:2px solid ${dark ? '#7aa5ff' : '#2f6fed'};outline-offset:2px}#scroll:focus-visible{outline:0}`);
    root.adoptedStyleSheets = [sheet];
    const el = (tag, id, text) => { const e = document.createElement(tag); e.id = id; if (text) e.textContent = text; return e; };
    const scroll = el('div', 'scroll'), wrap = el('div', 'page'), top = document.createElement('h1'), close = el('button', 'close', 'Close');
    scroll.tabIndex = -1;
    scroll.lang = document.documentElement.lang; wrap.dir = getComputedStyle(article).direction;
    top.textContent = title;
    wrap.append(top, el('p', 'from', [by, meta('og:site_name') || location.hostname.replace(/^www\./, '')].filter(Boolean).join(' · ')), page);
    scroll.append(wrap); root.append(scroll, close);
    close.title = 'Esc';

    const had = document.activeElement;
    const end = () => {
      if (!box.isConnected && window[KEY] !== end) return;
      box.remove(); html.style.overflow = was;
      removeEventListener('keydown', key, true); removeEventListener('popstate', end, true);
      try { delete window[KEY]; } catch (e) { }
      if (had && had !== document.body && had.isConnected && had.focus) had.focus({ preventScroll: true });
    };
    // The page's own shortcuts sleep meanwhile; scrolling and copying still work.
    const key = e => {
      if (!box.isConnected) { end(); return; }
      if (e.key === 'Escape' && !e.isComposing) { e.preventDefault(); e.stopImmediatePropagation(); end(); } else e.stopPropagation();
    };
    close.addEventListener('click', end);
    root.addEventListener('click', e => {
      const a = e.target.closest && e.target.closest('a[href^="#"]');
      if (!a) return;
      e.preventDefault();
      let id = a.getAttribute('href').slice(1);
      try { id = decodeURIComponent(id); } catch (x) { }
      const to = id && root.getElementById(id);
      if (to) to.scrollIntoView();
    });
    for (const t of ['click', 'auxclick', 'mousedown', 'mouseup', 'pointerdown', 'pointerup', 'wheel', 'touchstart', 'touchmove']) box.addEventListener(t, e => e.stopPropagation(), { passive: true });
    addEventListener('keydown', key, true); addEventListener('popstate', end, true);
    // Everything outside an open modal dialog is inert, so go inside it; the top layer is above the rest.
    const dialogs = document.querySelectorAll('dialog:modal');
    (dialogs[dialogs.length - 1] || document.documentElement).append(box);
    try { box.popover = 'manual'; box.showPopover(); } catch (e) { }
    Object.defineProperty(window, KEY, { value: end, configurable: true });
    scroll.focus({ preventScroll: true });
    return true;
  } catch (e) { return null; }
})
