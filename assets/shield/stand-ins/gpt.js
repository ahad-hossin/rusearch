// Stands in for Google's ad tag: says yes to everything and shows nothing.
(function () {
  'use strict';
  var none = function () {}, same = function () { return this; }, list = function () { return []; };
  var chain = function (names, more) { var o = more || {}; names.split(' ').forEach(function (n) { if (!o[n]) o[n] = same; }); return o; };
  var service = function () {
    return chain('addEventListener removeEventListener setTargeting clearTargeting set setCentering setCookieOptions setForceSafeFrame setLocation setPublisherProvidedId setPrivacySettings setRequestNonPersonalizedAds setSafeFrameConfig setTagForChildDirectedTreatment setVideoContent',
      { get: function () { return null; }, getAttributeKeys: list, getTargeting: list, getTargetingKeys: list, getSlots: list, enableSingleRequest: none, enableLazyLoad: none, enableAsyncRendering: none, enableSyncRendering: none, disableInitialLoad: none, isInitialLoadDisabled: function () { return true; }, collapseEmptyDivs: none, refresh: none, clear: none, display: none, updateCorrelator: none, enableVideoAds: none, notifyUnfilledSlots: none });
  };
  var ads = service(), other = service();
  var slot = function (path, size, id) {
    return chain('addService clearCategoryExclusions clearTargeting defineSizeMapping set setCategoryExclusion setClickUrl setCollapseEmptyDiv setForceSafeFrame setSafeFrameConfig setTargeting updateTargetingFromMap setConfig',
      { get: function () { return null; }, getAdUnitPath: function () { return path || ''; }, getAttributeKeys: list, getCategoryExclusions: list, getDomId: function () { return id || ''; }, getResponseInformation: function () { return null; }, getSlotElementId: function () { return id || ''; }, getSlotId: function () { return this; }, getTargeting: list, getTargetingKeys: list, getSizes: list });
  };
  var g = window.googletag = window.googletag || {}, queue = g.cmd || [];
  g.apiReady = g.pubadsReady = true;
  g.pubads = function () { return ads; };
  g.companionAds = g.content = function () { return other; };
  g.defineSlot = g.defineOutOfPageSlot = slot;
  g.destroySlots = g.disablePublisherConsole = g.display = g.enableServices = g.openConsole = g.setAdIframeTitle = g.setConfig = none;
  g.getVersion = function () { return ''; };
  g.sizeMapping = function () { return chain('addSize', { build: function () { return null; } }); };
  g.cmd = [];
  g.cmd.push = function () { for (var i = 0; i < arguments.length; i++) try { arguments[i](); } catch (e) {} return 1; };
  queue.forEach(function (f) { g.cmd.push(f); });
})();
