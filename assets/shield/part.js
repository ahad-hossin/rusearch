// Which of the scripts in this file are for this site. DATA is text, read only where the site is in it: [T, S], T: them, S: { site: numbers in T, or -1 - n for an exception }.
(function (DATA) {
  'use strict';
  var h = location.hostname; if (!h) try { h = new URL(location.ancestorOrigins[0]).hostname; } catch (e) {}
  var p = h.split('.'), n = p.length, names = [], on = [], off = [], i;
  for (i = 0; i < n; i++) names.push(p.slice(i).join('.'));
  if (names.some(function (x) { return SKIP.indexOf(x) >= 0; })) return;
  var end = n > 2 && p[n - 1].length === 2 && /^(co|com|org|net|gov|gob|ac|edu|or|ne|go|gv|ltd|plc|me|nom|in|id)$/.test(p[n - 2]) ? 2 : 1;
  for (i = 0; i < n - end; i++) names.push(p.slice(i, n - end).join('.') + '.*');
  if (!names.some(function (x) { return DATA.indexOf('"' + x + '":') >= 0; })) return;
  var both = JSON.parse(DATA), T = both[0], S = both[1];
  names.forEach(function (x) { if (Object.prototype.hasOwnProperty.call(S, x)) S[x].forEach(function (i) { if (i < 0) off.push(-1 - i); else if (on.indexOf(i) < 0) on.push(i); }); });
  if (off.some(function (i) { return T[i][0] === '*'; })) return;
  on = on.filter(function (i) { return off.indexOf(i) < 0; }).map(function (i) { return T[i]; });
  if (on.length) ENGINE
})