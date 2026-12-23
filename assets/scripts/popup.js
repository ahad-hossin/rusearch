(url, ubo) => {
  // Unless the extension has a use for the key itself.
  addEventListener('keydown', e => { if (e.key === 'Escape' && !e.defaultPrevented) top.close(); });
  // To Chromium every page is a tab alone in a window of its own, and so is this popup:
  // asked for "the active tab", it would name the popup itself.
  for (const api of new Set([globalThis.chrome, globalThis.browser])) {
    const t = api && api.tabs;
    if (!t || !t.query || t.query.opener) continue;
    const q = t.query.bind(t), seen = () => void api.runtime.lastError;
    // Asked before this page is given the keyboard: the page that has it is the one this opened over.
    const opener = new Promise(done => url === null ? done(null) : q({}, all => { seen(); t.getCurrent(me => { seen(); q({ active: true, lastFocusedWindow: true }, last => {
      seen();
      all = (all || []).filter(x => !me || x.id !== me.id);
      const same = all.filter(x => x.url === url), id = last && last[0] && last[0].id;
      const pick = same.length === 1 ? same[0] : (same.length ? same : all).find(x => x.id === id) || same[0];
      done(pick ? pick.id : null);
    }); }); }));
    const wrap = function (info, cb) {
      if (!info || info.active !== true || (info.windowId ?? -2) !== -2) return q.apply(null, arguments);
      const rest = { ...info };
      for (const k of ['active', 'currentWindow', 'lastFocusedWindow', 'windowId']) delete rest[k];
      const fix = (got, done) => opener.then(id => id === null ? done(got) : q(rest, all => { seen(); done((all || []).filter(x => x.id === id)); }));
      if (typeof cb === 'function') return q(info, got => api.runtime.lastError || !got ? cb(got) : fix(got, cb));
      return q(info).then(got => new Promise(done => fix(got, done)));
    };
    wrap.opener = opener;
    t.query = wrap;
    // uBlock Origin asks from its background page, which this can't reach, but takes the tab in its address.
    if (ubo && !/[?&]tabId=/.test(location.search)) opener.then(id => id !== null && location.replace(location.pathname + '?tabId=' + id));
  }
}
