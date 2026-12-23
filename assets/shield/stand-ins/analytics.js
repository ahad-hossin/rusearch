// Stands in for Google Analytics and Tag Manager: counts nothing, and calls back whoever waits for it.
(function () {
  'use strict';
  var none = function () {}, w = window, name = w.GoogleAnalyticsObject || 'ga', before = (w[name] && w[name].q) || [];
  var tracker = { get: none, set: none, send: none };
  var call = function (f) { try { if (typeof f === 'function') setTimeout(f, 1); } catch (e) {} };
  var ga = function () {
    for (var i = 0; i < arguments.length; i++) { var a = arguments[i]; if (a && typeof a === 'object' && a.hitCallback) return call(a.hitCallback); }
    var last = arguments[arguments.length - 1];
    if (typeof last === 'function') call(function () { last(tracker); });
  };
  ga.create = function () { return tracker; }; ga.getByName = function () { return tracker; }; ga.getAll = function () { return [tracker]; }; ga.remove = none; ga.loaded = true;
  w[name] = ga;
  Array.prototype.forEach.call(before, function (a) { ga.apply(null, a); });
  var layer = w.dataLayer;
  if (layer && typeof layer.push === 'function') {
    var push = layer.push, look = function (x) { if (x && typeof x === 'object') { call(x.eventCallback); if (x[2] && typeof x[2] === 'object') call(x[2].event_callback); } };
    layer.push = function (x) { look(x); return push.apply(layer, arguments); };
    Array.prototype.forEach.call(layer, look);
  }
})();
