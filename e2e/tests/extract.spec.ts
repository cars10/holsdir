// Archives: every format, passwords, broken and hostile ones, and what is left afterwards.
import { readFileSync } from 'node:fs'
import { gzipSync } from 'node:zlib'
import { MB, bomb, bytes, pack, packOne, rar, tar } from '../support/archives'
import { offer, type Trouble } from '../support/hosters'
import { expect, test, tree, ui, type Server } from '../support/holsdir'

const offerAll = (server: Server, files: Record<string, Buffer>, trouble: Trouble = {}) => Promise.all(Object.entries(files).map(([name, data]) => offer(server, name, data, trouble)))
const volumes = (dir: string, ...names: string[]) => Object.fromEntries(names.map((n) => [n, rar(`${dir}/${n}`)]))
const file = (server: Server, path: string) => readFileSync(`${server.downloads}/${path}`)

const inside = bytes(300_000)
const packed = { 'data.bin': inside, 'sub/Größe 日本.txt': 'hello' }
const unpacked = ['X/data.bin', 'X/sub/Größe 日本.txt']
const movie = ['X/movie.mkv', 'X/notes.txt']
const formats: [string, () => Record<string, Buffer>, string[]][] = [
  ['zip', () => pack('a.zip', packed), unpacked],
  ['zip volumes', () => pack('a.zip', packed, { volumes: '100k' }), unpacked],
  ['7z', () => pack('a.7z', packed), unpacked],
  ['7z volumes', () => pack('a.7z', packed, { volumes: '100k' }), unpacked],
  ['tar.gz', () => ({ 'a.tar.gz': gzipSync(tar('inside.txt', 'hello')) }), ['X/inside.txt']],
  ['RAR 5 volumes', () => volumes('rar5', 'comp.part1.rar', 'comp.part2.rar', 'comp.part3.rar'), movie],
  ['RAR 4 volumes', () => volumes('rar4', 'comp.part1.rar', 'comp.part2.rar', 'comp.part3.rar'), movie],
  ['RAR 4, old names', () => volumes('rar4', 'old.rar', 'old.r00', 'old.r01', 'old.r02'), movie],
]
for (const [format, make, expected] of formats) {
  test(`${format} is unpacked, the archive deleted`, async ({ server }) => {
    await server.add('X', await offerAll(server, make()))
    const p = await server.finished('X', 45_000)
    expect(new Set(p.archives.map((a) => a.status))).toEqual(new Set(['done']))
    expect(tree(server.downloads)).toEqual(expected)
    if (expected === unpacked) expect(file(server, 'X/data.bin').equals(inside)).toBe(true)
  })
}

test('passwords: from the package, from the list, for hidden file names too', async ({ server }) => {
  await server.api('PUT', '/passwords', ['wrong one', 'other', 'secret'])
  await server.add('List', await offerAll(server, volumes('rar5', 'hp.part1.rar', 'hp.part2.rar', 'hp.part3.rar', 'hp.part4.rar')))
  await server.add('Own', await offerAll(server, pack('own.7z', packed, { password: 'päss wörd"$x' })), { password: 'päss wörd"$x' })
  await server.add('Zip', await offerAll(server, pack('zip.zip', packed, { password: 'secret' })))
  for (const name of ['List', 'Own', 'Zip']) await server.finished(name, 45_000)
  expect(file(server, 'Own/data.bin').equals(inside)).toBe(true)
  expect(file(server, 'Zip/data.bin').equals(inside)).toBe(true)
  const log = (await server.messages()).join('\n')
  for (const secret of ['päss wörd', 'secret']) expect(log).not.toContain(secret)
})

test('an unknown password is asked for, and remembered', async ({ page, server }) => {
  const { tab, row, button } = ui(page)
  const archive = () => pack('a.7z', { 'data.bin': inside }, { password: 'only-i-know' })
  await server.add('Asks', await offerAll(server, archive()))
  await tab('attention')
  await expect(row('Asks')).toContainText('Needs password', { timeout: 30_000 })
  await expect(page.getByText('None of the saved passwords works.')).toBeVisible()
  const enter = async (password: string) => {
    await page.getByLabel('Archive password for Asks').fill(password)
    await button('Extract').click()
  }
  await enter('wrong again')
  await expect(page.getByLabel('Archive password for Asks')).toHaveValue('')
  await server.until('Asks', 'asks again', (p) => p.archives[0]!.status === 'needs_password')
  await expect(row('Asks')).toContainText('Needs password')
  await enter('only-i-know')
  await server.finished('Asks')
  expect(tree(server.downloads)).toEqual(['Asks/data.bin'])

  await server.add('Knows', await offerAll(server, archive()))
  await server.finished('Knows')
})

