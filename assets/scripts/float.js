(function () {
  'use strict';
  try {
    const all = [];
    let out = false;
    const look = doc => {
      if (doc.pictureInPictureElement) { doc.exitPictureInPicture().catch(() => { }); out = true; }
      const dig = r => {
        all.push(...r.querySelectorAll('video'));
        for (const e of r.querySelectorAll('*')) {
          if (e.shadowRoot) dig(e.shadowRoot);
          else if (e.localName === 'iframe') { try { if (e.contentDocument) look(e.contentDocument); } catch (x) { } }
        }
      };
      dig(doc);
    };
    look(document);
    if (out) return 'off';
    const area = v => { const r = v.getBoundingClientRect(); return r.width * r.height; };
    const best = all.filter(v => v.readyState > 0 && v.videoWidth > 0)
      .map(v => ({ v, live: !v.paused && !v.ended, a: area(v) }))
      .filter(x => x.live || x.a > 10000).sort((a, b) => b.live - a.live || b.a - a.a)[0];
    if (!best || !document.pictureInPictureEnabled) return 'none';
    best.v.removeAttribute('disablepictureinpicture');
    best.v.requestPictureInPicture().catch(() => { });
    return 'on';
  } catch (e) { return 'none'; }
})()
