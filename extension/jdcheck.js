// What the real jdcheck.js would set; that one can't load (the extension blocks it, and page
// CSPs only allow it from 127.0.0.1).
// Pages reset it (`jdownloader = false`) before checking, so pin it: writes are ignored.
Object.defineProperty(window, 'jdownloader', { get: () => true, set() {}, configurable: false })

// Its failed load would make the page warn "is JDownloader running?": report it as loaded.
// Capture on window runs before the script element's own onerror.
addEventListener(
  'error',
  (e) => {
    const el = e.target
    if (el instanceof HTMLScriptElement && /^http:\/\/(127\.0\.0\.1|localhost):9666\/jdcheck\.js/.test(el.src)) {
      e.stopImmediatePropagation()
      el.dispatchEvent(new Event('load'))
    }
  },
  true,
)
