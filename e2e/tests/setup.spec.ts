// The setup through the UI: password, every step with every option changed from its default, then
// downloads that show the options took effect. One server and one page for all tests here, so they
// run in order and stop at the first failure.
import { expect, test, type Browser, type Page } from '@playwright/test'
import { MB, bytes, pack, packOne, video } from '../support/archives'
import { hosterAccount, maxFilesAtOnce, offer, type HosterAccount, type Offer } from '../support/hosters'
import { PASSWORD, Server, tree } from '../support/holsdir'

test.describe.configure({ mode: 'serial' })

const server = new Server()
const DOWNLOADS = `${server.downloads}/incoming`
const UNPACKED = `${server.downloads}/unpacked`
const LIBRARY = `${server.media}/library`
const SPEED_KIB = 4096

let page: Page
let ddownload: HosterAccount
let fichier: HosterAccount
const offers: Record<string, Offer[]> = {}

test.beforeAll(async ({ browser }) => {
  await server.start()
  page = await browser.newPage({ baseURL: server.url })
  ddownload = await hosterAccount('ddownload')
  fichier = await hosterAccount('1fichier')
})
test.afterAll(async () => {
  await server.destroy()
})
test.afterEach(async ({}, info) => {
  if (info.status !== info.expectedStatus) await info.attach('holsdir.log', { body: server.log })
})

const button = (name: string | RegExp) => page.getByRole('button', { name, exact: typeof name === 'string' })
const heading = (step: string) => page.getByRole('navigation', { name: 'Setup steps' }).getByRole('link', { name: step })
const onStep = (step: string) => expect(heading(step)).toHaveAttribute('aria-current', 'step')
const advanced = () => page.getByText('Advanced', { exact: true }).click()

/** Every field of the step, by its id: a new option belongs in here too (see `allFieldsUsed`). */
const downloadFields = {
  'download-dir': DOWNLOADS,
  max_parallel_downloads: '2',
  max_conns_per_file: '2',
  speed_limit_kib: String(SPEED_KIB),
  max_retries: '1',
}
const extractionFields = {
  'extract-dir': UNPACKED,
  cleanup: 'trash',
  pws: 'wrong-one\ncorrect-horse',
  depth: '1',
  par: '2',
  threads: '1',
  'min-free': '1048576',
  prio: 'low',
}
const organizeFields = {
  movies_dir: `${LIBRARY}/films`,
  series_dir: `${LIBRARY}/shows`,
  unsorted_dir: `${LIBRARY}/rest`,
  tmdb: 'e2e-tmdb-key',
  'org-lang': 'fr',
  movie_template: '{initial}/{title} ({year})/{title.dots}.{resolution}.{vcodec}.{lang}',
  series_template: '{show}/S{season:02}/{sxe} {episode_title}',
  unsorted_template: '{package}/{filename.upper}',
}

async function fill(fields: Record<string, string>) {
  for (const [id, value] of Object.entries(fields)) {
    const field = page.locator(`[id="${id}"]`)
    if ((await field.evaluate((e) => e.tagName)) === 'SELECT') await field.selectOption(value)
    else await field.fill(value)
  }
}
async function expectFields(fields: Record<string, string>) {
  for (const [id, value] of Object.entries(fields)) await expect(page.locator(`[id="${id}"]`), id).toHaveValue(value)
}
/** Fails when a setup step gets an option these tests don't set. */
async function allFieldsUsed(fields: Record<string, string>) {
  const ids = await page.locator('main form').locator('input, select, textarea').evaluateAll((all) => all.map((e) => e.id))
  expect(ids.sort()).toEqual(Object.keys(fields).sort())
}

async function login(browser: Browser) {
  const p = await browser.newPage({ baseURL: server.url })
  await p.goto('/')
  await p.getByLabel('Password').fill(PASSWORD)
  await p.getByRole('button', { name: 'Log in', exact: true }).click()
  return p
}

async function addLinks(name: string, links: string[]) {
  await page.goto('/add')
  await page.locator('textarea').fill(links.join('\n'))
  await page.getByLabel('Package name').fill(name)
  await button('Add links').click()
  await expect(page.getByLabel('Package name')).toHaveValue('')
}

/** Opens a package on Downloads. */
async function open(name: string, tab: 'finished' | 'all' = 'all') {
  await page.goto(`/downloads?tab=${tab}`)
  await button(`Expand ${name}`).click()
}

test('the password needs the token from the server log', async () => {
  await page.goto('/')
  await expect(page).toHaveURL('/setup')

  await page.getByLabel('Setup token').fill('not-the-token')
  await page.getByLabel('Password', { exact: true }).fill(PASSWORD)
  await page.getByLabel('Confirm password').fill('something else')
  await button('Create password').click()
  await expect(page.getByRole('alert')).toHaveText('Passwords do not match')

  await page.getByLabel('Confirm password').fill(PASSWORD)
  await button('Create password').click()
  await expect(page.getByRole('alert')).toHaveText(/invalid setup token/)

  await page.getByLabel('Setup token').fill(server.setupToken())
  await button('Create password').click()
  await onStep('Accounts')
})