test('a missing volume holds the package back until it is there', async ({ page, server }) => {
  const { tab, row, button } = ui(page)
  const parts = pack('a.7z', packed, { volumes: '100k' })
  const offers = await offerAll(server, parts)
  await offers[1]!.set({ offline: true })
  await server.add('Gap', offers)
  await tab('attention')
  await expect(row('Gap')).toContainText('1/3 offline')
  expect((await server.package('Gap')).finished_at).toBeNull()
  await offers[1]!.set({ offline: false })
  await button('Check again').click()
  await server.finished('Gap')
  expect(file(server, 'Gap/data.bin').equals(inside)).toBe(true)
})

test('a volume nobody linked fails the extraction; finishing without it keeps the rest', async ({ page, server }) => {
  const { tab, row, button } = ui(page)
  await server.add('Short', await offerAll(server, volumes('rar5', 'store.part1.rar', 'store.part2.rar', 'store.part4.rar')))
  await tab('attention')
  await expect(row('Short')).toContainText('Extraction failed', { timeout: 45_000 })
  await expect(page.getByText(/part of the archive is missing/)).toBeVisible()
  await button('Finish without extracting').click()
  await server.finished('Short')
  expect(tree(server.downloads)).toEqual(['Short/store.part1.rar', 'Short/store.part2.rar', 'Short/store.part4.rar'])
})

test('a damaged archive fails, and works after downloading it again', async ({ page, server }) => {
  const { tab, row, expand, button } = ui(page)
  const good = packOne('a.zip', { 'data.bin': inside })
  const bad = Buffer.from(good)
  bad.fill(0, 1000, 2000)
  const o = await offer(server, 'a.zip', bad)
  await server.add('Damaged', [o])
  await tab('attention')
  await expect(row('Damaged')).toContainText('Extraction failed', { timeout: 30_000 })
  await expect(page.getByText(/the archive is damaged/)).toBeVisible()
  expect(tree(server.downloads), 'no half unpacked file').toEqual(['Damaged/a.zip'])

  // Still broken.
  await button('Retry extraction').click()
  await server.until('Damaged', 'failed again', (p) => p.archives[0]!.status === 'failed')

  o.replace(good)
  await expand('Damaged')
  const link = row('Damaged').getByRole('listitem').filter({ hasText: 'a.zip' }).last()
  await link.hover()
  await button('Redownload link: a.zip').click()
  await button('Redownload link: a.zip').click()
  await server.finished('Damaged')
  expect(file(server, 'Damaged/data.bin').equals(inside)).toBe(true)
})

test('a volume damaged on the way is downloaded again', async ({ server }) => {
  const parts = volumes('rar5', 'store.part1.rar', 'store.part2.rar', 'store.part3.rar', 'store.part4.rar')
  const good = parts['store.part2.rar']!
  const bad = Buffer.from(good)
  bad[Math.floor(bad.length / 2)]! ^= 0xff
  const offers = await offerAll(server, { ...parts, 'store.part2.rar': bad })
  await server.add('Volume', offers)
  await server.until('Volume', 'found', (p) => p.files.some((f) => f.name === 'store.part2.rar' && f.status === 'waiting'))
  offers[1]!.replace(good)
  await server.finished('Volume', 45_000)
  expect(tree(server.downloads)).toEqual(['Volume/movie.mkv', 'Volume/notes.txt'])
})

test('archives in archives, as deep as set', async ({ server }) => {
  const make = () => {
    const third = packOne('third.zip', { '3.txt': '3' })
    const second = packOne('second.7z', { '2.txt': '2', 'third.zip': third })
    return pack('first.zip', { '1.txt': '1', 'deeper/second.7z': second })
  }
  await server.add('All', await offerAll(server, make()))
  await server.finished('All')
  expect(tree(`${server.downloads}/All`)).toEqual(['1.txt', '2.txt', '3.txt'])

  await server.settings({ extract_max_depth: 0 })
  await server.add('Outer', await offerAll(server, make()))
  await server.finished('Outer')
  expect(tree(`${server.downloads}/Outer`)).toEqual(['1.txt', 'deeper/second.7z'])
})

