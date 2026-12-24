// Videos into the library: recognised, named, moved; and what happens when one of these fails.
import { chmodSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { bytes, packOne, video } from '../support/archives'
import { offer } from '../support/hosters'
import { expect, test as base, tree, ui, type Server } from '../support/holsdir'

const MOVIE = 'Nosferatu.1922.German.BluRay.x264-GRP'

/** Organizing on, with short names. */
const test = base.extend<{ server: Server }>({
  server: async ({ server }, use) => {
    await server.settings({
      organize: true,
      tmdb_api_key: 'e2e-tmdb-key',
      movie_template: '{title} ({year})',
      series_template: '{show}/{sxe} {episode_title}',
      unsorted_template: '{filename}',
    })
    await use(server)
  },
})

/** A package with these files, downloaded one by one. */
const add = async (server: Server, name: string, files: Record<string, Buffer | string>, more = {}) =>
  server.add(name, await Promise.all(Object.entries(files).map(([n, c]) => offer(server, n, Buffer.from(c)))), more)

test('a movie: named by TMDB, with its subtitles; sample and nfo go', async ({ page, server }) => {
  const { tab, row } = ui(page)
  const archive = packOne('x.7z', {
    [`${MOVIE}.mkv`]: video(),
    [`${MOVIE}.de.srt`]: 'Hallo',
    [`${MOVIE}.en.forced.srt`]: 'Hello',
    'Sample/nosferatu-sample.mkv': video(),
    'grp.nfo': 'nfo',
  })
  await add(server, MOVIE, { 'x.7z': archive })
  await server.organized(MOVIE)
  const name = 'Movies/Nosferatu – Eine Symphonie des Grauens (1922)'
  expect(tree(server.media)).toEqual([`${name}.de.srt`, `${name}.en.forced.srt`, `${name}.mkv`])
  expect(tree(server.downloads)).toEqual([])
  await tab('finished')
  await expect(row(MOVIE)).toContainText('Organized')
  await ui(page).expand(MOVIE)
  await page.getByRole('tab', { name: /^Organized/ }).click()
  await expect(page.getByTitle(`${server.media}/${name}.mkv`).first()).toBeVisible()
})

test('a season: every episode by its own name', async ({ server }) => {
  const files = Object.fromEntries(['S01E01', 'S01E02', 'S01E03E04', '1x05'].map((e) => [`Bonanza.${e}.German.720p.WEB.h264-GRP.mkv`, video()]))
  await add(server, 'Bonanza.S01.German.720p.WEB.h264-GRP', { 'x.7z': packOne('x.7z', files) })
  await server.organized('Bonanza.S01.German.720p.WEB.h264-GRP')
  expect(tree(`${server.media}/Series/Bonanza`).map((f) => f.split(' ')[0])).toEqual(['S01E01', 'S01E02', 'S01E03-E04', 'S01E05'])
  expect(tree(`${server.media}/Series/Bonanza`)[0]).toBe('S01E01 Folge 1.mkv')
})

test('without a TMDB key names come from TVmaze, movies keep the release’s', async ({ server }) => {
  await server.settings({ tmdb_api_key: null })
  await add(server, 'Bonanza.S01E02.German.720p.WEB.h264-GRP', { 'Bonanza.S01E02.German.720p.WEB.h264-GRP.mkv': video() })
  await add(server, MOVIE, { [`${MOVIE}.mkv`]: video() })
  await server.organized('Bonanza.S01E02.German.720p.WEB.h264-GRP')
  await server.organized(MOVIE)
  expect(tree(server.media)).toEqual(['Movies/Nosferatu (1922).mkv', 'Series/Bonanza/S01E02 Episode 2.mkv'])
})

for (const [what, key] of [
  ['down', 'tmdb-down'],
  ['refusing the key', 'wrong-key'],
] as const) {
  test(`TMDB ${what}: organized by the release name, with a warning`, async ({ server }) => {
    await server.settings({ tmdb_api_key: key })
    await add(server, MOVIE, { [`${MOVIE}.mkv`]: video() })
    const p = await server.organized(MOVIE)
    expect(p.organize_status).toBe('done')
    expect(tree(server.media)).toEqual(['Movies/Nosferatu (1922).mkv'])
    const log = (await server.messages()).join('\n')
    expect(log).toMatch(/name lookup at .*themoviedb.* failed: HTTP (401|503)/)
    expect(log, 'the key stays secret').not.toContain(key)
  })
}

test('nothing in the library is overwritten', async ({ server }) => {
  const mine = `${server.media}/Movies/Nosferatu – Eine Symphonie des Grauens (1922).mkv`
  mkdirSync(`${server.media}/Movies`, { recursive: true })
  writeFileSync(mine, 'my own copy')
  for (const name of [`${MOVIE}.One`, `${MOVIE}.Two`]) {
    await add(server, name, { [`${MOVIE}.mkv`]: video() })
    await server.organized(name)
  }
  expect(readFileSync(mine).toString()).toBe('my own copy')
  expect(tree(`${server.media}/Movies`)).toEqual([
    'Nosferatu – Eine Symphonie des Grauens (1922) (2).mkv',
    'Nosferatu – Eine Symphonie des Grauens (1922) (3).mkv',
    'Nosferatu – Eine Symphonie des Grauens (1922).mkv',
  ])
})

test('unrecognised videos go to the unsorted folder, and are flagged', async ({ page, server }) => {
  const { tab, row } = ui(page)
  await add(server, 'holiday', { 'a461ddf036116c25.mkv': video() })
  const p = await server.organized('holiday')
  expect(p.organize_status).toBe('partial')
  expect(tree(server.media)).toEqual(['Unsorted/a461ddf036116c25.mkv'])
  await tab('finished')
  await expect(row('holiday')).toContainText('Partly unsorted')
})

test('a package without videos stays where it is', async ({ server }) => {
  await add(server, 'Books', { 'book.epub': 'book', 'song.mp3': 'song' })
  const p = await server.organized('Books')
  expect(p.organize_note).toBe('no video files; nothing moved')
  expect(tree(server.downloads)).toEqual(['Books/book.epub', 'Books/song.mp3'])
})

test('a library that can’t be written: nothing is lost, and it works after fixing it', async ({ page, server }) => {
  const { tab, row, button } = ui(page)
  mkdirSync(`${server.media}/Movies`, { recursive: true })
  chmodSync(`${server.media}/Movies`, 0o555)
  await add(server, 'Both', { [`${MOVIE}.mkv`]: video(), 'Bonanza.S01E01.German.720p.WEB.h264-GRP.mkv': video() })
  await tab('attention')
  await expect(row('Both')).toContainText('Organize failed', { timeout: 30_000 })
  await expect(page.getByText(`can't move ${MOVIE}.mkv to`)).toBeVisible()
  expect(tree(server.media)).toEqual(['Series/Bonanza/S01E01 Folge 1.mkv'])
  expect(tree(server.downloads)).toEqual([`Both/${MOVIE}.mkv`])

  await button('Organize again').click()
  await server.until('Both', 'failed again', (p) => p.organize_status === 'failed')
  chmodSync(`${server.media}/Movies`, 0o755)
  await expect(button('Organize again')).toBeEnabled()
  await button('Organize again').click()
  await server.until('Both', 'organized', (p) => p.organize_status === 'done')
  expect(tree(server.media)).toHaveLength(2)
  expect(tree(server.downloads)).toEqual([])
})

test('an empty video is not taken for a movie', async ({ page, server }) => {
  const { tab, row } = ui(page)
  await add(server, MOVIE, { 'x.zip': packOne('x.zip', { [`${MOVIE}.mkv`]: '' }) })
  await tab('attention')
  await expect(row(MOVIE)).toContainText('Organize failed', { timeout: 30_000 })
  await expect(page.getByText(/is empty \(0 bytes\)/)).toBeVisible()
  expect(tree(server.media)).toEqual([])
})

test('left out for one package, done later', async ({ page, server }) => {
  const { tab, button, menu, row } = ui(page)
  const o = await offer(server, `${MOVIE}.mkv`, video())
  await page.goto('/add')
  await expect(page.getByLabel('Organize when finished')).toBeChecked()
  await page.getByLabel('Organize when finished').uncheck()
  await page.getByLabel(/Start immediately/).check()
  await page.locator('textarea').fill(o.url)
  await button('Add links').click()
  await server.finished(MOVIE)
  await tab('finished')
  await expect(row(MOVIE)).toContainText('Finished')
  expect(tree(server.media)).toEqual([])
  await menu(MOVIE, 'Organize now')
  await server.organized(MOVIE)
  expect(tree(server.media)).toHaveLength(1)
})

test('kept archives keep the folder', async ({ server }) => {
  await server.settings({ extract_cleanup: 'keep' })
  await add(server, MOVIE, { 'x.7z': packOne('x.7z', { [`${MOVIE}.mkv`]: video(), 'x.nfo': 'x' }) })
  const p = await server.organized(MOVIE)
  expect(p.folder_removed).toBe(false)
  expect(tree(server.downloads)).toEqual([`${MOVIE}/x.7z`, `${MOVIE}/x.nfo`])
  expect(tree(server.media)).toHaveLength(1)
})

test('names from a release can’t leave the library', async ({ server }) => {
  await server.settings({ tmdb_api_key: null, movie_template: '../../{title} ({year})', unsorted_template: '../{package}/{filename}' })
  await add(server, MOVIE, { [`${MOVIE}.mkv`]: video() })
  await add(server, '..', { 'qwerty.mkv': video() })
  await server.organized(MOVIE)
  await server.organized('..').catch(() => server.organized('_'))
  expect(tree(server.media).every((f) => /^(Movies|Unsorted)\//.test(f))).toBe(true)
  expect(tree(server.media)).toHaveLength(2)
})

test('the settings show what a template gives before saving', async ({ page, server }) => {
  const { button } = ui(page)
  await page.goto('/settings/organize')
  await page.locator('#movie_template').fill('{title.upper}/{year}')
  await expect(page.getByText(`${server.media}/Movies/NOSFERATU/1922.mkv`)).toBeVisible()
  await page.locator('#movie_template').fill('{unknown}')
  await expect(page.getByText(/unknown/).first()).toBeVisible()
  await button('Save').click()
  await expect(page.getByRole('alert')).toBeVisible()
  expect((await server.api<{ movie_template: string }>('GET', '/settings')).movie_template).toBe('{title} ({year})')
})

test('a second click on Organize again does no harm', async ({ server }) => {
  await add(server, 'holiday', { 'qwerty.mkv': video(), 'x.bin': bytes(100) }, { organize: false })
  const p = await server.finished('holiday')
  await Promise.all([1, 2, 3].map(() => server.request('POST', `/packages/${p.id}/organize`)))
  await server.organized('holiday')
  expect(tree(server.media)).toEqual(['Unsorted/qwerty.mkv'])
})
