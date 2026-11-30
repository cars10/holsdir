// Catches Click'n'Load to 127.0.0.1:9666 at the network layer, so nothing in the page (fetch,
// XHR, forms) is patched, which sites may check for. Works the same in Chrome and Firefox:
// - declarativeNetRequest answers the requests the way JDownloader would (jdcheck.js says it
//   runs, /flash/add* says "success") from files in cnl/, so no request leaves the browser;
// - a non-blocking webRequest listener reads the /flash/add* form data and this posts it to
//   holsdir, where the page's CSP and mixed-content rules (https page, http LAN server) don't
//   apply.
// Chrome's MV3 can't block in webRequest, hence the split.

const ACCESS = { origins: ['<all_urls>'] }
const CNL = '^http://(?:127\\.0\\.0\\.1|localhost):9666/'
const RULE_IDS = [1, 2, 3, 4, 5]
const TIMEOUT = 20_000

const SUBRESOURCES = ['sub_frame', 'script', 'xmlhttprequest', 'ping', 'object', 'other']

async function getSettings() {
  const { server = '', enabled = true } = await chrome.storage.local.get(['server', 'enabled'])
  return { server, enabled }
}

/** Whether forwarding is on and able to work. Firefox makes host access optional. */
async function getState() {
  const { server, enabled } = await getSettings()
  const access = await chrome.permissions.contains(ACCESS)
  return { server, enabled, access, active: Boolean(server && enabled && access) }
}

// Rules persist across restarts and updates, so they only change with the settings. Calls are
// chained: two overlapping updates would race on the same rule ids.
let applying = Promise.resolve()
function apply() {
  applying = applying.then(applyNow, applyNow)
}

async function applyNow() {
  const state = await getState()
  await chrome.declarativeNetRequest.updateDynamicRules({
    removeRuleIds: RULE_IDS,
    addRules: state.active ? rules(state.server) : [],
  })
}

function rules(server) {
  const redirect = (id, priority, path, resourceTypes, redirect) => ({
    id,
    priority,
    action: { type: 'redirect', redirect },
    condition: { regexFilter: CNL + path, resourceTypes },
  })
  return [
    // Files in the extension, not data: URLs: Firefox rejects data: redirects (and with them the
    // whole rule update).
    redirect(1, 2, 'jdcheck\\.js', SUBRESOURCES, { extensionPath: '/cnl/jdcheck.js' }),
    redirect(2, 2, 'crossdomain\\.xml', SUBRESOURCES, { extensionPath: '/cnl/crossdomain.xml' }),
    // The links themselves are posted by the webRequest listener below.
    redirect(3, 2, 'flash/add', SUBRESOURCES, { extensionPath: '/cnl/success.txt' }),
    // A form posted into a tab: browsers refuse top-level data: pages, so an extension page
    // takes the navigation instead and steps back.
    redirect(4, 2, 'flash/add', ['main_frame'], { extensionPath: '/sent.html' }),
    // "/", "/flash": holsdir answers these like JDownloader.
    redirect(5, 1, '(.*)$', [...SUBRESOURCES, 'main_frame'], { regexSubstitution: `${server}/\\1` }),
  ]
}

// Registered at the top level so the service worker (Chrome) or event page (Firefox) wakes for it.
chrome.webRequest.onBeforeRequest.addListener(
  (details) => {
    if (new URL(details.url).port === '9666') relay(details)
  },
  // Firefox match patterns can't hold a port (they then never match), so the port is checked above.
  { urls: ['http://127.0.0.1/flash/add*', 'http://localhost/flash/add*'] },
  ['requestBody'],
)

/** Posts one Click'n'Load request to the server and reports the result on the page. */
async function relay(details) {
  const { active, server } = await getState()
  if (!active) return
  const serverHost = new URL(server).host
  const { pathname, search } = new URL(details.url)
  const post = details.method !== 'GET'
  const body = post ? encodeBody(details.requestBody) : ''
  const pkg = new URLSearchParams(post ? body : search).get('package')?.trim() || ''
  const noticeTab = await tabToNotify(details)
  let reply
  try {
    const res = await fetch(server + pathname + search, {
      method: post ? 'POST' : 'GET',
      headers: post ? { 'content-type': 'application/x-www-form-urlencoded' } : undefined,
      body: post ? body : undefined,
      credentials: 'omit',
      signal: AbortSignal.timeout(TIMEOUT),
    })
    const text = await res.text()
    // holsdir answers "success" or "failed <reason>".
    const ok = res.ok && !/^\s*failed/i.test(text)
    const error = ok ? '' : text.trim().replace(/^failed\s*/i, '') || `${res.status} ${res.statusText}`
    reply = { ok, status: res.status, error }
  } catch (err) {
    reply = { ok: false, status: 0, error: err?.name === 'TimeoutError' ? `${serverHost} did not answer` : `Can't reach ${serverHost}` }
  }
  const site = noticeTab?.url ? safeHost(noticeTab.url) : ''
  await chrome.storage.local.set({ last: { at: Date.now(), ok: reply.ok, site, package: pkg, error: reply.error } })
  if (noticeTab) {
    chrome.scripting
      .executeScript({ target: { tabId: noticeTab.id }, func: showNotice, args: [{ ...reply, server: serverHost, package: pkg }] })
      .catch(() => {})
  }
}

