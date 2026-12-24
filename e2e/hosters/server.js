// The services holsdir talks to, as far as it uses them: https on 443 under the real host names,
// the DLC key service on 80. The tests say on 8000 what is on offer and how it misbehaves, and
// read there what holsdir did:
//   POST /files/<id>, /accounts/<login or key>, /folders/<id>   sets or changes one (JSON)
//   /direct/<id>/<name>   the file itself, a plain link
//   GET  the same                                               reads it, with its counters
import { createReadStream, readFileSync, statSync } from 'node:fs'
import http from 'node:http'
import https from 'node:https'
import { setTimeout as sleep } from 'node:timers/promises'

// Every test makes its own ids and accounts, so tests running at once don't meet here.
const store = { files: new Map(), accounts: new Map(), folders: new Map() }

const newFile = () => ({
  name: 'file.bin',
  offline: false,
  /** The check fails instead of saying online or offline. */
  uncheckable: false,
  /** Asking for a download link fails this many times (-1: always). */
  linkErrors: 0,
  /** Downloads answered with `status` (-1: all). */
  errors: 0,
  status: 503,
  /** Downloads cut off halfway. */
  drops: 0,
  /** No range support. */
  norange: false,
  /** 'page': a web page instead of the file; 'empty': nothing. */
  instead: null,
  /** Stop halfway through the file until this is false again. */
  hold: false,
  /** Seconds the free download page counts down; an error text to show there. */
  countdown: 0,
  freeError: null,
  /** Counters. */
  checks: 0,
  links: 0,
  downloads: 0,
  ranges: [],
  conns: 0,
  maxConns: 0,
  via: [],
})
const newAccount = () => ({ password: null, expires: '2099-04-26', trafficMb: 51200, quota: false, logins: 0, session: null })
const make = { files: newFile, accounts: newAccount, folders: () => ({ links: [], password: null }) }

/** Downloads open right now and the most there were, per `group` (a test's own name). */
const groups = new Map()

const pathOf = (id) => `/offers/${id}`
const sizeOf = (id) => statSync(pathOf(id)).size

const send = (res, body, headers = {}, status = 200) => {
  res.writeHead(status, { 'content-type': typeof body === 'string' ? 'text/html' : 'application/json', ...headers })
  res.end(typeof body === 'string' ? body : JSON.stringify(body))
}
const read = async (req) => {
  let body = ''
  for await (const chunk of req) body += chunk
  return body
}

async function download(req, res, id, file) {
  const range = /^bytes=(\d+)-(\d*)$/.exec(req.headers.range ?? '')
  // holsdir asks for the first byte to learn the size: not a download.
  const probe = req.method === 'HEAD' || req.headers.range === 'bytes=0-0'
  if (!probe) file.downloads++
  if (file.offline) return send(res, 'gone', {}, 404)
  if (!probe && file.errors !== 0) {
    if (file.errors > 0) file.errors--
    return send(res, 'busy', {}, file.status)
  }
  if (file.instead === 'page') return send(res, '<html><title>Please log in</title></html>')
  const size = file.instead === 'empty' ? 0 : sizeOf(id)
  const ranged = range && !file.norange
  if (ranged && !size) return send(res, '', {}, 416)
  const start = ranged ? Number(range[1]) : 0
  const end = ranged && range[2] ? Number(range[2]) : size - 1
  res.writeHead(ranged ? 206 : 200, {
    'content-type': 'application/octet-stream',
    'content-length': end - start + 1,
    'content-disposition': `attachment; filename*=UTF-8''${encodeURIComponent(file.name)}`,
    ...(!file.norange && { 'accept-ranges': 'bytes' }),
    ...(ranged && { 'content-range': `bytes ${start}-${end}/${size}` }),
  })
  if (probe || !size) return size ? createReadStream(pathOf(id), { start, end }).pipe(res) : res.end()

  file.ranges.push([start, end])
  const group = groups.get(file.group) ?? { files: new Map(), maxFiles: 0 }
  groups.set(file.group, group)
  group.files.set(id, (group.files.get(id) ?? 0) + 1)
  group.maxFiles = Math.max(group.maxFiles, group.files.size)
  file.maxConns = Math.max(file.maxConns, ++file.conns)
  let open = true
  res.on('close', () => {
    open = false
    file.conns--
    if (group.files.get(id) === 1) group.files.delete(id)
    else group.files.set(id, group.files.get(id) - 1)
  })
  const drop = file.drops > 0
  if (drop) file.drops--
  let sent = start
  for await (const chunk of createReadStream(pathOf(id), { start, end })) {
    while (open && file.hold && sent >= start + (end - start) / 2) await sleep(20)
    if (!open) return
    if (drop && sent >= start + (end - start) / 2) return res.destroy()
    if (!res.write(chunk)) await Promise.race([new Promise((r) => res.once('drain', r)), new Promise((r) => res.once('close', r))])
    sent += chunk.length
  }
  res.end()
}