for (const path of ['../../escaped.txt', '/holsdir/downloads/escaped.txt']) {
  test(`an archive that wants to write to ${path} is refused`, async ({ page, server }) => {
    const { tab, row } = ui(page)
    await server.add('Evil', [await offer(server, 'evil.tar', tar(path, 'gotcha'))])
    await tab('attention')
    await expect(row('Evil')).toContainText('Extraction failed', { timeout: 30_000 })
    await expect(page.getByText(/refusing archive with unsafe path/)).toBeVisible()
    expect(tree(server.downloads)).toEqual(['Evil/evil.tar'])
    expect(tree('/holsdir/downloads').filter((f) => f.endsWith('escaped.txt'))).toEqual([])
  })
}

test('an archive bomb is stopped', async ({ page, server }) => {
  const { tab, row } = ui(page)
  await server.add('Bomb', [await offer(server, 'bomb.zip', bomb(5))])
  await tab('attention')
  await expect(row('Bomb')).toContainText('Extraction failed', { timeout: 30_000 })
  await expect(page.getByText(/archive bomb/)).toBeVisible()
  expect(tree(server.downloads)).toEqual(['Bomb/bomb.zip'])
})

test('afterwards the archives are deleted, kept or in the trash', async ({ server }) => {
  const expected = {
    delete: ['data.bin', 'sub/Größe 日本.txt'],
    keep: ['a.zip.001', 'a.zip.002', 'a.zip.003', 'data.bin', 'sub/Größe 日本.txt'],
    trash: ['data.bin', 'sub/Größe 日本.txt'],
  }
  for (const [cleanup, files] of Object.entries(expected)) {
    await server.settings({ extract_cleanup: cleanup })
    await server.add(cleanup, await offerAll(server, pack('a.zip', packed, { volumes: '100k' })))
    await server.finished(cleanup)
    expect(tree(`${server.downloads}/${cleanup}`), cleanup).toEqual(files)
  }
  expect(tree(`${server.downloads}/.trash`).filter((f) => /a\.zip\.00\d$/.test(f))).toHaveLength(3)
})

test('unpacked into a folder of its own', async ({ page, server }) => {
  const { button } = ui(page)
  await page.goto('/settings/extraction')
  await page.locator('#extract-dir').fill(`${server.media}/unpacked`)
  await button('Save').click()
  await expect(page.getByText('Saved', { exact: true })).toBeVisible()
  await server.add('Apart', await offerAll(server, pack('a.7z', packed)))
  const p = await server.finished('Apart')
  expect(tree(`${server.media}/unpacked`)).toEqual(['Apart/data.bin', 'Apart/sub/Größe 日本.txt'])
  expect(p.extract_path).toBe(`${server.media}/unpacked/Apart`)
  // Gone with the package.
  await server.api('DELETE', `/packages/${p.id}?delete_files=true`)
  await expect.poll(() => tree(`${server.media}/unpacked`)).toEqual([])
})

test('two archives with the same file inside keep both', async ({ server }) => {
  await server.settings({ max_parallel_extractions: 1 })
  await server.add('Same', [await offer(server, 'one.zip', packOne('one.zip', { 'readme.txt': 'one' })), await offer(server, 'two.zip', packOne('two.zip', { 'readme.txt': 'two' }))])
  await server.finished('Same')
  const files = tree(`${server.downloads}/Same`)
  expect(files.map((f) => file(server, `Same/${f}`).toString()).sort()).toEqual(['one', 'two'])
})

test('a file that only looks like an archive', async ({ page, server }) => {
  const { tab, row } = ui(page)
  await server.add('Fake', [await offer(server, 'fake.7z', bytes(5000))])
  await tab('attention')
  await expect(row('Fake')).toContainText('Extraction failed', { timeout: 30_000 })
  expect(tree(server.downloads)).toEqual(['Fake/fake.7z'])
})

test('redownload after extracting leaves nothing of the first time', async ({ server }) => {
  const o = await offer(server, 'a.zip', packOne('a.zip', { 'old.txt': 'old', 'big.bin': bytes(2 * MB) }))
  await server.add('Twice', [o])
  const p = await server.finished('Twice')
  o.replace(packOne('a.zip', { 'new.txt': 'new' }))
  await server.api('POST', `/packages/${p.id}/redownload`)
  await expect.poll(() => tree(server.downloads), { timeout: 30_000 }).toEqual(['Twice/new.txt'])
})