/**
 * The tab whose page sent the links. A form posted into a new tab would be left on sent.html
 * with nothing to go back to, so that tab is closed and its opener gets the notice instead.
 */
async function tabToNotify(details) {
  if (details.tabId < 0) return null
  const tab = await chrome.tabs.get(details.tabId).catch(() => null)
  if (details.type !== 'main_frame' || !tab || (tab.url && tab.url !== 'about:blank')) return tab
  chrome.tabs.remove(tab.id).catch(() => {})
  return tab.openerTabId != null ? chrome.tabs.get(tab.openerTabId).catch(() => null) : null
}

/** Browsers give url-encoded and multipart bodies as formData, anything else as raw bytes. */
function encodeBody(requestBody) {
  if (requestBody?.formData) {
    return new URLSearchParams(Object.entries(requestBody.formData).flatMap(([k, vs]) => vs.map((v) => [k, v]))).toString()
  }
  const decoder = new TextDecoder()
  return (requestBody?.raw ?? []).map((part) => (part.bytes ? decoder.decode(part.bytes) : '')).join('')
}

function safeHost(url) {
  try {
    return new URL(url).host
  } catch {
    return ''
  }
}

/** Runs in the page (isolated world): a short toast, since the page itself shows nothing. */
function showNotice(reply) {
  const state = (window.__holsdirNotice ??= {})
  if (!document.body) return
  if (!state.host) {
    state.host = document.createElement('holsdir-notice')
    state.host.attachShadow({ mode: 'open' }).innerHTML = `
      <style>
        :host { all: initial; }
        .box {
          position: fixed; z-index: 2147483647; left: 50%; bottom: 24px;
          transform: translate(-50%, 12px); opacity: 0; transition: opacity .2s, transform .2s;
          display: flex; align-items: center; gap: 12px; max-width: min(92vw, 420px);
          padding: 12px 16px; border-radius: 14px; background: #16161d; color: #f4f4f8;
          font: 500 14px/1.35 system-ui, -apple-system, "Segoe UI", Roboto, sans-serif;
          box-shadow: 0 12px 32px rgba(0,0,0,.28), 0 0 0 1px rgba(255,255,255,.06);
        }
        .box.show { opacity: 1; transform: translate(-50%, 0); }
        .dot { flex: none; width: 22px; height: 22px; border-radius: 50%; display: grid; place-items: center;
               font-size: 13px; font-weight: 700; color: #fff; background: #22a06b; }
        .err .dot { background: #e5484d; }
        .sub { display: block; color: #a8a8b8; font-weight: 400; font-size: 12.5px; margin-top: 2px;
               overflow: hidden; text-overflow: ellipsis; white-space: nowrap; max-width: 340px; }
      </style>
      <div class="box" role="status"><span class="dot"></span><span><span class="title"></span><span class="sub"></span></span></div>`
  }
  if (!state.host.isConnected) document.documentElement.append(state.host)
  const root = state.host.shadowRoot
  const box = root.querySelector('.box')
  box.classList.toggle('err', !reply.ok)
  root.querySelector('.dot').textContent = reply.ok ? '✓' : '!'
  root.querySelector('.title').textContent = reply.ok ? `Links sent to ${reply.server}` : "Click'n'Load failed"
  root.querySelector('.sub').textContent = reply.ok ? reply.package : reply.error || `Server answered ${reply.status}`
  requestAnimationFrame(() => box.classList.add('show'))
  clearTimeout(state.timer)
  state.timer = setTimeout(() => box.classList.remove('show'), reply.ok ? 3500 : 6000)
}

/** Checks that a Click'n'Load server answers at `server`. */
async function test(server) {
  try {
    const res = await fetch(`${server}/jdcheck.js`, { credentials: 'omit', signal: AbortSignal.timeout(8000) })
    const text = await res.text()
    if (!res.ok || !/jdownloader\s*=\s*true/.test(text)) {
      return { ok: false, error: `Answered, but not as Click'n'Load (${res.status})` }
    }
    return { ok: true, version: text.match(/version\s*=\s*['"]([^'"]+)/)?.[1] || '' }
  } catch (err) {
    return { ok: false, error: err?.name === 'TimeoutError' ? 'No answer' : 'Not reachable' }
  }
}

chrome.runtime.onMessage.addListener((msg, sender, sendResponse) => {
  // Only the popup sends messages: there are no content scripts.
  if (sender.tab) return
  if (msg?.type === 'state') {
    getState().then(sendResponse)
    return true
  }
  if (msg?.type === 'test' && typeof msg.server === 'string') {
    test(msg.server).then(sendResponse)
    return true
  }
})

chrome.storage.onChanged.addListener((changes) => {
  if (changes.server || changes.enabled) apply()
})
chrome.permissions.onAdded.addListener(apply)
chrome.permissions.onRemoved.addListener(apply)

// Version 1 stored the address as `target` and registered a page script that patched
// `jdownloader`; both persist across updates. Its rules use ids 1 and 2, which apply() replaces.
chrome.runtime.onInstalled.addListener(async ({ reason }) => {
  if (reason === 'update') {
    const { target, server } = await chrome.storage.local.get(['target', 'server'])
    if (target && !server) await chrome.storage.local.set({ server: target })
    await chrome.storage.local.remove('target')
    await chrome.scripting.unregisterContentScripts({ ids: ['jdcheck'] }).catch(() => {})
  }
  apply()
})
