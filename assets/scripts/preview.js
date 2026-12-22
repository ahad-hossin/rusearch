// Asks for a link to be opened as a preview. MODE: { key: 'alt' | 'shift' | '', plain: 'site' | 'all' | '' }
(mode => {
  const host = window.chrome && window.chrome.webview;
  if (!host || window !== window.top) return;
  const say = host.postMessage.bind(host);
  const link = e => {
    const a = e.composedPath().find(n => n && n.localName === 'a' && n.href);
    if (!a) return null;
    try {
      const u = new URL(typeof a.href === 'string' ? a.href : a.href.baseVal, document.baseURI);
      return u.protocol === 'http:' || u.protocol === 'https:' ? { u, a } : null;
    } catch { return null; }
  };
  const send = (e, u) => {
    e.preventDefault(); e.stopImmediatePropagation();
    say({ preview: u.href, x: Math.round(e.clientX * devicePixelRatio), y: Math.round(e.clientY * devicePixelRatio) });
  };
  if (mode.key) addEventListener('click', e => {
    if (!e.isTrusted || e.button || e.ctrlKey || e.metaKey || e.altKey !== (mode.key === 'alt') || e.shiftKey !== (mode.key === 'shift')) return;
    const l = link(e);
    if (l) send(e, l.u);
  }, true);
  // After the page has had its say: what it handles itself is left to it.
  if (mode.plain) addEventListener('click', e => {
    if (!e.isTrusted || e.button || e.defaultPrevented || e.ctrlKey || e.metaKey || e.altKey || e.shiftKey) return;
    const l = link(e);
    if (!l || l.a.hasAttribute('download')) return;
    const site = h => h.split('.').slice(-2).join('.');
    if (l.u.href.split('#')[0] === location.href.split('#')[0]) return;
    if (mode.plain === 'site' && site(l.u.hostname) === site(location.hostname)) return;
    send(e, l.u);
  });
})(MODE);
