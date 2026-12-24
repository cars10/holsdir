// A holsdir server of its own for each test, started from the production image's binary.
import { spawn, type ChildProcess } from 'node:child_process'
import { randomBytes } from 'node:crypto'
import { existsSync, mkdirSync, readdirSync, rmSync } from 'node:fs'
import { test as base, expect, type Page } from '@playwright/test'
import { useAccount, type Offer } from './hosters'

export const PASSWORD = 'e2e-admin-password'

// Each worker has its own range, below the ports the system hands out by itself.
let ports = 0
const freePort = () => 10_000 + Number(process.env.TEST_PARALLEL_INDEX) * 200 + (ports++ % 200)

export interface File {
  id: string
  name: string
  url: string
  status: string
  retries: number
  error: string | null
  bytes_done: number
  size: number | null
  online: boolean | null
  route: string | null
}
export interface Package {
  id: string
  name: string
  dir_name: string
  staged: boolean
  priority: number
  finished_at: number | null
  download_path: string | null
  extract_path: string | null
  folder_removed: boolean
  password: string | null
  files: File[]
  archives: { status: string; error: string | null; first_part: string; depth: number }[]
  organize_status: string | null
  organize_note: string | null
  moves: { source: string; target: string; unsorted: boolean }[]
}

export class Server {
  /** Also the name of this server's folders and of its group at the stand-in hosters. */
  readonly id = `e2e-${randomBytes(5).toString('hex')}`
  readonly data = `/holsdir/data/${this.id}`
  readonly downloads = `/holsdir/downloads/${this.id}`
  readonly media = `/holsdir/media/${this.id}`
  log = ''
  url = ''
  clicknload = ''
  env: Record<string, string> = {}
  cookie = ''
  private process: ChildProcess | null = null
  private ports: number[] = []

  async start() {
    if (!this.ports.length) this.ports = [freePort(), freePort()]
    this.url = `http://127.0.0.1:${this.ports[0]}`
    this.clicknload = `http://127.0.0.1:${this.ports[1]}`
    mkdirSync(this.data, { recursive: true })
    const p = spawn('holsdir', {
      detached: true, // A process group, for stop().
      env: {
        ...process.env,
        HOLSDIR_BIND: `127.0.0.1:${this.ports[0]}`,
        HOLSDIR_CLICKNLOAD_BIND: `127.0.0.1:${this.ports[1]}`,
        HOLSDIR_DATA_DIR: this.data,
        NO_COLOR: '1',
        ...this.env,
      },
    })
    this.process = p
    const read = (chunk: Buffer) => (this.log += chunk)
    p.stdout.on('data', read)
    p.stderr.on('data', read)
    await expect.poll(() => fetch(`${this.url}/api/v1/auth/status`).then((r) => r.status, () => p.exitCode ?? 'starting'), { message: 'holsdir starts', intervals: [20] }).toBe(200)
  }

  /** SIGTERM, like `docker stop`; SIGKILL, like a crash or a power cut. */
  async stop(signal: 'SIGTERM' | 'SIGKILL' = 'SIGTERM') {
    const p = this.process
    if (!p || p.exitCode !== null || p.signalCode) return
    const gone = new Promise((r) => p.once('exit', r))
    p.kill(signal)
    await gone
    // Its container would end with it, and take a running 7-Zip or hook along.
    try {
      process.kill(-p.pid!, 'SIGKILL')
    } catch {
      // Nothing left.
    }
  }

  async restart(signal?: 'SIGTERM' | 'SIGKILL') {
    await this.stop(signal)
    await this.start()
  }

  setupToken() {
    return /setup token: ([0-9a-f]{64})/.exec(this.log)![1]!
  }

  async request(method: string, path: string, body?: unknown, headers: Record<string, string> = {}) {
    return fetch(`${this.url}/api/v1${path}`, {
      method,
      headers: { cookie: this.cookie, 'x-holsdir-csrf': '1', ...(body !== undefined && { 'content-type': 'application/json' }), ...headers },
      body: body === undefined ? undefined : JSON.stringify(body),
    })
  }

  async api<T = unknown>(method: string, path: string, body?: unknown): Promise<T> {
    const res = await this.request(method, path, body)
    const text = await res.text()
    if (!res.ok) throw new Error(`${method} ${path}: ${res.status} ${text}`)
    return (text ? JSON.parse(text) : undefined) as T
  }

  /** Password set and wizard skipped, folders of its own. */
  async setUp() {
    const res = await this.request('POST', '/auth/setup', { setup_token: this.setupToken(), password: PASSWORD })
    expect(res.status).toBe(204)
    this.cookie = res.headers.get('set-cookie')!.split(';')[0]!
    await this.api('PUT', '/settings/onboarding', { step: null })
    await this.settings({
      download_dir: this.downloads,
      movies_dir: `${this.media}/Movies`,
      series_dir: `${this.media}/Series`,
      unsorted_dir: `${this.media}/Unsorted`,
      extract_min_free: 0,
    })
  }