async function ddownload(req, res, url) {
  const [login, session] = /xfss=([^;]+)/.exec(req.headers.cookie ?? '')?.[1].split('.') ?? []
  const known = store.accounts.get(login)
  const account = known?.session === session ? known : undefined
  if (url.pathname === '/login')
    return send(res, '<form method="POST" action=""><input type="hidden" name="op" value="login"><input type="hidden" name="token" value="t1"></form>', { 'set-cookie': 'srv=a1; path=/' })
  if (url.searchParams.get('op') === 'my_account') {
    if (!account) return send(res, '<title>Login</title>')
    const until = new Date(account.expires).toLocaleDateString('en-GB', { day: 'numeric', month: 'long', year: 'numeric', timeZone: 'UTC' })
    return send(res, `<a href="/?op=logout">Logout</a> Premium account expire <b>${until}</b> <i data-traffic="${account.trafficMb}"></i>`)
  }
  if (url.pathname === '/' && req.method === 'POST') {
    const form = new URLSearchParams(await read(req))
    const a = store.accounts.get(form.get('login'))
    if (!a || form.get('token') !== 't1' || form.get('password') !== a.password) return send(res, 'Incorrect Login or Password')
    a.session = `s${++a.logins}`
    return send(res, '', { 'set-cookie': `xfss=${form.get('login')}.${a.session}; path=/`, location: '/' }, 302)
  }
  const id = url.pathname.slice(1)
  const file = store.files.get(id)
  if (!file || file.offline) return send(res, 'File Not Found')
  if (req.method === 'POST') {
    file.links++
    if (!account) return send(res, 'Countdown')
    if (account.quota) return send(res, 'You have reached the download-limit: 100 GB for the last 1 days')
    if (file.linkErrors !== 0) {
      if (file.linkErrors > 0) file.linkErrors--
      return send(res, '<title>Oops</title>')
    }
    file.via.push(login)
    return send(res, '', { location: `https://dl.ddownload.com/d/${id}` }, 302)
  }
  if (!file.links) file.checks++
  if (file.uncheckable) return send(res, '<title>Maintenance</title>')
  send(res, `<b class="dk-dl-name">${file.name}</b><i class="dk-dl-size">${sizeOf(id)} B</i>
    <form method="POST" action=""><input type="hidden" name="op" value="download2"><input type="hidden" name="id" value="${id}"></form>`)
}

async function fichier(req, res, url) {
  if (url.pathname === '/check_links.pl') {
    const links = new URLSearchParams(await read(req)).getAll('links[]')
    const line = (link) => {
      const id = link.split('?')[1]?.split('&')[0]
      const file = store.files.get(id)
      if (file) file.checks++
      if (!file || file.offline) return `${link};;;NOT FOUND`
      return file.uncheckable ? '' : `${link};${file.name};${sizeOf(id)}`
    }
    return send(res, links.map(line).join('\n'))
  }
  if (url.pathname.startsWith('/dir/')) {
    const folder = store.folders.get(url.pathname.slice(5))
    if (!folder) return send(res, 'no such folder', {}, 404)
    const given = req.method === 'POST' ? new URLSearchParams(await read(req)).get('pass') : null
    if (folder.password && folder.password !== given) return send(res, '<form>password</form>')
    return send(
      res,
      folder.links.map((link) => {
        const id = link.split('?')[1]
        return { link, filename: store.files.get(id).name, size: sizeOf(id) }
      }),
    )
  }
  // A free download: a page with a form, then one with the link.
  const id = url.search.slice(1).split('&')[0]
  const file = store.files.get(id)
  if (!file || file.offline) return send(res, 'The requested file does not exist', {}, 404)
  if (file.freeError) return send(res, `<p>${file.freeError}</p>`)
  if (req.method !== 'POST') {
    file.pageAt = Date.now()
    return send(res, `<script>var ct = ${file.countdown};</script><form method="post" action="https://1fichier.com/?${id}"><input type="hidden" name="adz" value="1"></form>`)
  }
  if (Date.now() - file.pageAt < file.countdown * 1000)
    return send(res, `<p>Not yet</p><script>var ct = ${file.countdown};</script><form method="post" action="https://1fichier.com/?${id}"><input type="hidden" name="adz" value="1"></form>`)
  file.links++
  file.via.push('free')
  send(res, `<a href="https://dl.1fichier.com/${id}" class="ok">Click here to download the file</a>`)
}

