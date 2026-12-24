// What the stand-in services (hosters/server.js) have on offer.
import { randomBytes } from 'node:crypto'
import { copyFileSync, writeFileSync } from 'node:fs'
import type { Server } from './holsdir'

const CONTROL = 'http://hosters:8000'

async function control(path: string, body?: unknown) {
  const res = await fetch(`${CONTROL}/${path}`, body === undefined ? {} : { method: 'POST', body: JSON.stringify(body) })
  return res.json()
}

export interface Trouble {
  offline?: boolean
  uncheckable?: boolean
  linkErrors?: number
  errors?: number
  status?: number
  drops?: number
  norange?: boolean
  instead?: 'page' | 'empty' | null
  hold?: boolean
  countdown?: number
  freeError?: string | null
}
interface Counters {
  checks: number
  links: number
  downloads: number
  ranges: [number, number][]
  maxConns: number
  via: string[]
}

export interface Offer {
  id: string
  name: string
  url: string
  set(t: Trouble): Promise<void>
  stats(): Promise<Counters>
  /** New content under the same link. */
  replace(content: Buffer): void
}

/** 12 characters: a valid link id on both hosters. */
const newId = () => randomBytes(6).toString('hex')

/** Puts a file on offer. `content`: its bytes, or the path of a file with them. */
export async function offer(server: Server, name: string, content: Buffer | string, options: Trouble & { on?: 'ddownload' | '1fichier' | 'direct' } = {}): Promise<Offer> {
  const { on = '1fichier', ...trouble } = options
  const id = newId()
  if (typeof content === 'string') copyFileSync(content, `/offers/${id}`)
  else writeFileSync(`/offers/${id}`, content)
  await control(`files/${id}`, { name, group: server.id, ...trouble })
  return {
    id,
    name,
    url: { ddownload: `https://ddownload.com/${id}`, '1fichier': `https://1fichier.com/?${id}`, direct: `${CONTROL}/direct/${id}/${encodeURIComponent(name)}` }[on],
    set: (t) => control(`files/${id}`, t),
    stats: () => control(`files/${id}`),
    replace: (c) => writeFileSync(`/offers/${id}`, c),
  }
}

export async function folder(offers: Offer[], password: string | null = null) {
  const id = newId()
  await control(`folders/${id}`, { links: offers.map((o) => o.url), password })
  return `https://1fichier.com/dir/${id}`
}

/** The most files of this server downloading at once. */
export const maxFilesAtOnce = async (server: Server) => ((await control(`groups/${server.id}`)) as { maxFiles: number }).maxFiles

export interface AccountTrouble {
  password?: string
  /** YYYY-MM-DD */
  expires?: string
  trafficMb?: number
  quota?: boolean
  /** null: logged out by the hoster. */
  session?: null
}

/** Accounts only this test uses. `secret` is the API key on 1fichier, the password on DDownload. */
export async function hosterAccount(service: 'ddownload' | '1fichier', options: AccountTrouble = {}) {
  const key = `user${newId()}`
  const password = `pw-${newId()}`
  await control(`accounts/${key}`, { password, ...options })
  return {
    service,
    login: service === 'ddownload' ? key : '',
    secret: service === 'ddownload' ? password : key,
    /** How the hoster names it in `via`. */
    key,
    set: (t: AccountTrouble) => control(`accounts/${key}`, t),
  }
}
export type HosterAccount = Awaited<ReturnType<typeof hosterAccount>>

/** Creates the account at the hoster and in holsdir, and waits until it was checked. */
export async function useAccount(server: Server, service: 'ddownload' | '1fichier', options: AccountTrouble = {}) {
  const account = await hosterAccount(service, options)
  const { id } = await server.api<{ id: string }>('POST', '/accounts', { service, login: account.login, secret: account.secret })
  for (;;) {
    const all = await server.api<{ id: string; status: string }[]>('GET', '/accounts')
    if (all.find((a) => a.id === id)!.status !== 'unchecked') return { ...account, id }
    await new Promise((r) => setTimeout(r, 50))
  }
}
