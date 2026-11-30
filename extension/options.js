// Dynamic rules persist across browser restarts, so saving is all there is: no background worker.
const input = document.getElementById('target')
const status = document.getElementById('status')

chrome.storage.local.get('target').then(async ({ target }) => {
  input.value = target ?? ''
  // Firefox lets the user revoke site access in the add-on settings, which breaks forwarding.
  if (target && !(await chrome.permissions.contains({ origins: ['<all_urls>'] }))) {
    status.textContent = 'Site access was revoked: save again to grant it.'
  }
})

document.getElementById('form').addEventListener('submit', async (e) => {
  e.preventDefault()
  let target = input.value.trim()
  if (target && !/^https?:\/\//.test(target)) target = `http://${target}`
  let base = ''
  if (target) {
    try {
      const url = new URL(target)
      base = `${url.protocol}//${url.host}`
    } catch {
      status.textContent = 'Not a valid address.'
      return
    }
  }
  // Firefox treats host_permissions as optional: without them the redirect and the injected
  // script silently do nothing. Requested first, while the click still counts as user input.
  if (base && !(await chrome.permissions.request({ origins: ['<all_urls>'] }))) {
    status.textContent = 'Needs access to all sites to catch Click\'n\'Load.'
    return
  }
  await chrome.declarativeNetRequest.updateDynamicRules({
    removeRuleIds: [1, 2],
    addRules: base
      ? [{
          id: 1,
          action: { type: 'redirect', redirect: { regexSubstitution: `${base}/\\2` } },
          condition: {
            regexFilter: '^http://(127\\.0\\.0\\.1|localhost):9666/(.*)$',
            // Without a list main_frame is left out, and many buttons post the form into a new tab.
            resourceTypes: ['main_frame', 'sub_frame', 'script', 'xmlhttprequest', 'other'],
          },
        }, {
          // jdcheck.js is answered by the injected script; blocked here so the page's CSP
          // violation report (sent to the site) doesn't carry the holsdir address.
          id: 2,
          priority: 2,
          action: { type: 'block' },
          condition: { regexFilter: '^http://(127\\.0\\.0\\.1|localhost):9666/jdcheck\\.js', resourceTypes: ['script'] },
        }]
      : [],
  })
  // Pages only allow jdcheck.js from 127.0.0.1 (CSP), so the redirected one is blocked;
  // setting what it would set from an injected script isn't subject to the page's CSP.
  await chrome.scripting.unregisterContentScripts({ ids: ['jdcheck'] }).catch(() => {})
  if (base) {
    await chrome.scripting.registerContentScripts([
      { id: 'jdcheck', js: ['jdcheck.js'], matches: ['<all_urls>'], allFrames: true, runAt: 'document_start', world: 'MAIN' },
    ])
  }
  await chrome.storage.local.set({ target: base })
  input.value = base
  status.textContent = base ? `Forwarding to ${base}` : 'Forwarding off.'
})
