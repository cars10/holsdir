import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import type { Schemas } from '../api/client'
import { archive, file, pkg } from '../testing'
import { useLive } from './live'

class FakeSocket {
  static all: FakeSocket[] = []
  onopen?: () => void
  onmessage?: (m: { data: string }) => void
  onclose?: () => void
  constructor(readonly url: string) {
    FakeSocket.all.push(this)
  }
  close() {
    this.onclose?.()
  }
}

const socket = () => FakeSocket.all.at(-1)!
const receive = (ev: Schemas['Event']) => socket().onmessage!({ data: JSON.stringify(ev) })
const snapshot = (over: Partial<Extract<Schemas['Event'], { type: 'snapshot' }>> = {}) =>
  receive({ type: 'snapshot', packages: [], paused: false, accounts: [], intakes: [], archive_progress: {}, ...over })
const progress = (id: string, over: Partial<Schemas['FileProgress']> = {}) =>
  receive({ type: 'progress', total_speed: 500, files: [{ id, bytes_done: 40, speed: 500, connections: 2, verifying: false, countdown: 0, ...over }] })

beforeEach(() => {
  vi.useFakeTimers()
  vi.stubGlobal('WebSocket', FakeSocket)
  vi.stubGlobal('location', { protocol: 'https:', host: 'nas:8080' })
  FakeSocket.all = []
  setActivePinia(createPinia())
  useLive().connect()
  socket().onopen!()
})
afterEach(() => {
  vi.useRealTimers()
  vi.unstubAllGlobals()
})

test('a snapshot replaces everything known before', () => {
  const live = useLive()
  snapshot({ packages: [pkg({ id: 'old', files: [file({ id: 'f' })] })] })
  progress('f')
  receive({ type: 'links_checking', ids: ['f'] })
  receive({ type: 'account_checking', id: 'a' })

  snapshot({ packages: [pkg({ id: 'new' })], paused: true, archive_progress: { x: 30 } })
  expect([...live.packages.keys()]).toEqual(['new'])
  expect(live.paused).toBe(true)
  expect(live.archiveProgress.get('x')).toBe(30)
  expect([live.progress.size, live.checking.size, live.accountChecking.size]).toEqual([0, 0, 0])
})

test('live progress counts until the file stops downloading', () => {
  const live = useLive()
  const running = file({ id: 'f', package_id: 'p', status: 'downloading', bytes_done: 10 })
  snapshot({ packages: [pkg({ id: 'p', files: [running] })] })
  expect(live.fileDone(running)).toBe(10)
  progress('f')
  expect(live.fileDone(running)).toBe(40)
  expect(live.totalSpeed).toBe(500)

  receive({ type: 'file', file: { ...running, status: 'done', bytes_done: 100 } })
  const stored = live.packages.get('p')!.files[0]!
  expect([stored.status, live.fileDone(stored)]).toEqual(['done', 100])
  expect(live.totalSpeed, 'the server goes quiet, the speed must not stick').toBe(0)
})

test('events for packages it does not know are ignored', () => {
  const live = useLive()
  snapshot()
  receive({ type: 'file', file: file({ package_id: 'gone' }) })
  receive({ type: 'archive', archive: archive({ package_id: 'gone' }) })
  expect(live.packages.size).toBe(0)
})

test('archives are added once, then updated in place', () => {
  const live = useLive()
  snapshot({ packages: [pkg({ id: 'p' })] })
  const [a, b] = [archive({ id: 'a', package_id: 'p', status: 'extracting' }), archive({ id: 'b', package_id: 'p' })]
  receive({ type: 'archive', archive: a })
  receive({ type: 'archive', archive: b })
  receive({ type: 'archive_progress', id: 'a', package_id: 'p', percent: 50 })
  expect(live.archiveProgress.get('a')).toBe(50)
  receive({ type: 'archive', archive: { ...a, status: 'done' } })
  expect(live.packages.get('p')!.archives.map((x) => [x.id, x.status])).toEqual([['a', 'done'], ['b', 'pending']])
  expect(live.archiveProgress.has('a')).toBe(false)
})

test('a link check ends with its file event', () => {
  const live = useLive()
  snapshot({ packages: [pkg({ id: 'p', files: [file({ id: 'f', package_id: 'p' })] })] })
  receive({ type: 'links_checking', ids: ['f'] })
  expect(live.checking.has('f')).toBe(true)
  receive({ type: 'file', file: file({ id: 'f', package_id: 'p', online: true }) })
  expect(live.checking.has('f')).toBe(false)
})

test('intakes: new ones for review are announced, problems are kept', () => {
  const live = useLive()
  const intake = (id: string, staged: boolean) => ({ id, staged }) as Schemas['IntakeView']
  snapshot({ intakes: [intake('running', true)] })
  receive({ type: 'intake', intake: intake('running', true) })
  receive({ type: 'intake', intake: intake('auto', false) })
  expect(live.newStagedIntake, 'known already, or not for review').toBeNull()
  receive({ type: 'intake', intake: intake('mine', true) })
  expect(live.newStagedIntake).toBe('mine')

  receive({ type: 'intake_done', id: 'running', rejected: [], error: null })
  receive({ type: 'intake_done', id: 'mine', rejected: [], error: 'bad container' })
  expect([...live.intakes.keys()]).toEqual(['auto'])
  expect(live.intakeNotices).toEqual([{ id: 'mine', rejected: [], error: 'bad container' }])
})

test('pausing the queue clears speed and progress', () => {
  const live = useLive()
  snapshot()
  progress('f')
  receive({ type: 'queue_paused', paused: true })
  expect([live.paused, live.totalSpeed, live.progress.size]).toEqual([true, 0, 0])
})

test('verifying only once every running file is', () => {
  const live = useLive()
  const files = [file({ id: 'a', status: 'downloading' }), file({ id: 'b', status: 'done' })]
  expect(live.verifying(files)).toBe(false)
  progress('a', { verifying: true })
  expect(live.verifying(files)).toBe(true)
  expect(live.verifying([...files, file({ id: 'c', status: 'downloading' })])).toBe(false)
  expect(live.verifying([])).toBe(false)
})

test('reconnects with growing pauses, until told to disconnect', () => {
  const live = useLive()
  expect(socket().url).toBe('wss://nas:8080/api/v1/ws')
  for (const pause of [500, 1000, 2000, 4000, 8000, 10_000, 10_000]) {
    const before = FakeSocket.all.length
    socket().onclose!()
    expect(live.connected).toBe(false)
    vi.advanceTimersByTime(pause - 1)
    expect(FakeSocket.all.length).toBe(before)
    vi.advanceTimersByTime(1)
    expect(FakeSocket.all.length).toBe(before + 1)
  }
  socket().onopen!()
  expect(live.connected).toBe(true)
  const before = FakeSocket.all.length
  live.disconnect()
  vi.advanceTimersByTime(60_000)
  expect(FakeSocket.all.length).toBe(before)
})
