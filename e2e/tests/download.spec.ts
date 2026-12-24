// Transfers that go wrong, and what the user can do to them while they run.
import { chmodSync, existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from 'node:fs'
import { MB, bytes, crc32 } from '../support/archives'
import { offer, useAccount, type Trouble } from '../support/hosters'
import { expect, test, tree, ui, type Server } from '../support/holsdir'

const file = (server: Server, path: string) => readFileSync(`${server.downloads}/${path}`)

test('a big file comes over several connections, in one piece', async ({ server }) => {
  const content = bytes(20 * MB)
  const o = await offer(server, 'big.bin', content)
  await server.add('Big', [o])
  await server.finished('Big')
  expect(file(server, 'Big/big.bin').equals(content)).toBe(true)
  expect((await o.stats()).maxConns).toBe(4)
})

test('a dropped connection goes on where it was', async ({ server }) => {
  await useAccount(server, 'ddownload')
  const content = bytes(12 * MB)
  const o = await offer(server, 'drop.bin', content, { on: 'ddownload', drops: 1 })
  await server.add('Drop', [o])
  await server.finished('Drop')
  expect(file(server, 'Drop/drop.bin').equals(content)).toBe(true)
  const { ranges } = await o.stats()
  expect(ranges).toHaveLength(2)
  expect(ranges[1]![0], 'not from the start').toBeGreaterThan(MB)
})

test('a server without ranges sends the file in one go', async ({ server }) => {
  const content = bytes(12 * MB)
  const o = await offer(server, 'plain.bin', content, { norange: true })
  await server.add('Plain', [o])
  await server.finished('Plain')
  expect(file(server, 'Plain/plain.bin').equals(content)).toBe(true)
  expect((await o.stats()).maxConns).toBe(1)
})

// Errors that go away: shown with their reason, and a retry by hand doesn't wait for the next one.
const passing: [string, Trouble, RegExp][] = [
  ['a busy server', { errors: -1, status: 503 }, /503/],
  ['a web page instead of the file', { instead: 'page' }, /web page/i],
  ['an empty file', { instead: 'empty' }, /empty/],
  ['no download link', { linkErrors: -1 }, /out of order/],
]
for (const [what, trouble, reason] of passing) {
  test(`${what}: waits, says why, and is fetched on retry`, async ({ page, server }) => {
    const { tab, row, button } = ui(page)
      const content = bytes(5000)
    const o = await offer(server, 'file.rar', content, trouble)
    await server.add('Trouble', [o], { extract: false })
    await tab('unfinished')
    // A download is tried a few times by itself first, for up to half a minute.
    await expect(row('Trouble')).toContainText(reason, { timeout: 45_000 })
    expect(tree(server.downloads).filter((f) => !f.endsWith('.part')), 'nothing that looks done').toEqual([])
    await o.set({ errors: 0, instead: null, linkErrors: 0 })
    await button('Retry 1 waiting').click()
    await server.finished('Trouble', 5000)
    expect(file(server, 'Trouble/file.rar').equals(content)).toBe(true)
  })
}

test('a short outage is retried without anyone', async ({ server }) => {
  await server.add('Short', [await offer(server, 'short.bin', bytes(5000), { linkErrors: 1 })])
  await server.finished('Short')
  expect((await server.messages()).join('\n')).toContain('retry 1/5')
})

test('a refused download fails at once', async ({ page, server }) => {
  const { tab, row, button } = ui(page)
  const o = await offer(server, 'refused.bin', bytes(5000), { errors: -1, status: 403 })
  await server.add('Refused', [o])
  await tab('attention')
  await expect(row('Refused')).toContainText('HTTP 403')
  expect((await o.stats()).downloads).toBe(1)
  await o.set({ errors: 0 })
  await button('Retry 1 failed').click()
  await server.finished('Refused')
})

test('a file gone since the check: finish without it', async ({ page, server }) => {
  const { tab, row, button } = ui(page)
  const [here, gone] = [await offer(server, 'here.bin', bytes(5000)), await offer(server, 'gone.bin', bytes(5000))]
  await server.api('POST', '/packages', { urls: [here.url, gone.url], name: 'Half' })
  await server.until('Half', 'checked', (p) => p.files.every((f) => f.online))
  await gone.set({ offline: true })
  await page.goto('/add')
  await button('Start Half').click()
  await tab('attention')
  await expect(row('Half')).toContainText('1/2 offline')
  await button('Finish without 1 missing').click()
  await button('Finish without 1 missing? Click to confirm').click()
  await server.finished('Half')
  await tab('finished')
  await expect(row('Half')).toContainText('Finished, 1 missing')
  expect(tree(server.downloads)).toEqual(['Half/here.bin'])
})

test.describe('without an account', () => {
  test.use({ premium: false })
  test('a file gone since the check: another link for it', async ({ page, server }) => {
    const { tab, row, button } = ui(page)
    const [here, gone] = [await offer(server, 'here.bin', bytes(5000)), await offer(server, 'gone.bin', bytes(5000), { offline: true })]
    const content = bytes(5000)
    const mirror = await offer(server, 'gone.bin', content)
    await server.add('Fixed', [here, gone])
    await tab('attention')
    await button('Replace 1 offline').click()
    await page.getByPlaceholder('Paste a link to the same file').fill(mirror.url)
    await button('Replace').click()
    await expect(row('Fixed')).toHaveCount(0)
    await server.finished('Fixed')
    expect(tree(server.downloads)).toEqual(['Fixed/gone.bin', 'Fixed/here.bin'])
    expect(file(server, 'Fixed/gone.bin').equals(content)).toBe(true)
  })
})

test('a link the hoster says nothing about is tried anyway', async ({ page, server }) => {
  const { addLinks, row, button } = ui(page)
  const o = await offer(server, 'unknown.bin', bytes(5000), { uncheckable: true })
  await addLinks(o.url, { name: 'Unknown' })
  await expect(row('Unknown')).toContainText('1 not checked')
  await button('Start Unknown').click()
  await server.finished('Unknown')
})

test('pause and resume keep what is there', async ({ page, server }) => {
  const { tab, row, button } = ui(page)
  await useAccount(server, 'ddownload')
  const content = bytes(12 * MB)
  const o = await offer(server, 'pause.bin', content, { on: 'ddownload', hold: true })
  await server.add('Pause', [o])
  await tab('unfinished')
  // Half of it arrives, then the server stops sending.
  await expect(row('Pause')).toContainText(/4\d%/)
  await button('Pause Pause').click()
  await expect(row('Pause')).toContainText('Paused')
  await o.set({ hold: false })
  await button('Start Pause').click()
  await server.finished('Pause')
  expect(file(server, 'Pause/pause.bin').equals(content)).toBe(true)
  const { ranges } = await o.stats()
  expect(ranges.at(-1)![0], 'not from the start').toBeGreaterThan(4 * MB)
})

test('pausing everything holds back new packages too', async ({ page, server }) => {
  const { tab, row, button } = ui(page)
  const [a, b] = [await offer(server, 'a.bin', bytes(8 * MB), { hold: true }), await offer(server, 'b.bin', bytes(5000))]
  await server.add('First', [a])
  await tab('unfinished')
  await expect(row('First')).toContainText('Downloading')
  await button('Pause all downloads').click()
  await expect(button('Resume all downloads')).toBeVisible()
  await server.add('Second', [b])
  await expect(row('Second')).toContainText('Queued')
  await page.reload()
  await expect(button('Resume all downloads')).toBeVisible()
  expect((await b.stats()).downloads).toBe(0)
  await a.set({ hold: false })
  await button('Resume all downloads').click()
  await server.finished('First')
  await server.finished('Second')
})

test('the queue is downloaded in the order shown', async ({ page, server }) => {
  const { tab, button, row } = ui(page)
  await server.settings({ max_parallel_downloads: 1 })
  const first = await offer(server, 'first.bin', bytes(8 * MB), { hold: true })
  await server.add('First', [first])
  await server.until('First', 'running', (p) => p.files[0]!.status === 'downloading')
  for (const name of ['Second', 'Third']) await server.add(name, [await offer(server, `${name}.bin`, bytes(5000))])
  await tab('unfinished')
  await row('Third').hover()
  await button('Move Third up').click()
  await expect(page.locator('button[aria-label^="Expand"]')).toHaveCount(3)
  await expect.poll(() => page.locator('button[aria-label^="Expand"]').evaluateAll((all) => all.map((b) => b.getAttribute('aria-label')))).toEqual(['Expand First', 'Expand Third', 'Expand Second'])
  await first.set({ hold: false })
  await server.finished('Second')
  const done = (await server.messages()).reverse().filter((m) => m.startsWith('downloaded '))
  expect(done.map((m) => m.split(/[ :]/)[1])).toEqual(['first.bin', 'Third.bin', 'Second.bin'])
})

test('removing a running package asks first and deletes its parts', async ({ page, server }) => {
  const { tab, row } = ui(page)
  await server.add('Away', [await offer(server, 'away.bin', bytes(8 * MB), { hold: true })])
  await tab('unfinished')
  await expect(row('Away')).toContainText('Downloading')
  await expect.poll(() => tree(server.downloads)).toEqual(['Away/away.bin.part'])
  const remove = row('Away').getByTitle('Remove (deletes partial files)')
  await remove.click()
  await expect(row('Away')).toBeVisible()
  await remove.click()
  await expect(row('Away')).toHaveCount(0)
  await expect.poll(() => existsSync(`${server.downloads}/Away`)).toBe(false)
  expect(await server.packages()).toEqual([])
})

test('a finished package leaves the list without its files, or with them', async ({ page, server }) => {
  const { tab, row, menu } = ui(page)
  for (const name of ['Keep', 'Delete']) await server.add(name, [await offer(server, 'x.bin', bytes(5000))])
  await server.finished('Keep')
  await server.finished('Delete')
  await tab('finished')
  await row('Keep').getByTitle('Remove from list (keeps files)').click()
  await expect(row('Keep')).toHaveCount(0)
  await menu('Delete', 'Remove and delete files', true)
  await expect(row('Delete')).toHaveCount(0)
  await expect.poll(() => tree(server.downloads)).toEqual(['Keep/x.bin'])
})

test('several packages removed at once', async ({ page, server }) => {
  const { tab, button } = ui(page)
  for (const name of ['One', 'Two', 'Three']) {
    await server.add(name, [await offer(server, 'x.bin', bytes(1000))])
    await server.finished(name)
  }
  await tab('finished')
  await page.getByLabel('Select One').check()
  await page.getByLabel('Select Three').check()
  await button('Remove 2').click()
  await expect.poll(async () => (await server.packages()).map((p) => p.name)).toEqual(['Two'])
})

test('redownload starts over, reset waits', async ({ page, server }) => {
  const { tab, menu, row } = ui(page)
  const o = await offer(server, 'again.bin', bytes(5000))
  await server.add('Again', [o])
  await server.finished('Again')
  const content = bytes(6000)
  o.replace(content)
  await tab('finished')
  await menu('Again', 'Redownload', true)
  await expect.poll(async () => (await o.stats()).downloads).toBe(2)
  await server.finished('Again')
  expect(file(server, 'Again/again.bin').equals(content)).toBe(true)
  const before = (await o.stats()).downloads

  await tab('all')
  await menu('Again', 'Reset', true)
  await expect(row('Again')).toContainText('Paused')
  expect(tree(server.downloads)).toEqual([])
  expect((await o.stats()).downloads).toBe(before)
})

test('a single link is paused and removed', async ({ page, server }) => {
  const { tab, row, expand, button } = ui(page)
  const [a, b, c] = [await offer(server, 'a.bin', bytes(8 * MB), { hold: true }), await offer(server, 'b.bin', bytes(8 * MB), { hold: true }), await offer(server, 'c.bin', bytes(1000))]
  await server.add('Links', [a!, b!, c!])
  await server.until('Links', 'c done', (p) => p.files.some((f) => f.name === 'c.bin' && f.status === 'done'))
  await tab('unfinished')
  await expand('Links')
  const link = (name: string) => row('Links').getByRole('listitem').filter({ hasText: name })
  await link('a.bin').hover()
  await button('Pause link: a.bin').click()
  await expect(link('a.bin')).toContainText('paused')
  await link('b.bin').hover()
  await button('Remove link: b.bin').click()
  await button('Remove link: b.bin').click()
  await expect(link('b.bin')).toHaveCount(0)
  await a.set({ hold: false })
  await link('a.bin').hover()
  await button('Start link: a.bin').click()
  await server.finished('Links')
  expect(tree(server.downloads)).toEqual(['Links/a.bin', 'Links/c.bin'])
})

test('a folder that can’t be written is waited for', async ({ page, server }) => {
  const { tab, row, button } = ui(page)
  mkdirSync(server.downloads, { recursive: true })
  chmodSync(server.downloads, 0o555)
  await server.add('Locked', [await offer(server, 'locked.bin', bytes(5000))])
  await tab('unfinished')
  await expect(row('Locked')).toContainText("can't write to")
  chmodSync(server.downloads, 0o755)
  await button('Retry 1 waiting').click()
  await server.finished('Locked')
})

test('folders of the user are left alone', async ({ server }) => {
  mkdirSync(`${server.downloads}/Mine`, { recursive: true })
  writeFileSync(`${server.downloads}/Mine/x.bin`, 'mine')
  await server.add('Mine', [await offer(server, 'x.bin', bytes(5000))])
  const p = await server.finished('Mine')
  expect(p.dir_name).toBe('Mine (2)')
  await server.api('DELETE', `/packages/${p.id}?delete_files=true`)
  await expect.poll(() => readdirSync(server.downloads)).toEqual(['Mine'])
  expect(file(server, 'Mine/x.bin').toString()).toBe('mine')
})

test('a file that doesn’t match its checksum is fetched again', async ({ server }) => {
  const good = bytes(50_000)
  const bad = Buffer.from(good)
  bad[1234]! ^= 1
  const o = await offer(server, 'data.bin', bad)
  const sfv = await offer(server, 'data.sfv', Buffer.from(`; made by hand\ndata.bin ${crc32(good)}\n`))
  // Several, since both files may arrive in the same moment: neither order lets a bad one through.
  await server.settings({ max_parallel_downloads: 16 })
  const names = Array.from({ length: 8 }, (_, i) => `Race ${i}`)
  await Promise.all(names.map((name) => server.add(name, [sfv, o])))
  for (const name of names) await server.until(name, 'mismatch found', (p) => p.files.some((f) => /CRC mismatch/.test(f.error ?? '')) || p.files.some((f) => f.retries > 0))
  for (const { id } of await server.packages()) await server.api('DELETE', `/packages/${id}?delete_files=true`)

  await server.add('Checked', [sfv, o])
  await server.until('Checked', 'mismatch found', (p) => p.files.some((f) => /CRC mismatch/.test(f.error ?? '')))
  expect(tree(server.downloads)).not.toContain('Checked/data.bin')
  o.replace(good)
  await server.finished('Checked')
  expect(file(server, 'Checked/data.bin').equals(good)).toBe(true)
})

test('names with accents, spaces and 200 characters', async ({ server }) => {
  const names = ['Größe & Übung (Ä) – 日本.bin', `${'long '.repeat(60)}.bin`]
  await server.add('Näme mit: Sonder/zeichen?', await Promise.all(names.map((n) => offer(server, n, bytes(1000)))))
  await server.finished('Näme mit: Sonder/zeichen?')
  const files = tree(server.downloads)
  expect(files).toHaveLength(2)
  expect(files).toContain(`Näme mit_ Sonder_zeichen_/${names[0]}`)
})