test('accounts', async () => {
  // Nothing else opens before the setup is finished or skipped.
  await page.goto('/downloads')
  await onStep('Accounts')
  await expect(button('Continue without accounts')).toBeVisible()

  const row = (login: string) => page.locator('.card > div').filter({ has: button(`Remove ${login}`) })
  const add = async (service: string, login: string | null, secret: string) => {
    await page.getByLabel('Service').selectOption({ label: service })
    if (login) await page.locator('#login').fill(login)
    await page.locator('#secret').fill(secret)
    await button('Add account').click()
  }

  await add('DDownload', ddownload.login, 'wrong-password')
  await expect(row(ddownload.login)).toContainText('invalid')
  await row(ddownload.login).getByRole('button', { name: 'Edit' }).click()
  await page.getByLabel('New password').fill(ddownload.secret)
  await button('Save').click()
  await expect(row(ddownload.login)).toContainText('ok')
  await expect(row(ddownload.login)).toContainText(/expires in \d+ days · 51.2 GB left/)

  await add('1fichier', null, fichier.secret)
  const row1 = page.locator('.card > div').filter({ hasText: '1fichier' })
  await expect(row1).toContainText('ok')
  await row1.getByRole('button', { name: 'Check' }).click()
  await expect(row1).toContainText('ok')
  await row1.getByRole('button', { name: 'Disable' }).click()
  await row1.getByRole('button', { name: 'Enable' }).click()
  await expect(row1.getByRole('button', { name: 'Disable' })).toBeVisible()

  await add('DDownload', 'one-too-many', 'whatever')
  await button('Remove one-too-many').click()
  await expect(button('Remove one-too-many')).toHaveCount(0)

  await button('Continue').click()
  await onStep('Downloads')
})

test('downloads', async () => {
  await advanced()
  await allFieldsUsed(downloadFields)

  // A folder without a volume: saved, but not without a warning.
  await page.locator('#download-dir').fill('/tmp/no-volume')
  await button('Save & continue').click()
  await expect(page.getByRole('status')).toContainText('No volume mounted here')
  await expect(button('Continue anyway')).toBeVisible()
  await onStep('Downloads')

  await fill(downloadFields)
  await page.getByRole('switch', { name: /Start added links immediately/ }).click()
  await button('Save & continue').click()
  await onStep('Extraction')
})

test('the setup goes on where it was left, in another browser too', async ({ browser }) => {
  await page.reload()
  await onStep('Extraction')
  const other = await login(browser)
  await expect(other).toHaveURL('/setup/extraction')
  await other.close()
})

test('extraction', async () => {
  await advanced()
  await allFieldsUsed(extractionFields)
  await fill(extractionFields)
  await button('Save & continue').click()
  await onStep('Organize')
})

test('organize', async () => {
  await page.getByRole('switch', { name: 'Organize finished packages' }).click()
  await allFieldsUsed(organizeFields)

  await page.locator('#movie_template').fill('{nonsense}')
  await expect(page.getByText(/nonsense/)).toBeVisible()
  await button('Save & continue').click()
  await expect(page.getByRole('alert')).toContainText(/nonsense/)
  await onStep('Organize')

  await fill(organizeFields)
  await expect(page.getByText(`→ ${LIBRARY}/films/`)).toBeVisible()
  await button('Save & continue').click()
  await onStep('Summary')
})

test('summary, and every option is still there', async () => {
  const summary = page.locator('main')
  for (const text of ['DDownload', ddownload.login, '1fichier']) await expect(summary).toContainText(text)
  for (const dir of [DOWNLOADS, UNPACKED, organizeFields.movies_dir, organizeFields.series_dir, organizeFields.unsorted_dir]) {
    // Long paths are cut in the middle, the title has them whole.
    await expect(page.getByTitle(dir, { exact: true }).first()).toBeVisible()
  }
  await expect(summary.getByText('on', { exact: true })).toHaveCount(2)
  await expect(page.getByText('No volume mounted')).toHaveCount(0)

  // Back keeps what was saved, skipping a step doesn't change it.
  await button('Back').click()
  await expectFields(organizeFields)
  await button('Skip step').click()
  await onStep('Summary')

  await button('Go to dashboard').click()
  await expect(page).toHaveURL('/')
  await page.reload()
  await expect(page).toHaveURL('/')

  await page.goto('/settings/downloads')
  await expectFields(downloadFields)
  await expect(page.getByRole('switch')).toBeChecked()
  await page.goto('/settings/extraction')
  await expectFields(extractionFields)
  await expect(page.getByRole('switch')).toBeChecked()
  await page.goto('/settings/organize')
  await expectFields(organizeFields)
  await expect(page.getByRole('switch')).toBeChecked()
})

const NOSFERATU = 'Nosferatu.1922.German.BluRay.x264-GRP'
const BONANZA = 'Bonanza.S01.German.720p.WEB.h264-GRP'

