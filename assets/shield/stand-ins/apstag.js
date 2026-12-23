// Stands in for Amazon's ad auction: it is over at once and nobody has bid.
(function () {
  'use strict';
  var none = function () {}, before = (window.apstag && window.apstag._Q) || [];
  var tag = window.apstag = { init: none, setDisplayBids: none, targetingKeys: function () { return []; }, fetchBids: function (o, f) { if (typeof f === 'function') setTimeout(function () { f([]); }, 1); }, _Q: [] };
  before.forEach(function (c) { if (c[0] === 'f') tag.fetchBids.apply(null, c[1]); });
})();