async function fichierApi(req, res, url) {
  const body = JSON.parse((await read(req)) || '{}')
  const key = (req.headers.authorization ?? '').replace('Bearer ', '')
  const account = store.accounts.get(key)
  if (!account) return send(res, { status: 'KO', message: 'Not authenticated #1' }, {}, 403)
  if (url.pathname === '/v1/user/info.cgi') {
    account.logins++
    return send(res, { status: 'OK', subscription_end: `${account.expires} 12:00:00` })
  }
  if (url.pathname === '/v1/download/get_token.cgi') {
    const id = body.url.split('?')[1]
    const file = store.files.get(id)
    if (!file || file.offline) return send(res, { status: 'KO', message: 'Resource not found #469' }, {}, 404)
    file.links++
    if (file.linkErrors !== 0) {
      if (file.linkErrors > 0) file.linkErrors--
      return send(res, { status: 'KO', message: 'out of order' }, {}, 500)
    }
    file.via.push(key)
    return send(res, { status: 'OK', url: `https://dl.1fichier.com/${id}` })
  }
  send(res, { status: 'KO', message: 'unknown call' }, {}, 500)
}

// --- Names. Both databases know the same titles.
const MOVIES = {
  nosferatu: { names: { en: 'Nosferatu', de: 'Nosferatu – Eine Symphonie des Grauens', fr: 'Nosferatu le vampire' }, date: '1922-02-16' },
  metropolis: { names: { en: 'Metropolis', de: 'Metropolis', fr: 'Métropolis' }, date: '1927-01-10' },
}
const SHOWS = {
  bonanza: { id: 7, names: { en: 'Bonanza', de: 'Bonanza', fr: 'Au pays de Bonanza' }, date: '1959-09-12' },
}
const EPISODE = { en: 'Episode', de: 'Folge', fr: 'Épisode' }

function tmdb(req, res, url) {
  const key = url.searchParams.get('api_key')
  if (key === 'tmdb-down') return send(res, {}, {}, 503)
  if (key !== 'e2e-tmdb-key' && req.headers.authorization !== 'Bearer eyJ-e2e-tmdb-token') return send(res, {}, {}, 401)
  const lang = url.searchParams.get('language')
  const query = url.searchParams.get('query')?.toLowerCase()
  const results = (x, field, dateField) => ({ results: x ? [{ id: x.id, [field]: x.names[lang] ?? x.names.en, [dateField]: x.date }] : [] })
  if (url.pathname === '/3/search/movie') return send(res, results(MOVIES[query], 'title', 'release_date'))
  if (url.pathname === '/3/search/tv') return send(res, results(SHOWS[query], 'name', 'first_air_date'))
  const ep = /^\/3\/tv\/7\/season\/(\d+)\/episode\/(\d+)$/.exec(url.pathname)
  if (ep) return send(res, { name: `${EPISODE[lang] ?? EPISODE.en} ${ep[2]}`, air_date: '1959-09-19' })
  send(res, {}, {}, 404)
}

function tvmaze(req, res, url) {
  if (url.pathname === '/search/shows') {
    const show = SHOWS[url.searchParams.get('q').toLowerCase()]
    return send(res, show ? [{ show: { id: show.id, name: show.names.en, language: 'English', premiered: show.date } }] : [])
  }
  const n = url.searchParams.get('number')
  // The show ends with episode 19.
  return n > 19 ? send(res, {}, {}, 404) : send(res, { name: `Episode ${n}`, airdate: '1959-09-19' })
}

const hosts = {
  'ddownload.com': ddownload,
  '1fichier.com': fichier,
  'api.1fichier.com': fichierApi,
  'api.themoviedb.org': tmdb,
  'api.tvmaze.com': tvmaze,
}

const guarded = (handler) => async (req, res) => {
  const url = new URL(req.url, `https://${req.headers.host}`)
  try {
    await handler(req, res, url)
  } catch (e) {
    console.error(req.method, url.href, e)
    if (!res.headersSent) send(res, 'broken', {}, 500)
  }
}

https
  .createServer(
    { key: readFileSync('/tls/key.pem'), cert: readFileSync('/tls/cert.pem') },
    guarded(async (req, res, url) => {
      const id = url.pathname.replace(/^\/(d\/)?/, '')
      const file = store.files.get(id)
      if (url.hostname.startsWith('dl.') && file) return download(req, res, id, file)
      const handler = hosts[url.hostname]
      return handler ? handler(req, res, url) : send(res, 'not here', {}, 404)
    }),
  )
  .listen(443)

// The DLC key service: for the containers the tests make, the key's last characters are its answer.
http
  .createServer(
    guarded(async (req, res, url) => {
      const rc = url.searchParams.get('data').slice(-24).replaceAll(' ', '+')
      send(res, rc.startsWith('KKKK') ? 'limit reached' : `<rc>${rc}</rc>`)
    }),
  )
  .listen(80)

http
  .createServer(
    guarded(async (req, res, url) => {
      const [, kind, id] = url.pathname.split('/')
      if (!kind) return send(res, 'ok')
      // Any web server, without a hoster around it.
      if (kind === 'direct') return download(req, res, id, store.files.get(id))
      if (kind === 'groups') return send(res, { maxFiles: groups.get(id)?.maxFiles ?? 0 })
      const map = store[kind]
      if (req.method === 'POST') map.set(id, Object.assign(map.get(id) ?? make[kind](), JSON.parse(await read(req))))
      send(res, map.get(id) ?? null)
    }),
  )
  .listen(8000)
