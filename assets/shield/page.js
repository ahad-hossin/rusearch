// What Rusearch's blocker does inside a page that needs more than a style sheet: disarms
// scripts that fight back, and finds what no selector can. The filter lists name these
// scripts; the code here is Rusearch's own. PAGE is { scripts, steps }.
(function (PAGE) {
  'use strict';
  var w = window, d = document, host = location.hostname, names = host.split('.').map(function (_, i, l) { return l.slice(i).join('.'); }).slice(0, -1).concat(host);

  /// A text to look for, or an expression between slashes.
  var pattern = function (s) {
    if (!s) return /^/;
    s = s.replace(/^(["'])(.*)\1$/, '$2');
    var m = /^\/(.+)\/([a-z]*)$/.exec(s);
    try { return m ? new RegExp(m[1], m[2].replace(/[^imsu]/g, '')) : new RegExp(s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')); } catch (e) { return /(?!)/; }
  };

  // ---- hiding
  var sheet = null, css = '';
  var wear = function () { try { if (sheet && d.adoptedStyleSheets.indexOf(sheet) < 0) d.adoptedStyleSheets = Array.from(d.adoptedStyleSheets).concat(sheet); } catch (e) {} };
  var style = function (more) { if (!more) return; css += more; try { sheet = sheet || new CSSStyleSheet(); sheet.replaceSync(css); wear(); } catch (e) {} };

  /// Steps no style sheet can take. A function of its own, which costs nothing where there are none.
  var stepper = function () {
  var OPS = /^:(has-text|upward|remove-attr|remove-class|remove|others|matches-path|matches-css-before|matches-css-after|matches-css|xpath|matches-attr|matches-media|min-text-length|watch-attr|style|has|not|is)\(/;
  var DEEP = /:(has-text|upward|matches-css|matches-attr|matches-path|xpath|min-text-length|matches-media|others)/;
  /// The place of the bracket that closes the one before `i`.
  var close = function (s, i) {
    for (var n = 1, q = ''; i < s.length; i++) {
      var c = s[i];
      if (c === '\\') { i++; continue; }
      if (q) { if (c === q) q = ''; continue; }
      if ((c === '"' || c === "'") && s.indexOf(c, i + 1) > 0) q = c; else if (c === '(') n++; else if (c === ')' && --n === 0) return i;
    }
    return -1;
  };
  var steps = function (s) {
    var out = [], from = 0, flush = function (to) { if (to > from) out.push(['css', s.slice(from, to)]); };
    for (var i = 0; i < s.length; i++) {
      var c = s[i];
      if (c === '\\') { i++; continue; }
      if (c === '[') { var e = s.indexOf(']', i); for (; e > 0 && (s.slice(i, e).match(/"/g) || []).length % 2; e = s.indexOf(']', e + 1)); if (e < 0) return null; i = e; continue; }
      if (c === '(') { i = close(s, i + 1); if (i < 0) return null; continue; }
      if (c !== ':') continue;
      var m = OPS.exec(s.slice(i, i + 24));
      if (!m) continue;
      var a = i + m[0].length, z = close(s, a);
      if (m[1] === 'has-text' && s[a] === '/') { var r = /^\/(?:\\.|\[(?:\\.|[^\]])*\]|[^\/])+\/[a-z]*(?=\))/.exec(s.slice(a)); if (r) z = a + r[0].length; }
      if (z < 0) return null;
      var arg = s.slice(a, z);
      if (/^(has|not|is)$/.test(m[1])) { if (!DEEP.test(arg)) { i = z; continue; } arg = steps(arg); if (!arg) return null; }
      flush(i); out.push([m[1], arg]); i = z; from = z + 1;
    }
    flush(s.length);
    return out;
  };
  var look = function (n, arg, pseudo) {
    var i = arg.indexOf(':'), k = arg.slice(0, i).trim(), v = arg.slice(i + 1).trim(), m = /^\/(.+)\/$/.exec(v);
    try { var got = getComputedStyle(n, pseudo).getPropertyValue(k); return m ? new RegExp(m[1]).test(got) : got === v; } catch (e) { return false; }
  };
  var all = function (n, sel) {
    var at = n === d ? sel : ':scope ' + sel;
    if (n !== d && /^\s*[+~]/.test(sel)) { var p = n.parentElement; return p ? p.querySelectorAll(':scope > :nth-child(' + (Array.prototype.indexOf.call(p.children, n) + 1) + ')' + sel) : []; }
    return n.querySelectorAll(at);
  };
  var walk = function (list, from) {
    var now = from;
    for (var i = 0; i < list.length && now.length; i++) {
      var op = list[i][0], arg = list[i][1], next = new Set(), put = next.add.bind(next);
      if (op === 'css') {
        var own = !/^[\s>+~]/.test(arg);
        now.forEach(function (n) { if (n !== d && own) { if (n.matches(arg)) put(n); } else all(n, arg).forEach(put); });
      } else if (op === 'xpath') {
        now.forEach(function (n) { var r = d.evaluate(arg, n, null, 7, null); for (var j = 0; j < r.snapshotLength; j++) { var x = r.snapshotItem(j); if (x.nodeType === 1) put(x); } });
      } else if (op === 'upward') {
        var up = parseInt(arg, 10);
        now.forEach(function (n) { if (up > 0) { for (var j = 0; j < up && n; j++) n = n.parentElement; } else n = n.parentElement && n.parentElement.closest(arg); if (n && n !== d.documentElement) put(n); });
      } else if (op === 'others') {
        var keep = new Set(); now.forEach(function (n) { for (var p = n; p; p = p.parentElement) keep.add(p); n.querySelectorAll('*').forEach(function (x) { keep.add(x); }); });
        if (d.body) (function down(n) { Array.prototype.forEach.call(n.children, function (x) { if (!keep.has(x)) put(x); else if (now.indexOf(x) < 0) down(x); }); })(d.body);
      } else {
        var re = op === 'has-text' ? pattern(arg) : null, test = {
          'has-text': function (n) { return re.test(n.textContent); },
          'min-text-length': function (n) { return n.textContent.length >= +arg; },
          'matches-path': function () { return pattern(arg).test(location.pathname + location.search); },
          'matches-media': function () { return matchMedia(arg).matches; },
          'matches-css': function (n) { return look(n, arg, null); }, 'matches-css-before': function (n) { return look(n, arg, '::before'); }, 'matches-css-after': function (n) { return look(n, arg, '::after'); },
          'matches-attr': function (n) { var m = /^("[^"]+"|[^=]+)(?:=(.*))?$/.exec(arg); if (!m) return false; var k = pattern(m[1]), v = m[2] === undefined ? /^/ : pattern(m[2]), whole = !/^"?\//.test(m[1]); return Array.prototype.some.call(n.attributes, function (a) { return (whole ? a.name === m[1].replace(/"/g, '') : k.test(a.name)) && v.test(a.value); }); },
          'has': function (n) { return inside(n, arg); }, 'is': function (n) { return walk(arg, [n]).indexOf(n) >= 0 || walk(arg, [d]).indexOf(n) >= 0; }, 'not': function (n) { return walk(arg, [d]).indexOf(n) < 0; },
          'watch-attr': function () { return true; }
        }[op];
        now.forEach(function (n) { if (n !== d ? test(n) : (op === 'matches-path' || op === 'matches-media') && test()) put(n); });
      }
      now = Array.from(next);
    }
    return now;
  };
  var inside = function (n, list) { var l = list.slice(); if (l[0] && l[0][0] === 'css' && !/^[\s>+~]/.test(l[0][1])) l[0] = ['css', ' ' + l[0][1]]; else if (l[0] && l[0][0] !== 'css') l.unshift(['css', ' *']); return walk(l, [n]).length > 0; };
  var MARK = 'r' + Math.random().toString(36).slice(2), marked = false;
  var plan = function (s) {
    var l = steps(s); if (!l || !l.length) return null;
    var act = ['hide'], last = l[l.length - 1];
    if (/^(remove|remove-attr|remove-class|style)$/.test(last[0])) act = l.pop();
    if (l.some(function (x) { return /^(remove|remove-attr|remove-class|style)$/.test(x[0]); })) return null;
    if (l.length && l[0][0] !== 'css' && !/^(xpath|matches-path|matches-media)$/.test(l[0][0])) l.unshift(['css', '*']);
    return { list: l, act: act, spent: 0 };
  };
  var each = function (p) {
    var at = performance.now();
    try {
      walk(p.list, [d]).forEach(function (n) {
        if (n === d) return;
        var a = p.act[1];
        switch (p.act[0]) {
          case 'remove': n.remove(); break;
          case 'remove-attr': var re = pattern(a), exact = !/^\//.test(a); Array.from(n.attributes).forEach(function (x) { if (exact ? x.name === a : re.test(x.name)) n.removeAttribute(x.name); }); break;
          case 'remove-class': var rc = pattern(a), same = !/^\//.test(a); Array.from(n.classList).forEach(function (x) { if (same ? x === a : rc.test(x)) n.classList.remove(x); }); break;
          case 'style': if (!n.hasAttribute(MARK)) { n.setAttribute(MARK, ''); n.style.cssText += ';' + a.split(';').map(function (x) { return x.trim() && (/!important/.test(x) ? x : x + ' !important'); }).join(';'); } break;
          default: if (!marked) { marked = true; style('[' + MARK + ']{display:none!important}\n'); } if (!n.hasAttribute(MARK)) n.setAttribute(MARK, '');
        }
      });
    } catch (e) {}
    p.spent += performance.now() - at;
  };

    return { plan: plan, each: each };
  }, walker = null;

  // ---- the page as it grows
  var plans = [], due = 0;
  var tick = function () {
    due = 0; wear();
    // One that keeps being slow isn't worth what it hides.
    plans.forEach(function (p) { if (p.spent < 500) walker.each(p); });
  };
  var soon = function () { if (!due) due = setTimeout(tick, d.readyState === 'loading' ? 30 : 200); };
  var watch = function () { new MutationObserver(soon).observe(d, { childList: true, subtree: true }); d.addEventListener('DOMContentLoaded', tick); w.addEventListener('load', soon); tick(); };

  // ---- scripts by name, likewise only where one is called for
  var library = function () {
  var S = {}, str = String, undefined_ = undefined;
  var any = function (s) { if (!s) return function () { return true; }; var no = s[0] === '!', r = pattern(no ? s.slice(1) : s); return function (x) { return r.test(x) !== no; }; };
  var value = function (v) {
    if (v === undefined_) return undefined_;
    var m = { 'undefined': undefined_, 'false': false, 'true': true, 'null': null, '': '', "''": '', 'emptyStr': '', '[]': [], 'emptyArr': [], '{}': {}, 'emptyObj': {}, 'yes': 'yes', 'no': 'no', 'on': 'on', 'off': 'off',
      'noopFunc': function () {}, 'trueFunc': function () { return true; }, 'falseFunc': function () { return false; }, 'throwFunc': function () { throw ''; }, 'noopCallbackFunc': function () { return function () {}; }, 'noopPromiseResolve': function () { return Promise.resolve(new Response()); }, 'noopPromiseReject': function () { return Promise.reject(); } };
    if (Object.prototype.hasOwnProperty.call(m, v)) return m[v];
    if (/^-?\d+(\.\d+)?$/.test(v)) return +v;
    if (/^json:/.test(v)) try { return JSON.parse(v.slice(5)); } catch (e) {}
    if (/^\{.*"value"/.test(v)) try { return JSON.parse(v).value; } catch (e) {}
    return v;
  };
  var word = Math.random().toString(36).slice(2), quietly = false;
  var stop = function () { if (!quietly) { quietly = true; w.addEventListener('error', function (e) { if (str(e.message).indexOf(word) >= 0) { e.preventDefault(); e.stopImmediatePropagation(); } }, true); } throw new ReferenceError(word); };
  /// Looks like the function it stands for.
  var like = function (name, of, by) { var f = of[name]; if (typeof f !== 'function') return; var p = new Proxy(f, { apply: function (t, self, args) { return by(function (a) { return Reflect.apply(t, self, a || args); }, args, self); } }); try { of[name] = p; } catch (e) {} };
  /// `a.b.c`, whose parts may not be there yet. `make(owner, name)` is called once they are.
  var reach = function (path, make) {
    var names = path.split('.');
    (function go(o, i) {
      var n = names[i];
      if (i === names.length - 1) { try { make(o, n); } catch (e) {} return; }
      var v; try { v = o[n]; } catch (e) { return; }
      if (v !== null && (typeof v === 'object' || typeof v === 'function')) return go(v, i + 1);
      var p = Object.getOwnPropertyDescriptor(o, n); if (p && !p.configurable) return;
      try { Object.defineProperty(o, n, { configurable: true, enumerable: true, get: function () { return v; }, set: function (x) { v = x; if (x !== null && (typeof x === 'object' || typeof x === 'function')) go(x, i + 1); } }); } catch (e) {}
    })(w, 0);
  };
  var ready = function (f, when) {
    var state = { interactive: 1, end: 1, 2: 1, complete: 2, idle: 2, 3: 2 }[when] || 1;
    var now = d.readyState === 'loading' ? 0 : d.readyState === 'interactive' ? 1 : 2;
    if (now >= state) f(); else (state === 1 ? d : w).addEventListener(state === 1 ? 'DOMContentLoaded' : 'load', f, { once: true });
  };
  var stay = function (f, when) { ready(function () { f(); var t = 0; new MutationObserver(function () { if (!t) t = setTimeout(function () { t = 0; f(); }, 60); }).observe(d.documentElement, { childList: true, subtree: true, attributes: true, attributeFilter: ['class', 'href', 'src', 'style'] }); }, when); };
  var body = function (f) { return typeof f === 'function' ? Function.prototype.toString.call(f) : str(f); };

  S.set = function (path, v) {
    var x = value(v);
    reach(path, function (o, n) {
      var p = Object.getOwnPropertyDescriptor(o, n);
      if (p && !p.configurable) { if (p.writable) o[n] = x; return; }
      Object.defineProperty(o, n, { configurable: false, enumerable: true, get: function () { return x; }, set: function () {} });
    });
  };
  S.aopr = function (path) { reach(path, function (o, n) { Object.defineProperty(o, n, { configurable: false, get: stop, set: function () {} }); }); };
  S.aopw = function (path) { reach(path, function (o, n) { var v = o[n]; Object.defineProperty(o, n, { configurable: false, get: function () { return v; }, set: stop }); }); };
  S.acs = function (path, needle, context) {
    var hit = any(needle), src = any(context), mine = d.currentScript;
    var check = function () { var s = d.currentScript; if (s instanceof HTMLScriptElement && s !== mine && (!context ? !s.src || !needle : src(s.src || 'inline')) && hit(s.textContent || (needle ? '' : 'x'))) stop(); };
    reach(path, function (o, n) {
      var p = Object.getOwnPropertyDescriptor(o, n), v = o[n]; if (p && !p.configurable) return;
      Object.defineProperty(o, n, { configurable: true, get: function () { check(); return p && p.get ? p.get.call(this) : v; }, set: function (x) { check(); if (p && p.set) p.set.call(this, x); else v = x; } });
    });
  };
  S.aost = function (path, needle) {
    var hit = any(needle), check = function () { var s = new Error().stack.split('\n').slice(3).join('\n').replace(/https?:\/\/[^\s)]*?([^\/\s)]*):(\d+):(\d+)/g, '$& $1:$2:$3'); if (d.currentScript && !d.currentScript.src) s += '\ninlineScript'; if (hit(s)) stop(); };
    reach(path, function (o, n) { var p = Object.getOwnPropertyDescriptor(o, n), v = o[n]; if (p && !p.configurable) return; Object.defineProperty(o, n, { configurable: true, get: function () { check(); return p && p.get ? p.get.call(this) : v; }, set: function (x) { check(); if (p && p.set) p.set.call(this, x); else v = x; } }); });
  };
  S.aeld = function (type, needle) {
    var t = type ? any(type[0] === '/' ? type : '/^(?:' + type.replace(/[.*+?^${}()[\]\\]/g, '\\$&') + ')$/') : any(''), h = any(needle);
    like('addEventListener', EventTarget.prototype, function (go, a) { var b = ''; try { b = body(a[1] && a[1].handleEvent || a[1]); } catch (e) {} if ((type || needle) && t(str(a[0])) && h(b)) return; return go(); });
  };
  var timers = function (name) { return function (needle, delay) {
    var h = any(needle), no = delay && delay[0] === '!', ms = delay ? parseInt(no ? delay.slice(1) : delay, 10) : NaN;
    like(name, w, function (go, a) { if ((needle || delay) && h(body(a[0])) && (isNaN(ms) || (+a[1] === ms) !== !!no)) a[0] = function () {}; return go(a); });
  }; };
  S.nostif = timers('setTimeout'); S.nosiif = timers('setInterval');
  S.norafif = function (needle) { var h = any(needle); like('requestAnimationFrame', w, function (go, a) { if (h(body(a[0]))) a[0] = function () {}; return go(a); }); };
  var faster = function (name) { return function (needle, delay, times) {
    var h = any(needle), every = delay === '*', ms = delay && !every ? +delay : 1000, by = +times > 0 ? Math.min(50, Math.max(0.001, +times)) : 0.05;
    like(name, w, function (go, a) { if ((every || +a[1] === ms) && h(body(a[0]))) a[1] = a[1] * by; return go(a); });
  }; };
  S['nano-stb'] = faster('setTimeout'); S['nano-sib'] = faster('setInterval');

  /// `url:x method:y`, or only an address.
  var request = function (s) {
    var parts = (s || '').split(/\s+(?=\w+:[^\/])/).filter(Boolean).map(function (p) { var i = p.search(/^(url|method|body|mode|credentials|headers|referrer|cache|redirect|integrity|keepalive):/) === 0 ? p.indexOf(':') : -1; return i > 0 ? [p.slice(0, i), any(p.slice(i + 1))] : ['url', any(p)]; });
    return function (r) { return parts.every(function (p) { return p[1](str(r[p[0]] === undefined_ ? '' : r[p[0]])); }); };
  };
  var fake = function (kind) { if (kind === 'true') return Math.random().toString(36).slice(2); if (kind === 'emptyObj' || kind === 'json') return '{}'; if (kind === 'emptyArr') return '[]'; var m = /^length:(\d+)/.exec(kind || ''); if (m) return new Array(Math.min(+m[1], 1e5) + 1).join('x'); return ''; };
  var wanted = function (a) { var r = {}, i = a[1] || {}; if (a[0] instanceof Request) { ['url', 'method', 'mode', 'credentials', 'referrer', 'cache', 'redirect'].forEach(function (k) { r[k] = a[0][k]; }); } else r.url = str(a[0]); for (var k in i) if (typeof i[k] === 'string') r[k] = i[k]; r.method = r.method || 'GET'; return r; };
  S['no-fetch-if'] = function (what, kind, type) {
    var hit = request(what);
    like('fetch', w, function (go, a) {
      var r = wanted(a); if (!what || !hit(r)) return go();
      var res = new Response(fake(kind), { status: 200, statusText: 'OK', headers: { 'Content-Type': kind === 'emptyObj' || kind === 'emptyArr' ? 'application/json' : 'text/plain' } });
      try { Object.defineProperty(res, 'url', { value: new URL(r.url, location.href).href }); Object.defineProperty(res, 'type', { value: type || 'basic' }); } catch (e) {}
      return Promise.resolve(res);
    });
  };
  var asked = new WeakMap(), opening = false;
  var opens = function () { if (opening) return; opening = true; like('open', XMLHttpRequest.prototype, function (go, a, x) { asked.set(x, { method: str(a[0]), url: str(a[1]) }); return go(); }); };
  S['no-xhr-if'] = function (what, kind) {
    var hit = request(what); opens();
    like('send', XMLHttpRequest.prototype, function (go, a, x) {
      var r = asked.get(x); if (!what || !r || !hit(r)) return go();
      var text = fake(kind), res = text;
      if (x.responseType === 'json') try { res = JSON.parse(text || '{}'); } catch (e) { res = {}; } else if (x.responseType === 'arraybuffer') res = new ArrayBuffer(0); else if (x.responseType === 'blob') res = new Blob([]); else if (x.responseType === 'document') res = new Document();
      var is = { readyState: 4, status: 200, statusText: 'OK', response: res, responseURL: new URL(r.url, location.href).href }; if (!x.responseType || x.responseType === 'text') is.responseText = text;
      setTimeout(function () { for (var k in is) try { Object.defineProperty(x, k, { configurable: true, value: is[k] }); } catch (e) {} ['readystatechange', 'load', 'loadend'].forEach(function (e) { x.dispatchEvent(e === 'readystatechange' ? new Event(e) : new ProgressEvent(e)); }); }, 1);
    });
  };

  /// Takes `a.b.[].c` out of an object; [-] drops the whole element.
  var pruner = function (paths, needs, stack) {
    var list = (paths || '').split(/\s+/).filter(Boolean).map(function (p) { return p.split('.'); }), must = (needs || '').split(/\s+/).filter(Boolean).map(function (p) { return p.split('.'); }), trace = stack ? any(stack) : null;
    var find = function (o, p, i, f) {
      if (o === null || typeof o !== 'object') return false;
      var k = p[i], last = i === p.length - 1, some = false;
      if (k === '[]' || k === '*' || k === '{}' || k === '[-]' || k === '{-}') { var ks = Object.keys(o), drop = k[1] === '-'; for (var j = ks.length - 1; j >= 0; j--) { if (drop) { if (find(o[ks[j]], p, i + 1, null)) { some = true; if (f) { if (Array.isArray(o)) o.splice(+ks[j], 1); else delete o[ks[j]]; } } } else if (last) { some = true; if (f) f(o, ks[j]); } else if (find(o[ks[j]], p, i + 1, f)) some = true; } return some; }
      if (!Object.prototype.hasOwnProperty.call(o, k)) return false;
      if (last) { if (f) f(o, k); return true; }
      return find(o[k], p, i + 1, f);
    };
    return function (o) { try { if (o === null || typeof o !== 'object') return o; if (trace && !trace(new Error().stack)) return o; if (!must.every(function (p) { return find(o, p, 0, null); })) return o; list.forEach(function (p) { find(o, p, 0, function (x, k) { delete x[k]; }); }); } catch (e) {} return o; };
  };
  S['json-prune'] = function (paths, needs, _, stack) { if (!paths) return; var cut = pruner(paths, needs, stack); like('parse', JSON, function (go) { return cut(go()); }); like('json', Response.prototype, function (go) { return go().then(cut); }); };
  /// What follows as `name, value` pairs.
  var pairs = function (a) { var o = {}; for (var i = 0; i + 1 < a.length; i += 2) o[a[i]] = a[i + 1]; return o; };
  S['json-prune-fetch-response'] = function (paths, needs) {
    var cut = pruner(paths, needs), hit = request(pairs(Array.prototype.slice.call(arguments, 2)).propsToMatch);
    like('fetch', w, function (go, a) { if (!hit(wanted(a))) return go(); return go().then(function (r) { return r.clone().json().then(function (o) { var n = Response.json(cut(o), { status: r.status, statusText: r.statusText, headers: r.headers }); Object.defineProperties(n, { url: { value: r.url }, type: { value: r.type }, ok: { value: r.ok } }); return n; }, function () { return r; }); }); });
  };
  S['json-prune-xhr-response'] = function (paths, needs) {
    var cut = pruner(paths, needs), hit = request(pairs(Array.prototype.slice.call(arguments, 2)).propsToMatch); opens();
    ['response', 'responseText'].forEach(function (k) {
      var p = Object.getOwnPropertyDescriptor(XMLHttpRequest.prototype, k), done = new WeakMap();
      Object.defineProperty(XMLHttpRequest.prototype, k, { configurable: true, enumerable: true, get: function () {
        var v = p.get.call(this), r = asked.get(this); if (this.readyState !== 4 || !r || !hit(r)) return v;
        var had = done.get(this); if (had && had[0] === v) return had[1];
        var n = v; if (typeof v === 'string') try { n = JSON.stringify(cut(JSON.parse(v))); } catch (e) {} else cut(v);
        done.set(this, [v, n]); return n;
      } });
    });
  };
  S.nowoif = function (what, delay, kind) {
    var old = what === '0' || what === '1', hit = old ? (what === '1' ? any(delay) : any(delay && delay[0] !== '!' ? '!' + delay : (delay || '').slice(1))) : any(what);
    like('open', w, function (go, a) {
      if (!hit(str(a[0]))) return go();
      if (!old && kind === 'obj' || old && kind) return new Proxy({}, { get: function (_, k) { return k === 'closed' ? false : k === 'then' ? undefined_ : function () {}; }, set: function () { return true; } });
      return null;
    });
  };
  S.noeval = function () { w.eval = new Proxy(w.eval, { apply: function () {} }); };
  S['noeval-if'] = function (needle) { var h = any(needle); w.eval = new Proxy(w.eval, { apply: function (t, self, a) { if (h(str(a[0]))) return; return Reflect.apply(t, self, a); } }); };
  /// The text of a node, seen before it counts.
  var words = function (name, f) {
    var is = any(/^\//.test(name) ? name : '/^' + name.replace(/[.*+?^${}()|[\]\\]/g, '\\$&') + '$/i'), see = function (n) { if (n.nodeType === 1 || n.nodeType === 3) { if (is(n.nodeName)) f(n); } };
    var o = new MutationObserver(function (l) { l.forEach(function (m) { m.addedNodes.forEach(function (n) { see(n); if (n.nodeType === 3 && n.parentNode && is(n.parentNode.nodeName)) f(n.parentNode); }); }); });
    d.querySelectorAll('*').forEach(function (n) { if (n !== d.currentScript) see(n); });
    o.observe(d, { childList: true, subtree: true }); ready(function () { setTimeout(function () { o.takeRecords(); o.disconnect(); }, 5000); }, 'complete');
  };
  var lawful = null, legal = function (s) { if (!lawful) try { lawful = w.trustedTypes ? w.trustedTypes.createPolicy('rs' + word, { createScript: function (x) { return x; } }) : { createScript: function (x) { return x; } }; } catch (e) { lawful = { createScript: function (x) { return x; } }; } return lawful.createScript(s); };
  var write = function (n, s) { try { n.textContent = n.nodeName === 'SCRIPT' ? legal(s) : s; } catch (e) {} };
  S.rmnt = function (name, needle) { var more = pairs(Array.prototype.slice.call(arguments, 2)), h = any(needle), i = more.includes ? any(more.includes) : null; words(name, function (n) { var t = n.textContent; if (t && h(t) && (!i || i(t))) write(n, ''); }); };
  S.rpnt = function (name, needle, by) { var more = pairs(Array.prototype.slice.call(arguments, 3)), r = pattern(needle), c = more.condition ? any(more.condition) : null, i = more.includes ? any(more.includes) : null; if (/^\/.*\/[a-z]*g[a-z]*$/.test(needle)) r = new RegExp(r.source, r.flags + 'g'); words(name, function (n) { var t = n.textContent; if (!t || c && !c(t) || i && !i(t)) return; r.lastIndex = 0; var x = t.replace(r, by === undefined_ ? '' : by.replace(/\\n/g, '\n').replace(/\{\{now\}\}/g, str(Date.now()))); if (x !== t) write(n, x); }); };
  S.ra = function (names, sel, when) { var l = names.split(/\s*\|\s*/), q = sel || l.map(function (n) { return '[' + n + ']'; }).join(','), f = function () { try { d.querySelectorAll(q).forEach(function (n) { l.forEach(function (a) { if (n.hasAttribute(a)) n.removeAttribute(a); }); }); } catch (e) {} }; /stay/.test(when) ? stay(f, when.replace('stay', '').trim()) : ready(f, when); };
  S.rc = function (names, sel, when) { var l = names.split(/\s*\|\s*/), q = sel || l.map(function (n) { return '.' + CSS.escape(n); }).join(','), f = function () { try { d.querySelectorAll(q).forEach(function (n) { l.forEach(function (c) { if (n.classList.contains(c)) n.classList.remove(c); }); }); } catch (e) {} }; /stay/.test(when) ? stay(f, when.replace('stay', '').trim()) : ready(f, when); };
  S.sa = function (sel, name, v) { if (/^on|^(srcdoc)$/i.test(name)) return; var f = function () { try { d.querySelectorAll(sel).forEach(function (n) { var m = /^\[(.+)\]$/.exec(v || ''), x = m ? n.getAttribute(m[1]) : v || ''; if (x !== null && n.getAttribute(name) !== x && !/^\s*javascript:/i.test(x)) n.setAttribute(name, x); }); } catch (e) {} }; stay(f); };
  var dated = function (v) { return v === '$now$' ? str(Date.now()) : v === '$currentDate$' ? Date() : v === '$currentISODate$' ? new Date().toISOString() : v; };
  S['set-cookie'] = function (name, v, path) { if (!name) return; var s = name + '=' + encodeURIComponent(dated(v || '')) + '; path=' + (path && path[0] === '/' ? path : '/') + (location.protocol === 'https:' ? '; secure' : '') + '; max-age=31536000'; if (d.cookie.split(/;\s*/).indexOf(name + '=' + encodeURIComponent(v || '')) < 0) d.cookie = s; };
  S['remove-cookie'] = function (needle) { var h = any(needle && needle[0] !== '/' ? '/^' + needle.replace(/[.*+?^${}()|[\]\\]/g, '\\$&') + '$/' : needle), f = function () { d.cookie.split(';').forEach(function (c) { var n = c.split('=')[0].trim(); if (!n || !h(n)) return; names.concat('').forEach(function (s) { ['', location.pathname, '/'].forEach(function (p) { d.cookie = n + '=; max-age=0' + (s && s.indexOf('*') < 0 ? '; domain=' + s : '') + (p ? '; path=' + p : ''); }); }); }); }; f(); w.addEventListener('beforeunload', f); };
  var store = function (which) { return function (k, v) { try { if (v === '$remove$') { if (/^\/.*\/$/.test(k)) { var r = pattern(k); Object.keys(w[which]).forEach(function (x) { if (r.test(x)) w[which].removeItem(x); }); } else w[which].removeItem(k); } else { var x = dated(v || ''); x = { undefined: 'undefined', emptyObj: '{}', emptyArr: '[]', emptyStr: '', "''": '' }[x] === undefined_ ? x : { undefined: 'undefined', emptyObj: '{}', emptyArr: '[]', emptyStr: '', "''": '' }[x]; w[which].setItem(k, x); } } catch (e) {} }; };
  S['set-local-storage-item'] = store('localStorage'); S['set-session-storage-item'] = store('sessionStorage');
  S['href-sanitizer'] = function (sel, from) {
    var get = function (n) { if (!from || from === 'text') { var m = /https?:\/\/\S+/.exec(n.textContent.trim()); return m && m[0]; } if (from[0] === '[') return n.getAttribute(from.slice(1, -1)); if (from[0] === '?') { var v = n.href; from.split(/\s+|(?=\?)|(?=#)/).filter(Boolean).forEach(function (p) { if (p[0] === '?' && v) try { v = new URL(v).searchParams.get(p.slice(1)); } catch (e) { v = null; } else if (p === '-base64' && v) try { v = atob(v); } catch (e) { v = null; } }); return v; } return null; };
    stay(function () { try { d.querySelectorAll(sel).forEach(function (n) { if (n.localName !== 'a') return; var to = get(n), u = to && new URL(to, location.href); if (u && /^https?:$/.test(u.protocol) && n.href !== u.href) n.setAttribute('href', u.href); }); } catch (e) {} });
  };
  S.nowebrtc = function () { ['RTCPeerConnection', 'webkitRTCPeerConnection'].forEach(function (n) { if (w[n]) w[n] = new Proxy(w[n], { construct: function () { return { addEventListener: function () {}, removeEventListener: function () {}, close: function () {}, createDataChannel: function () { return {}; }, createOffer: function () { return Promise.resolve({}); }, setLocalDescription: function () { return Promise.resolve(); }, setRemoteDescription: function () { return Promise.resolve(); }, addIceCandidate: function () { return Promise.resolve(); } }; } }); }); };
  S['disable-newtab-links'] = function () { d.addEventListener('click', function (e) { for (var n = e.target; n; n = n.parentNode) if (n.localName === 'a' && n.hasAttribute('target')) { e.stopPropagation(); e.preventDefault(); break; } }, { capture: true }); };
  S['window.name-defuser'] = function () { if (w === w.top) w.name = ''; };
  S['refresh-defuser'] = function (delay) { ready(function () { var m = d.querySelector('meta[http-equiv="refresh" i][content]'); if (!m) return; var s = delay ? +delay : Math.max(0, parseFloat(m.content) || 0); setTimeout(function () { w.stop(); }, s * 1000 * 0.95); }); };
  S.nobab = function () { var bad = /blockadblock|babasbmsgx|_0x[\da-f]+.*adblock|bab_elementid/i; like('setTimeout', w, function (go, a) { if (bad.test(body(a[0]))) a[0] = function () {}; return go(a); }); S['noeval-if']('/bab_elementid|babasbmsgx|blockadblock/i'); };
  S.nofab = function () { var F = function () {}, same = function () { return this; }; F.prototype.setOption = F.prototype.onDetected = F.prototype.on = same; F.prototype.check = function () { return true; }; F.prototype.emitEvent = same; F.prototype.clearEvent = function () {}; F.prototype.onNotDetected = function (f) { try { f(); } catch (e) {} return this; }; ['FuckAdBlock', 'BlockAdBlock', 'SniffAdBlock'].forEach(function (n) { S.fix(n, F); }); var one = new F(); ['fuckAdBlock', 'blockAdBlock', 'sniffAdBlock'].forEach(function (n) { S.fix(n, one); }); };
  S.fix = function (n, v) { try { Object.defineProperty(w, n, { configurable: false, get: function () { return v; }, set: function () {} }); } catch (e) {} };
  S['popads-dummy'] = function () { S.fix('PopAds', {}); S.fix('popns', {}); };
  S['trusted-click-element'] = function (sels, extra, delay) {
    if (extra) return; var l = sels.split(/\s*,\s*/), i = 0, end = Date.now() + 10000;
    var go = function () { if (i >= l.length || Date.now() > end) return; var n = null; try { n = d.querySelector(l[i]); } catch (e) { return; } if (n) { n.click(); i++; } setTimeout(go, n ? 100 : 250); };
    ready(function () { setTimeout(go, +delay || 1); });
  };
  S['alert-buster'] = function () { like('alert', w, function () {}); };
  S['trusted-suppress-native-method'] = function (path, sig, how, stack) {
    var tests = (sig || '').split(/\s*\|\s*/).map(function (s) { s = s.replace(/^"(.*)"$/, '$1'); return s === '' ? null : any(s); }), trace = stack ? any(stack) : null;
    reach(path, function (o, n) { like(n, o, function (go, a) { if (a.length < tests.length && tests.length > 1 || !tests.every(function (t, i) { var x = a[i]; if (!t) return true; if (typeof x === 'object' && x) try { x = JSON.stringify(x); } catch (e) {} return t(str(x)); }) || trace && !trace(new Error().stack)) return go(); if (how === 'abort') stop(); return how === 'debug' ? go() : undefined_; }); });
  };
  S['trusted-replace-argument'] = function (path, at, v) {
    var more = pairs(Array.prototype.slice.call(arguments, 3)), c = more.condition ? any(more.condition) : null, i = +at, rep = /^repl:\/(.+)\/(.*)\/([a-z]*)$/.exec(v || ''), x = value(v), t = function (go, a) { var old = a[i]; if (c && !c(typeof old === 'object' && old ? (function () { try { return JSON.stringify(old); } catch (e) { return ''; } })() : body(old))) return go(); a = Array.prototype.slice.call(a); a[i] = rep ? str(old).replace(new RegExp(rep[1], rep[3]), rep[2]) : x; return go(a); };
    reach(path, function (o, n) { like(n, o, t); });
  };
  S['close-window'] = function (needle) { if (any(needle)(location.pathname + location.search)) w.close(); };

    return S;
  };

  // ---- go
  if (PAGE.scripts.length) { var S = library(); PAGE.scripts.forEach(function (s) { try { if (S[s[0]]) S[s[0]].apply(null, s.slice(1)); } catch (e) {} }); }
  if (PAGE.steps.length) { walker = stepper(); plans = PAGE.steps.map(walker.plan).filter(Boolean); if (plans.length) watch(); }
})(PAGE);
