import { tree, ui, type Package } from '../support/holsdir'
import { account, expect, gb, links, password, test, trafficLeft, useRealAccount } from './support'

const done = (p: Package) => p.files.reduce((n, f) => n + f.bytes_done, 0)
const MB = 1e6

test('paused, resumed and killed halfway: goes on where it was, and is whole', async ({ page, server }) => {
  const { button, row, tab } = ui(page)
  const id = await useRealAccount(server)
  const before = await trafficLeft(server, id)
  // Slow enough to be interrupted.
  await server.settings({ speed_limit_kib: 20 * 1024 })
  const name = 'Interrupted'
  await server.api('POST', '/packages', { urls: links, name, password, autostart: true })
  let p = await server.until(name, 'some of it', (p) => done(p) > 150 * MB, 120_000)
  await tab('unfinished')

  await button(`Pause ${name}`).click()
  await expect(row(name)).toContainText('Paused')
  p = await server.until(name, 'paused', (p) => p.files.every((f) => f.status !== 'downloading'))
  const paused = done(p)
  expect(paused, 'kept').toBeGreaterThan(140 * MB)
  await button(`Start ${name}`).click()
  let from = Date.now()
  p = await server.until(name, 'going on', (p) => done(p) > paused + 20 * MB, 60_000)
  // From the start again, this would take until all of it was loaded a second time.
  console.log(`paused at ${gb(paused)}, 20 MB more ${Date.now() - from} ms after resuming`)
  expect(Date.now() - from).toBeLessThan(8_000)

  p = await server.until(name, 'more of it', (p) => done(p) > paused + 150 * MB, 120_000)
  const killedAt = done(p)
  await server.restart('SIGKILL')
  // Progress is saved every 3 seconds, at up to 20 MiB/s.
  p = await server.until(name, 'going on', (p) => p.files.some((f) => f.status === 'downloading') && done(p) > 0, 60_000)
  console.log(`killed at ${gb(killedAt)}, went on from ${gb(done(p))}`)
  expect(done(p)).toBeGreaterThan(killedAt - 120 * MB)

  // Applies to what is running.
  await server.settings({ speed_limit_kib: 0 })
  from = Date.now()
  const left = p.files.reduce((n, f) => n + f.size!, 0) - done(p)
  p = await server.until(name, 'downloaded', (p) => p.files.every((f) => f.status === 'done'), 300_000)
  console.log(`the other ${gb(left)} without a limit in ${(Date.now() - from) / 1000} s`)
  // Unpacking checks every byte.
  p = await server.finished(name, 300_000)
  expect(p.archives.map((a) => [a.status, a.error])).toEqual([['done', null]])
  expect(p.files.map((f) => f.retries)).toEqual(links.map(() => 0))
  expect(tree(server.downloads)).toEqual([expect.stringMatching(/^Interrupted\/.*\.(mkv|mp4)$/)])
  const cost = before - (await trafficLeft(server, id))
  console.log(`traffic used: ${gb(cost)}`)
  expect(cost).toBeLessThan(p.files.reduce((n, f) => n + f.size!, 0) * 1.1)
})

test('a dead link and an account that does not exist are named as such', async ({ server }) => {
  const { id } = await server.api<{ id: string }>('POST', '/accounts', { service: 'ddownload', login: 'holsdir-no-such-user', secret: 'not-a-password' })
  await expect.poll(async () => (await account(server, id)).status, { timeout: 60_000 }).toBe('invalid')
  await server.api('POST', '/packages', { urls: ['https://ddownload.com/zzzzzzzzzzzz'], name: 'Dead' })
  await server.until('Dead', 'checked', (p) => p.files[0]!.online === false, 60_000)
})
