// YouTube announces its ads in the player's own data and plays them from the
// video's servers, so this takes the schedule out of that data before the
// player reads it, asks for videos without one, starts a video again when the
// server holds it back for a missing ad, and answers the blocker test. An
// answer of any other shape is handed on as it came: a change at YouTube
// brings ads back rather than breaking the video.
// Ported from YouTubeAds.swift of github.com/driceroland/Search (MIT).
(function () {
  'use strict';
  var HOSTS = ['youtube.com', 'www.youtube.com', 'm.youtube.com', 'music.youtube.com',
      'youtube-nocookie.com', 'www.youtube-nocookie.com'];
  if (HOSTS.indexOf(location.hostname) < 0) return;
  // Filled in by shield.rs: sites the blocker is off for, which may embed a player.
  var PAUSED = [];
  try {
    var over = location.ancestorOrigins, top = over && over.length ? new URL(over[over.length - 1]).hostname : location.hostname;
    for (var p = 0; p < PAUSED.length; p++) if (top === PAUSED[p] || top.endsWith('.' + PAUSED[p])) return;
  } catch (e) {}
  var apply = Reflect.apply, owns = Object.prototype.hasOwnProperty,
      define = Object.defineProperty, isArray = Array.isArray,
      rawParse = JSON.parse, rawStringify = JSON.stringify, assign = Object.assign,
      rawAtob = window.atob, rawBtoa = window.btoa,
      rawDecode = window.decodeURIComponent, rawEncode = window.encodeURIComponent;
  var ads = ['adPlacements', 'adSlots', 'playerAds', 'adBreakHeartbeatParams'];
  var marks = ['responseContext', 'playabilityStatus', 'streamingData', 'videoDetails'];
  function plain(o) { return o !== null && typeof o === 'object' && !isArray(o); }
  function youtubes(o) {
    for (var i = 0; i < marks.length; i++) if (apply(owns, o, [marks[i]])) return true;
    return false;
  }
  function strip(o) {
    if (!plain(o) || !youtubes(o)) return false;
    var cut = false;
    for (var i = 0; i < ads.length; i++) if (apply(owns, o, [ads[i]])) { delete o[ads[i]]; cut = true; }
    return cut;
  }
  var wall = 'bkaEnforcementMessageViewModel';
  function walled(v) {
    return plain(v) && plain(v.errorScreen) && apply(owns, v.errorScreen, ['enforcementMessageViewModel']);
  }
  function hold(o) {
    var aux = o.auxiliaryUi, shown = plain(aux) && plain(aux.messageRenderers) && aux.messageRenderers;
    if (!shown || !apply(owns, shown, [wall]) || !apply(owns, o, ['playabilityStatus'])) return;
    var status = o.playabilityStatus, details = o.videoDetails, refused = false;
    define(o, 'playabilityStatus', {
      get: function () { return status; },
      set: function (v) { if (walled(v)) refused = true; else status = v; },
      enumerable: true, configurable: true
    });
    define(o, 'videoDetails', {
      get: function () { return details; },
      set: function (v) { if (v !== undefined || !refused) details = v; },
      enumerable: true, configurable: true
    });
  }
  function videoOf(o) {
    var d = plain(o) && o.videoDetails;
    if (!plain(d) || d.isLive === true || d.isLiveContent === true) return null;
    return typeof d.videoId === 'string' ? d.videoId : null;
  }
  function one(o) {
    if (!plain(o)) return;
    var cut = strip(o), id = videoOf(o);
    if (youtubes(o)) hold(o);
    if (apply(owns, o, ['playerResponse']) && plain(o.playerResponse)) {
      if (strip(o.playerResponse)) cut = true;
      id = id || videoOf(o.playerResponse);
      if (youtubes(o.playerResponse)) hold(o.playerResponse);
    }
    if (cut && id) {
      rememberStripped(id);
      later(id);
    }
    return cut;
  }
  function prune(value) {
    try {
      if (isArray(value)) {
        for (var i = 0; i < value.length && i < 8; i++) one(value[i]);
      } else {
        one(value);
      }
    } catch (e) {}
    return value;
  }
  try {
    var parse = JSON.parse;
    if (typeof parse === 'function') {
      define(JSON, 'parse', {
        value: ({ parse(text, reviver) { return prune(apply(parse, JSON, arguments)); } }).parse,
        writable: true, enumerable: false, configurable: true
      });
    }
  } catch (e) {}
  try {
    var json = typeof Response === 'function' && Response.prototype.json;
    var then = Promise.prototype.then;
    if (typeof json === 'function') {
      define(Response.prototype, 'json', {
        value: ({ json() { return apply(then, apply(json, this, []), [prune]); } }).json,
        writable: true, enumerable: true, configurable: true
      });
    }
  } catch (e) {}
  var tested = /^https?:\/\/(?:googleads\.g\.doubleclick\.net\/pagead\/id|(?:[^\/]+\.)?youtube\.com(?:\/api\/stats\/ads|\/pagead\/|\/ptracking|\/api\/stats\/qoe\?.*adformat=))/;
  function answered(u) {
    try { return tested.test(String(new URL(u, location.href))); } catch (e) { return false; }
  }
  var ask = 'oAEBogYBLg', askRefused = false;
  function playerRequest(u) {
    try {
      var url = new URL(u, location.href);
      return (url.pathname === '/youtubei/v1/player' || url.pathname === '/youtubei/v1/get_watch')
        && HOSTS.indexOf(url.hostname) >= 0;
    } catch (e) { return false; }
  }
  function withAsk(params) {
    if (params === undefined || params === null || params === '') return ask;
    if (typeof params !== 'string' || typeof rawAtob !== 'function' || typeof rawBtoa !== 'function') return null;
    var decoded = params, pct = false;
    if (params.indexOf('%') >= 0) {
      if (typeof rawDecode !== 'function' || typeof rawEncode !== 'function') return null;
      try { decoded = rawDecode(params); } catch (e) { return null; }
      pct = decoded !== params;
    }
    var url = /[-_]/.test(decoded), padded = decoded.indexOf('=') >= 0, text = decoded.replace(/=+$/, '');
    var std = text.replace(/-/g, '+').replace(/_/g, '/');
    while (std.length % 4) std += '=';
    var mine = ask.replace(/-/g, '+').replace(/_/g, '/');
    while (mine.length % 4) mine += '=';
    var joined;
    try { joined = apply(rawBtoa, window, [apply(rawAtob, window, [std]) + apply(rawAtob, window, [mine])]); } catch (e) { return null; }
    if (url) joined = joined.replace(/\+/g, '-').replace(/\//g, '_');
    var out = padded ? joined : joined.replace(/=+$/, '');
    return pct ? rawEncode(out) : out;
  }
  function rephrase(text) {
    if (!ask || askRefused || typeof text !== 'string') return null;
    var o;
    try { o = apply(rawParse, JSON, [text]); } catch (e) { return null; }
    if (!plain(o) || !plain(o.context) || !plain(o.context.client)) return null;
    var name = o.context.client.clientName;
    if (name !== 'WEB' && name !== 'MWEB') return null;
    var target = plain(o.playerRequest) ? o.playerRequest : o;
    if (typeof target.videoId !== 'string') return null;
    var params = withAsk(target.params);
    if (params === null) return null;
    target.params = params;
    var playback = target.playbackContext, content = plain(playback) && playback.contentPlaybackContext;
    if (plain(content) && typeof content.referer === 'string' && content.referer.indexOf('#') < 0) content.referer += '#reloadxhr';
    return apply(rawStringify, JSON, [o]);
  }
  var RawRequest = window.Request, RawResponse = window.Response, RawBlob = window.Blob;
  var Unzip = window.DecompressionStream, Zip = window.CompressionStream;
  var Encoder = window.TextEncoder, Decoder = window.TextDecoder;
  function bytesOf(input, init) {
    var body = init && init.body;
    if (typeof body === 'string') return Promise.resolve(body);
    if (body instanceof ArrayBuffer || ArrayBuffer.isView(body)) return Promise.resolve(body);
    if (body == null && RawRequest && input instanceof RawRequest && input.method === 'POST') return input.clone().arrayBuffer();
    return null;
  }
  function rephraseBody(body) {
    if (typeof body === 'string') return Promise.resolve(rephrase(body));
    var view = new Uint8Array(ArrayBuffer.isView(body) ? body.buffer.slice(body.byteOffset, body.byteOffset + body.byteLength) : body);
    var zipped = view.length > 2 && view[0] === 0x1f && view[1] === 0x8b;
    if (zipped && !(Unzip && Zip)) return Promise.resolve(null);
    if (!zipped && !(Encoder && Decoder)) return Promise.resolve(null);
    var text = zipped
      ? new RawResponse(new RawBlob([view]).stream().pipeThrough(new Unzip('gzip'))).text()
      : Promise.resolve(new Decoder().decode(view));
    return text.then(function (t) {
      var again = rephrase(t);
      if (again === null) return null;
      if (!zipped) return new Encoder().encode(again);
      return new RawResponse(new RawBlob([again]).stream().pipeThrough(new Zip('gzip'))).arrayBuffer();
    });
  }
  function playabilityOf(o) {
    if (!plain(o)) return null;
    if (plain(o.playabilityStatus) && typeof o.playabilityStatus.status === 'string') return o.playabilityStatus.status;
    if (plain(o.playerResponse) && plain(o.playerResponse.playabilityStatus)
        && typeof o.playerResponse.playabilityStatus.status === 'string') return o.playerResponse.playabilityStatus.status;
    return null;
  }
  function playable(response) {
    if (!response || typeof response.status !== 'number') return Promise.resolve(true);
    if (response.status >= 400 && response.status < 500) { askRefused = true; return Promise.resolve(false); }
    if (!response.ok || typeof response.clone !== 'function') return Promise.resolve(true);
    return response.clone().text().then(function (t) {
      var o = apply(rawParse, JSON, [t]);
      var status = null;
      if (isArray(o)) {
        for (var i = 0; i < o.length && i < 8 && status === null; i++) status = playabilityOf(o[i]);
      } else {
        status = playabilityOf(o);
      }
      return typeof status !== 'string' || status === 'OK';
    }, function () { return true; }).then(null, function () { return true; });
  }
  try {
    var fetch = window.fetch;
    if (typeof fetch === 'function') {
      window.fetch = ({ fetch(input, init) {
        var u = typeof input === 'string' || input instanceof URL ? input : input && input.url;
        if (u && answered(u)) return Promise.resolve(new Response('', { status: 200, statusText: 'OK' }));
        if (u && ask && !askRefused && playerRequest(u)) {
          var self = this, args = arguments, read = null, original = args;
          try {
            if (RawRequest && input instanceof RawRequest) original = [input.clone()];
            read = bytesOf(input, init);
          } catch (e) { read = null; }
          if (read) {
            var asIs = function () { return apply(fetch, self, original); };
            return read.then(rephraseBody).then(function (body) {
              if (body === null) return asIs();
              var changed = assign({}, init, { body: body });
              var sent = RawRequest && input instanceof RawRequest
                ? apply(fetch, self, [new RawRequest(input, changed)])
                : apply(fetch, self, [input, changed]);
              return sent.then(function (response) {
                return playable(response).then(function (keep) { return keep ? response : asIs(); });
              });
            }, asIs);
          }
        }
        return apply(fetch, this, arguments);
      } }).fetch;
    }
  } catch (e) {}
  try {
    var X = XMLHttpRequest.prototype, open = X.open, send = X.send, asked = new WeakMap();
    X.open = ({ open(method, u) {
      if (answered(u)) asked.set(this, String(new URL(u, location.href))); else asked.delete(this);
      return apply(open, this, arguments);
    } }).open;
    X.send = ({ send() {
      var u = asked.get(this);
      if (!u) return apply(send, this, arguments);
      var request = this;
      define(request, 'readyState', { value: 4 });
      define(request, 'status', { value: 200 });
      define(request, 'statusText', { value: 'OK' });
      define(request, 'responseText', { value: '' });
      define(request, 'response', { value: '' });
      define(request, 'responseURL', { value: u });
      setTimeout(function () {
        request.dispatchEvent(new Event('readystatechange'));
        request.dispatchEvent(new ProgressEvent('load'));
        request.dispatchEvent(new ProgressEvent('loadend'));
      }, 0);
    } }).send;
  } catch (e) {}
  try {
    var beacon = navigator.sendBeacon;
    if (typeof beacon === 'function') {
      navigator.sendBeacon = ({ sendBeacon(u) {
        return answered(u) ? true : apply(beacon, this, arguments);
      } }).sendBeacon;
    }
  } catch (e) {}
  var sabr = 'html5_enable_t1_enf_on_sabr';
  function quiet(d) {
    try {
      var configs = plain(d) && d.WEB_PLAYER_CONTEXT_CONFIGS;
      if (plain(configs)) {
        for (var k in configs) {
          var c = configs[k];
          if (plain(c) && typeof c.serializedExperimentFlags === 'string' && c.serializedExperimentFlags.indexOf(sabr + '=true') >= 0)
            c.serializedExperimentFlags = c.serializedExperimentFlags.split(sabr + '=true').join(sabr + '=false');
        }
      }
      var flags = plain(d) && d.EXPERIMENT_FLAGS;
      if (plain(flags) && flags[sabr] === true) flags[sabr] = false;
    } catch (e) {}
  }
  try {
    if (!apply(owns, window, ['ytcfg'])) {
      var cfg;
      define(window, 'ytcfg', {
        get: function () { return cfg; },
        set: function (value) {
          cfg = value;
          try {
            if (plain(value) && typeof value.set === 'function' && typeof value.d === 'function') {
              var set = value.set, d = value.d;
              value.set = ({ set() {
                var result = apply(set, this, arguments);
                try { quiet(apply(d, value, [])); } catch (e) {}
                return result;
              } }).set;
            }
          } catch (e) {}
        },
        enumerable: true, configurable: true
      });
    }
  } catch (e) {}
  var cutFirst = false;
  ['ytInitialPlayerResponse', 'ytInitialData'].forEach(function (name) {
    try {
      if (apply(owns, window, [name])) return;
      var held;
      define(window, name, {
        get: function () { return held; },
        set: function (value) {
          if (name === 'ytInitialPlayerResponse') {
            try { if (one(value)) cutFirst = true; } catch (e) {}
            held = value;
          } else {
            held = prune(value);
          }
        },
        enumerable: true, configurable: true
      });
    } catch (e) {}
  });
  var kicked = Object.create(null), watching = Object.create(null);
  var stripped = Object.create(null), strippedOrder = [];
  function rememberStripped(id) {
    if (!stripped[id]) {
      strippedOrder.push(id);
      if (strippedOrder.length > 64) {
        var oldest = strippedOrder.shift();
        if (oldest) delete stripped[oldest];
      }
    }
    stripped[id] = Date.now();
  }
  function kickedLately(id) { return kicked[id] && Date.now() - kicked[id] < 60000; }
  function seconds(t) {
    if (!t) return 0;
    if (/^\d+$/.test(t)) return +t;
    var m = /^(?:(\d+)h)?(?:(\d+)m)?(?:(\d+)s)?$/.exec(t);
    return m ? (+(m[1] || 0)) * 3600 + (+(m[2] || 0)) * 60 + (+(m[3] || 0)) : 0;
  }
  function videoPlaying(video) {
    return !!(video && !video.paused && video.readyState >= 2 && video.currentTime > 0
              && (video.videoWidth === undefined || video.videoWidth > 0));
  }
  function currentWatchId() {
    try {
      if (location.pathname !== '/watch') return null;
      return new URLSearchParams(location.search).get('v');
    } catch (e) { return null; }
  }
  function currentShortsId() {
    try {
      if (location.pathname.indexOf('/shorts/') !== 0) return null;
      var m = location.pathname.match(/^\/shorts\/([^/?]+)/);
      return m ? m[1] : null;
    } catch (e) { return null; }
  }
  function currentPageVideoId() { return currentWatchId() || currentShortsId(); }
  function playerForPage() {
    if (location.pathname.indexOf('/shorts') === 0) {
      return document.getElementById('shorts-player') || document.getElementById('movie_player');
    }
    return document.getElementById('movie_player');
  }
  function playlistIndex(player, id) {
    if (!player || typeof player.getPlaylist !== 'function' || typeof player.getPlaylistIndex !== 'function'
        || typeof player.playVideoAt !== 'function') return -1;
    var pl = player.getPlaylist(), idx = player.getPlaylistIndex();
    return isArray(pl) && typeof idx === 'number' && idx >= 0 && pl[idx] === id ? idx : -1;
  }
  try {
    document.addEventListener('DOMContentLoaded', function () {
      try {
        if (location.pathname !== '/watch' || location.hostname.indexOf('music.') === 0) return;
        var query = new URLSearchParams(location.search), id = query.get('v');
        if (!id) return;
        var listed = !!query.get('list');
        var at = seconds(query.get('t') || query.get('start')), href = location.href;
        if (listed && at > 0) return;
        if (!cutFirst && !stripped[id]) return;
        var until = Date.now() + 10000, retried = false, kickAt = 0;
        (function look() {
          if (location.href !== href || Date.now() > until) return;
          var player = document.getElementById('movie_player');
          if (player && (listed ? typeof player.playVideoAt === 'function' : typeof player.loadVideoById === 'function')) {
            var video = player.querySelector('video');
            if (videoPlaying(video)) return;
            var data = typeof player.getVideoData === 'function' ? player.getVideoData() : null;
            if (data && data.video_id && data.video_id !== id) { setTimeout(look, 100); return; }
            var idx = listed ? playlistIndex(player, id) : -1;
            if (listed && idx < 0) { setTimeout(look, 100); return; }
            if (!kickAt) {
              if (kickedLately(id)) return;
              kicked[id] = Date.now();
              kickAt = Date.now();
              try { if (listed) player.playVideoAt(idx); else player.loadVideoById(id, at); } catch (e) {}
              setTimeout(look, 100);
              return;
            }
            if (video && video.paused && video.currentTime > 0) return;
            if (!retried && Date.now() - kickAt >= 2500) {
              retried = true;
              kicked[id] = Date.now();
              try { if (listed) player.playVideoAt(idx); else player.loadVideoById(id, at); } catch (e) {}
              return;
            }
            if (retried) return;
          }
          setTimeout(look, 100);
        })();
      } catch (e) {}
    }, { once: true });
  } catch (e) {}
  function checkNav() {
    try {
      var id = currentPageVideoId();
      if (id && stripped[id]) later(id);
    } catch (e) {}
  }
  try { document.addEventListener('yt-navigate-finish', checkNav); } catch (e) {}
  try { window.addEventListener('popstate', checkNav); } catch (e) {}
  function later(id) {
    if (kickedLately(id) || watching[id]) return;
    var keys = Object.keys(watching);
    if (keys.length >= 3) {
      var active = currentPageVideoId(), drop = null;
      for (var i = 0; i < keys.length; i++) {
        if (keys[i] !== active) { drop = keys[i]; break; }
      }
      if (!drop) return;
      delete watching[drop];
    }
    var token = {};
    watching[id] = token;
    var until = Date.now() + 15000, since = 0, playingSince = 0;
    (function look() {
      try {
        if (watching[id] !== token) return;
        if (kickedLately(id) || Date.now() > until) { delete watching[id]; return; }
        var query = new URLSearchParams(location.search);
        var onWatch = location.pathname === '/watch' && query.get('v') === id;
        var onShorts = currentShortsId() === id;
        if (!onWatch && !onShorts) { setTimeout(look, 100); return; }
        var player = playerForPage();
        var data = player && typeof player.getVideoData === 'function' ? player.getVideoData() : null;
        if (!player || !data || data.video_id !== id) { setTimeout(look, 100); return; }
        var listed = false, t = null, idx = -1;
        if (onWatch) {
          if (location.hostname.indexOf('music.') === 0) { delete watching[id]; return; }
          listed = !!query.get('list');
          t = query.get('t') || query.get('start');
          if (listed) {
            if (t || typeof player.playVideoAt !== 'function') { delete watching[id]; return; }
            idx = playlistIndex(player, id);
            if (idx < 0) { setTimeout(look, 100); return; }
          }
        }
        if (!listed && typeof player.loadVideoById !== 'function') {
          delete watching[id]; return;
        }
        var video = player.querySelector('video');
        if (videoPlaying(video)) {
          if (!playingSince) playingSince = Date.now();
          if (Date.now() - playingSince >= 300) { delete watching[id]; return; }
          setTimeout(look, 100);
          return;
        }
        if (playingSince) {
          if (video && video.paused) { delete watching[id]; return; }
          playingSince = 0;
          since = 0;
        }
        if (!since) since = Date.now();
        if (Date.now() - since >= 1000) {
          delete watching[id];
          kicked[id] = Date.now();
          if (listed) player.playVideoAt(idx);
          else if (t) player.loadVideoById(id, seconds(t));
          else player.loadVideoById({ videoId: id });
          return;
        }
      } catch (e) {}
      setTimeout(look, 100);
    })();
  }
  // An ad that plays all the same goes by muted, and is skipped once YouTube
  // offers to. Never sped up or seeked: the player takes that for a blocker,
  // and a stitched-in ad's end is the video's own.
  var muted = new WeakMap();
  function look(event) {
    try {
      var video = event.target;
      if (!(video instanceof HTMLVideoElement)) return;
      var player = video.closest('.html5-video-player');
      if (player && player.classList.contains('ad-showing')) {
        if (!muted.has(video)) { muted.set(video, video.muted); video.muted = true; }
        var button = player.querySelector('.ytp-skip-ad-button, .ytp-ad-skip-button-modern, .ytp-ad-skip-button');
        if (button && button.getClientRects().length) button.click();
      } else if (muted.has(video)) {
        var was = muted.get(video);
        muted.delete(video);
        video.muted = was;
      }
    } catch (e) {}
  }
  ['playing', 'timeupdate', 'durationchange', 'emptied'].forEach(function (type) {
    document.addEventListener(type, look, true);
  });
})();
