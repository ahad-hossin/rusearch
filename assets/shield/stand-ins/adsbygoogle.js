// Stands in for AdSense: takes every request for an ad and leaves its place empty.
(function () {
  'use strict';
  window.adsbygoogle = { loaded: true, push: function () {} };
  var done = function () { document.querySelectorAll('ins.adsbygoogle').forEach(function (i) { i.setAttribute('data-adsbygoogle-status', 'done'); i.setAttribute('data-ad-status', 'unfilled'); i.style.setProperty('display', 'none', 'important'); }); };
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', done); else done();
})();