  settings(patch: Record<string, unknown>) {
    return this.api('PATCH', '/settings', patch)
  }

  /** Lets the page in without going through the login form. */
  async logIn(page: Page) {
    const [name, value] = this.cookie.split('=') as [string, string]
    await page.context().addCookies([{ name, value, url: this.url }])
  }

  packages() {
    return this.api<Package[]>('GET', '/packages')
  }

  async package(name: string) {
    const found = (await this.packages()).filter((p) => p.name === name)
    expect(found, `packages named ${name}`).toHaveLength(1)
    return found[0]!
  }

  /** Adds links and starts them right away, all in one package. */
  add(name: string, offers: Offer[], more: Record<string, unknown> = {}) {
    return this.api('POST', '/packages', { urls: offers.map((o) => o.url), name, autostart: true, ...more })
  }

  /** Waits until the package passes `check`, and returns it. */
  async until(name: string, what: string, check: (p: Package) => boolean, timeout = 30_000) {
    let p: Package | undefined
    await expect
      .poll(async () => ((p = (await this.packages()).find((p) => p.name === name)) && check(p)) || JSON.stringify(p, null, 1), { message: `${name}: ${what}`, timeout, intervals: [100] })
      .toBe(true)
    return p!
  }

  finished(name: string, timeout?: number) {
    return this.until(name, 'finished', (p) => !!p.finished_at, timeout)
  }

  /** Finished and organized, however that went. */
  organized(name: string, timeout?: number) {
    return this.until(name, 'organized', (p) => ['done', 'partial', 'failed'].includes(p.organize_status ?? ''), timeout)
  }

  /** Messages in the log on the Logs page. */
  async messages() {
    return (await this.api<{ message: string }[]>('GET', '/log?limit=1000')).map((e) => e.message)
  }

  async destroy() {
    await this.stop()
    for (const dir of [this.data, this.downloads, this.media]) rmSync(dir, { recursive: true, force: true })
  }
}

/** Every file below `dir`, relative to it, without holsdir's folder marker. */
export const tree = (dir: string) =>
  existsSync(dir)
    ? readdirSync(dir, { recursive: true, withFileTypes: true })
        .filter((e) => e.isFile() && e.name !== '.holsdir')
        .map((e) => `${e.parentPath}/${e.name}`.slice(dir.length + 1))
        .sort()
    : []

/** For the setup itself: `fresh` has no password yet, `page` is not logged in. */
export const freshTest = base.extend<{ fresh: Server }>({
  fresh: async ({}, use, info) => {
    const server = new Server()
    await server.start()
    await use(server)
    if (info.status !== info.expectedStatus) await info.attach('holsdir.log', { body: server.log })
    await server.destroy()
  },
  baseURL: async ({ fresh }, use) => use(fresh.url),
})

/** For everything after it: `server` is set up, `page` logged in. */
export const test = freshTest.extend<{ server: Server; premium: boolean }>({
  /** Has a 1fichier account. Without one every file waits for a countdown, one after the other:
   *  only for tests about that. */
  premium: [true, { option: true }],
  server: async ({ fresh, premium }, use) => {
    await fresh.setUp()
    if (premium) await useAccount(fresh, '1fichier')
    await use(fresh)
  },
  page: async ({ page, server }, use) => {
    await server.logIn(page)
    await use(page)
  },
})
export { expect }

/** What most tests click and read on the pages. */
export const ui = (page: Page) => {
  const button = (name: string) => page.getByRole('button', { name, exact: true })
  return {
    button,
    tab: async (tab: 'unfinished' | 'active' | 'attention' | 'finished' | 'all') => page.goto(`/downloads?tab=${tab}`),
    /** Opens a page and waits until live updates arrive there. */
    live: async (path: string) => {
      const socket = page.waitForEvent('websocket')
      await page.goto(path)
      await (await socket).waitForEvent('framereceived')
    },
    /** A package's row, staged or not, open or not. */
    row: (name: string) => page.locator('div.group').filter({ has: page.locator(`button[aria-label="Expand ${name}"], button[aria-label="Collapse ${name}"]`) }),
    expand: (name: string) => button(`Expand ${name}`).click(),
    /** An entry of the package's menu; dangerous ones ask for a second click. */
    menu: async (name: string, entry: string, confirm = false) => {
      await button(`Actions for ${name}`).click()
      const item = page.locator(':popover-open').locator('a, button').filter({ hasText: new RegExp(`^\\s*${entry}`) })
      await item.click()
      if (confirm) await item.click()
    },
    /** Fills the Add links form and sends it. */
    addLinks: async (text: string, fields: { name?: string; password?: string } = {}) => {
      await page.goto('/add')
      await page.locator('textarea').fill(text)
      await page.getByLabel('Package name').fill(fields.name ?? '')
      await page.getByLabel('Archive password').fill(fields.password ?? '')
      await button('Add links').click()
      await expect(page.locator('textarea')).toHaveValue('')
    },
  }
}
