// holsdir stopped or killed in the middle of something, and started again.
import { existsSync, readFileSync } from 'node:fs'
import { MB, bytes, packOne, video } from '../support/archives'
import { offer, useAccount } from '../support/hosters'
import { expect, test, tree, ui } from '../support/holsdir'

for (const [how, signal] of [
  ['stopped', 'SIGTERM'],
  ['killed', 'SIGKILL'],
] as const) {
  test(`${how} while downloading: goes on where it was`, async ({ page, server }) => {
    const { tab, row } = ui(page)
    await useAccount(server, 'ddownload')
    const content = bytes(12 * MB)
    const o = await offer(server, 'big.bin', content, { on: 'ddownload', hold: true })
    await server.add('Big', [o])
    await tab('unfinished')
    await expect(row('Big')).toContainText(/4\d%/)
    // Progress is saved every few seconds.
    if (signal === 'SIGKILL') await server.until('Big', 'saved', (p) => p.files[0]!.bytes_done > MB)
    await page.waitForTimeout(signal === 'SIGKILL' ? 4000 : 0)
    await server.stop(signal)
    const before = (await o.stats()).ranges.length
    await o.set({ hold: false })
    await server.start()
    await server.finished('Big')
    expect(readFileSync(`${server.downloads}/Big/big.bin`).equals(content)).toBe(true)
    expect(tree(server.downloads)).toEqual(['Big/big.bin'])
    const { ranges } = await o.stats()
    expect(ranges[before]![0], 'not from the start').toBeGreaterThan(MB)
    // The open page came back by itself.
    await expect(row('Big')).toHaveCount(0)
    await expect(page.getByText('Nothing left to download.')).toBeVisible()
  })
}

test('killed while extracting: unpacks from scratch', async ({ server }) => {
  const content = bytes(150 * MB)
  const o = await offer(server, 'a.7z', packOne('a.7z', { 'data.bin': content, 'nosferatu.txt': 'x' }, { password: 'pw' }))
  await server.add('Killed', [o], { password: 'pw' })
  while (!existsSync(`${server.downloads}/Killed/data.bin`)) await new Promise((r) => setTimeout(r, 5))
  await server.stop('SIGKILL')
  expect(server.log, 'in the middle of it').not.toContain('extracted a.7z')
  expect(tree(server.downloads)).toContain('Killed/data.bin')
  await server.start()
  await server.finished('Killed')
  expect(tree(server.downloads)).toEqual(['Killed/data.bin', 'Killed/nosferatu.txt'])
  expect(readFileSync(`${server.downloads}/Killed/data.bin`).equals(content)).toBe(true)
})

test('killed while copying into the library: one whole video, no half one', async ({ server }) => {
  // Downloads and media are separate volumes here, as on most setups, so moving means copying.
  await server.settings({ organize: true, movie_template: '{title} ({year})' })
  const name = 'Nosferatu.1922.720p.BluRay.x264-GRP'
  const content = Buffer.concat([video(), bytes(200 * MB)])
  await server.add(name, [await offer(server, `${name}.mkv`, content)])
  while (!tree(server.media).length) await new Promise((r) => setTimeout(r, 2))
  await server.stop('SIGKILL')
  expect(tree(server.downloads), 'in the middle of it').toEqual([`${name}/${name}.mkv`])
  expect(tree(server.media).filter((f) => f.endsWith('.mkv')), 'nothing that looks done').toEqual([])
  await server.start()
  await server.organized(name)
  expect(tree(server.media)).toEqual(['Movies/Nosferatu (1922).mkv'])
  expect(readFileSync(`${server.media}/Movies/Nosferatu (1922).mkv`).equals(content)).toBe(true)
  expect(tree(server.downloads)).toEqual([])
})

test('killed at any moment: every package ends up complete, once', async ({ server }) => {
  test.setTimeout(120_000)
  await server.settings({ organize: true, movie_template: '{title} ({year})', extract_max_depth: 2 })
  const names = Array.from({ length: 6 }, (_, i) => `Movie.Number.${'ABCDEF'[i]}.1950.720p.WEB.h264-GRP`)
  for (const name of names) await server.add(name, [await offer(server, 'x.7z', packOne('x.7z', { [`${name}.mkv`]: Buffer.concat([video(), bytes(3 * MB)]) }))])
  for (let i = 0; i < 6; i++) {
    await new Promise((r) => setTimeout(r, 300 + i * 370))
    await server.restart('SIGKILL')
  }
  for (const name of names) await server.organized(name, 60_000)
  expect(tree(server.media)).toEqual([...'ABCDEF'].map((x) => `Movies/Movie Number ${x} (1950).mkv`))
  expect(tree(server.downloads)).toEqual([])
})

test('staged, paused and finished packages, settings and the login survive', async ({ page, server }) => {
  const { row, tab, button } = ui(page)
  const o = () => offer(server, 'x.bin', bytes(1000))
  await server.settings({ max_parallel_downloads: 7 })
  await server.api('POST', '/packages', { urls: [(await o()).url], name: 'Staged' })
  await server.add('Finished', [await o()])
  await server.finished('Finished')
  const running = await offer(server, 'big.bin', bytes(8 * MB), { hold: true })
  await server.add('Running', [running])
  await page.goto('/downloads')
  await button('Pause all downloads').click()
  await expect(button('Resume all downloads')).toBeVisible()
  await server.add('Queued', [await o()])

  await running.set({ hold: false })
  await server.restart()
  await page.goto('/add')
  await expect(row('Staged')).toContainText('1/1 online')
  await tab('all')
  await expect(row('Finished')).toContainText('Finished')
  await expect(row('Queued')).toContainText('Queued')
  await button('Resume all downloads').click()
  await server.finished('Queued')
  await server.finished('Running')
  expect((await server.api<{ max_parallel_downloads: number }>('GET', '/settings')).max_parallel_downloads).toBe(7)
})
