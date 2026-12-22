(function () {
  try {
    if (navigator.globalPrivacyControl === true) return;
    Object.defineProperty(Navigator.prototype, 'globalPrivacyControl', {
      get: ({ globalPrivacyControl() { return true; } }).globalPrivacyControl, enumerable: true, configurable: true
    });
  } catch (e) {}
})();
