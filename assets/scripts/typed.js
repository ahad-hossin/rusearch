(function () {
  'use strict';
  try {
    const seen = navigator.userActivation;
    if (seen && !seen.hasBeenActive) return false; // nobody has touched this page
    const TEXT = /^(text|email|url|tel|number|password)$/;
    // React writes what you type back as the default, so there a default means nothing.
    const react = e => Object.keys(e).some(k => k.startsWith('__react'));
    const search = e => /search|combobox/i.test([e.type, e.getAttribute('role'), e.getAttribute('inputmode'), e.getAttribute('enterkeyhint')].join(' '))
      || /^(q|s|k|query|keywords?|.*search.*)$/i.test(e.name || '') || /search/i.test((e.id || '') + (e.getAttribute('aria-label') || '') + (e.placeholder || ''))
      || !!e.closest('[role=search],search,form[action*="search" i]');
    const filled = e => { try { return e.matches(':autofill'); } catch (x) { return false; } };
    const shown = e => e.getClientRects().length > 0;
    const field = e => {
      const tag = e.localName;
      if (tag === 'textarea' || (tag === 'input' && TEXT.test(e.type))) {
        return !!e.value.trim() && !e.disabled && !e.readOnly && (e.value !== e.defaultValue || react(e)) && !filled(e) && shown(e) && !search(e);
      }
      return e.isContentEditable && !(e.parentElement && e.parentElement.isContentEditable) && !!e.textContent.trim() && shown(e) && !search(e);
    };
    const look = r => {
      if (r.designMode === 'on' && r.body && r.body.textContent.trim()) return true;
      for (const e of r.querySelectorAll('*')) {
        const tag = e.localName;
        if ((tag === 'input' || tag === 'textarea' || e.hasAttribute('contenteditable')) && field(e)) return true;
        if (e.shadowRoot && look(e.shadowRoot)) return true;
        if (tag === 'iframe') { try { if (e.contentDocument && look(e.contentDocument)) return true; } catch (x) { } }
      }
      return false;
    };
    return look(document);
  } catch (e) { return true; } // unsure: keep the page
})()