test('links start right away, within the limits', async () => {
  // Padding (a leftover for holsdir) makes them big enough to watch connections and speed.
  const volumes = pack('nosferatu.7z', { 'nosferatu.mkv': video(), 'nosferatu.de.srt': 'Hallo', 'padding.bin': bytes(12 * MB) }, { password: 'correct-horse', volumes: '4m' })
  offers[NOSFERATU] = await Promise.all(Object.entries(volumes).map(([name, data]) => offer(server, name, data, { on: 'ddownload' })))
  // An archive in an archive in an archive.
  const deepest = packOne('deepest.7z', { 'Bonanza.S01E03.German.720p.WEB.h264-GRP.mkv': video() })
  const inner = packOne('inner.7z', { 'Bonanza.S01E02.German.720p.WEB.h264-GRP.mkv': video(), 'deepest.7z': deepest })
  offers[BONANZA] = [await offer(server, 'bonanza.7z', packOne('bonanza.7z', { 'inner.7z': inner, 'padding.bin': bytes(16 * MB) }))]

  const started = Date.now()
  for (const name of [NOSFERATU, BONANZA]) await addLinks(name, offers[name]!.map((o) => o.url))
  await page.goto('/downloads?tab=finished')
  for (const name of [NOSFERATU, BONANZA]) await expect(button(`Expand ${name}`)).toBeVisible({ timeout: 60_000 })

  // 28 MB in all; the first moments are free.
  const atLeast = (28 * 1024) / SPEED_KIB
  const seconds = (Date.now() - started) / 1000
  expect(seconds, 'speed limit').toBeGreaterThan(atLeast * 0.8)
  expect(seconds, 'speed limit').toBeLessThan(atLeast * 3)
  expect(await maxFilesAtOnce(server), 'files at once').toBe(2)
  expect((await offers[BONANZA]![0]!.stats()).maxConns, 'connections per file').toBe(2)
  expect((await offers[NOSFERATU]![0]!.stats()).via).toEqual([ddownload.key])
  expect((await offers[BONANZA]![0]!.stats()).via).toEqual([fichier.key])
})

test('archives are unpacked and organized as set', async () => {
  // The password came from the list; the names are French, the resolution is the video's own.
  await expect
    .poll(() => tree(LIBRARY), { timeout: 30_000 })
    .toEqual([
      'films/N/Nosferatu le vampire (1922)/Nosferatu.le.vampire.720p.AVC.fr.de.srt',
      'films/N/Nosferatu le vampire (1922)/Nosferatu.le.vampire.720p.AVC.fr.mkv',
      // Not episode 3: it is one archive deeper than allowed.
      'shows/Au pays de Bonanza/S01/S01E02 Épisode 2.mkv',
    ])

  const trash = tree(`${DOWNLOADS}/.trash`)
  for (const { name } of [...offers[NOSFERATU]!, ...offers[BONANZA]!]) {
    expect(trash.some((f) => f.endsWith(`/${name}`)), `${name} in the trash`).toBe(true)
  }

  await open(NOSFERATU, 'finished')
  await page.getByRole('tab', { name: /^Archives/ }).click()
  await expect(page.getByTitle(new RegExp(`→ ${UNPACKED}/`))).toBeVisible()
})

test('a package can still be reviewed first', async () => {
  const holiday = await offer(server, 'holiday.mkv', video())
  await page.goto('/add')
  await expect(page.getByLabel(/Start immediately/)).toBeChecked()
  await page.getByLabel(/Start immediately/).uncheck()
  await page.locator('textarea').fill(holiday.url)
  await page.getByLabel('Package name').fill('Holiday')
  await button('Add links').click()
  await expect(page.getByText('1/1 online')).toBeVisible()
  await button('Start all').click()

  // Not a movie or an episode: the third library.
  await expect.poll(() => tree(`${LIBRARY}/rest`), { timeout: 30_000 }).toEqual(['Holiday/HOLIDAY.mkv'])
})

test('a broken link is given up after the set number of retries', async () => {
  const broken = await offer(server, 'broken.mkv', video(), { linkErrors: -1 })
  await addLinks('Broken', [broken.url])
  await page.goto('/downloads?tab=attention')
  await expect(page.getByText(/gave up after 1 retries/).first()).toBeVisible({ timeout: 60_000 })
  expect((await broken.stats()).links).toBe(2)
})

test('extracting stops before the disk space to keep free', async () => {
  const reserve = async (value: string) => {
    await page.goto('/settings/extraction')
    await advanced()
    await page.locator('#min-free').fill(value)
    await button('Save').click()
    await expect(page.getByText('Saved', { exact: true })).toBeVisible()
  }
  await reserve(String(2 ** 50))
  const metropolis = await offer(server, 'metropolis.7z', packOne('metropolis.7z', { 'metropolis.mkv': video() }))
  await addLinks('Metropolis.1927.German.BluRay.x264-GRP', [metropolis.url])
  await page.goto('/downloads?tab=attention')
  await expect(page.getByText(/not enough disk space/).first()).toBeVisible({ timeout: 30_000 })

  await reserve(extractionFields['min-free'])
  await page.goto('/downloads?tab=attention')
  await button('Retry extraction').click()
  await expect
    .poll(() => tree(`${LIBRARY}/films/M`), { timeout: 30_000 })
    .toEqual(['Métropolis (1927)/Métropolis.720p.AVC.fr.mkv'])
})
