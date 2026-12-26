// The real DDownload: account from .env.test, links from links.txt (see `make e2e-live`).
import { readFileSync } from 'node:fs'
import { expect, test as base, type Server } from '../support/holsdir'

const env = readFileSync('/live/env', 'utf8')
const value = (key: string) => new RegExp(`^${key}="?(.*?)"?\\s*$`, 'm').exec(env)?.[1] ?? ''
const [login, ...rest] = value('HOLSDIR_LIVE_DDOWNLOAD').split(':')
/** Of the archive; empty if it has none. */
export const password = value('HOLSDIR_LIVE_DDOWNLOAD_PASSWORD')
const secret = rest.join(':')
/** Cut down to the id: many sites post them without the file's name. */
export const links = readFileSync('/live/links.txt', 'utf8').split('\n').map((l) => l.trim()).filter(Boolean).map((l) => l.split('/').slice(0, 4).join('/'))

interface Account {
  id: string
  status: string
  traffic_left: number
  checked_at: number | null
}

export async function useRealAccount(server: Server) {
  const { id } = await server.api<{ id: string }>('POST', '/accounts', { service: 'ddownload', login, secret })
  await expect.poll(async () => (await account(server, id)).status, { timeout: 60_000 }).toBe('ok')
  return id
}

export const account = async (server: Server, id: string) => (await server.api<Account[]>('GET', '/accounts')).find((a) => a.id === id)!

/** Bytes the account has left, asked for right now. */
export async function trafficLeft(server: Server, id: string) {
  const before = (await account(server, id)).checked_at
  // Times are in whole seconds.
  await new Promise((r) => setTimeout(r, 1100))
  await server.api('POST', `/accounts/${id}/check`)
  await expect.poll(async () => (await account(server, id)).checked_at, { timeout: 60_000 }).not.toBe(before)
  return (await account(server, id)).traffic_left
}

export const GB = 1e9
export const gb = (n: number) => `${(n / GB).toFixed(2)} GB`

export const test = base.extend({
  premium: false,
  page: async ({ page, server }, use) => {
    await use(page)
    expect(server.log.includes(secret), 'the password is in the log').toBe(false)
  },
})
export { expect }
