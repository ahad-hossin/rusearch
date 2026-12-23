// Asks the app what to hide: first what goes for this site, then, as the page grows, what
// the lists say about the classes and ids it turns out to have. HOW is what the app is asked first.
(function (HOW, SKIP) {
  'use strict';
  try {
    if (window !== top || !/^https?:$/.test(location.protocol)) return;
    var host = location.hostname; if (SKIP.some(function (s) { return host === s || host.endsWith('.' + s); })) return;
    var c = chrome.webview, say = c.postMessage.bind(c), d = document, known = new Set(), seen = new Set(), fresh = [], due = 0, sheet = null, css = '', more = true;
    // Adopted, so no Content-Security-Policy applies; put back if the page sets its own.
    var wear = function () { try { if (sheet && d.adoptedStyleSheets.indexOf(sheet) < 0) d.adoptedStyleSheets = Array.from(d.adoptedStyleSheets).concat(sheet); } catch (e) {} };
    c.addEventListener('message', function (e) {
      var m = e.data; if (!m || !m.shield) return;
      if (m.last) more = false;
      if (m.css) { css += m.css; sheet = sheet || new CSSStyleSheet(); sheet.replaceSync(css); wear(); }
    });
    say({ shield: HOW });
    // Read as text: asking an element for its classList makes Chromium keep one for good.
    var note = function (n) {
      var i = n.getAttribute('id'), c = n.getAttribute('class');
      if (i && !known.has(i = '#' + i)) { known.add(i); fresh.push(i); }
      if (c && !seen.has(c)) { seen.add(c); c.split(/\s+/).forEach(function (k) { if (k && !known.has(k = '.' + k)) { known.add(k); fresh.push(k); } }); }
    };
    var tick = function () { due = 0; wear(); if (!more) { o.disconnect(); known.clear(); seen.clear(); fresh = []; } else if (fresh.length) { say({ shield: 'more', have: fresh.splice(0, 4000) }); if (fresh.length) soon(); } };
    var soon = function () { if (!due) due = setTimeout(tick, d.readyState === 'loading' ? 20 : 150); };
    var o = new MutationObserver(function (list) {
      for (var i = 0; i < list.length; i++) for (var a = list[i].addedNodes, j = 0; j < a.length; j++) {
        var n = a[j]; if (n.nodeType !== 1) continue;
        note(n); if (n.firstElementChild) for (var l = n.querySelectorAll('[class],[id]'), k = 0; k < l.length; k++) note(l[k]);
      }
      soon();
    });
    o.observe(d, { childList: true, subtree: true });
    d.addEventListener('DOMContentLoaded', tick); addEventListener('load', soon);
  } catch (e) {}
})(HOW, SKIP);
