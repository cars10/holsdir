// Whole ways through the app that don't belong to one area: the dashboard, changing one's mind,
// changing settings while something runs, coming back later.
import { mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { MB, bytes, dlc, pack, packOne, video } from '../support/archives'
import { offer, useAccount } from '../support/hosters'
import { PASSWORD, expect, test, tree, ui } from '../support/holsdir'

test('a day on the dashboard: review, reorder, fix, done', async ({ page, server }) => {
  const { button, row } = ui(page)
  await server.settings({ max_parallel_downloads: 1 })
  // Came in while nobody was looking.
  const held = await offer(server, 'first.bin', bytes(8 * MB), { hold: true })
  await server.api('POST', '/packages', { urls: [held.url], name: 'First' })
  await server.until('First', 'checked', (p) => p.files[0]!.online === true)
  await page.goto('/')
  await expect(page.getByText('Nothing needs attention')).toBeVisible()
  await expect(page.getByText(/1fichier · premium/)).toBeVisible()
  await button('Start First').click()
  await server.until('First', 'running', (p) => p.files[0]!.status === 'downloading')

  await server.add('Second', [await offer(server, 'second.bin', bytes(1000))])
  await server.add('Locked', await Promise.all(Object.entries(pack('x.7z', { 'inside.txt': 'x' }, { password: 'dashboard-pw' })).map(([n, d]) => offer(server, n, d))))
  await expect(page.getByText('· 3 packages')).toBeVisible()
  await row('Locked').or(page.locator('div.group')).last().hover()
  await button('Move Locked up').click()
  await expect.poll(async () => (await server.packages()).sort((a, b) => b.priority - a.priority).map((p) => p.name)).toEqual(['First', 'Locked', 'Second'])
  await held.set({ hold: false })

  // The card leads to the package, the password fixes it, and it moves on by itself.
  await page.getByRole('link', { name: /Locked.*Archive needs a password/s }).click()
  await expect(page).toHaveURL(/tab=attention/)
  await page.getByLabel('Archive password for Locked').fill('dashboard-pw')
  await page.keyboard.press('Enter')
  await server.finished('Locked')
  await page.getByRole('link', { name: 'Dashboard' }).first().click()
  await expect(page.getByText('Nothing needs attention')).toBeVisible()
  await expect(page.getByText('Nothing queued.', { exact: false }).first()).toBeVisible()
  for (const name of ['First', 'Second', 'Locked']) await expect(page.getByTitle(name, { exact: true }).first()).toBeVisible()
})

test('password and steps set during the review', async ({ page, server }) => {
  const { button, row, expand, addLinks } = ui(page)
  await server.settings({ organize: true, movie_template: '{title} ({year})' })
  const movie = 'Nosferatu.1922.720p.BluRay.x264-GRP'
  await addLinks((await offer(server, `${movie}.7z`, packOne('x.7z', { [`${movie}.mkv`]: video() }, { password: 'set-in-review' }))).url)
  await expect(row(movie)).toContainText('1/1 online')
  await expand(movie)
  await page.getByRole('tab', { name: `Settings for ${movie}` }).click()
  await page.getByLabel(`Archive password for ${movie}`).fill('set-in-review')
  await page.keyboard.press('Enter')
  await expect.poll(async () => (await server.package(movie)).password).toBe('set-in-review')
  await button('Organize').click()
  await expect(button('Organize')).toHaveAttribute('aria-pressed', 'false')
  await button(`Start ${movie}`).click()
  await server.finished(movie)
  expect(tree(server.downloads), 'unpacked, not moved').toEqual([`${movie}/${movie}.mkv`])
})

test('limits changed while downloading apply at once', async ({ page, server }) => {
  const { button, row, tab } = ui(page)
  await server.settings({ max_parallel_downloads: 1, speed_limit_kib: 128 })
  await server.add('Slow', [await offer(server, 'slow.bin', bytes(16 * MB))])
  await server.until('Slow', 'running', (p) => p.files[0]!.status === 'downloading')
  await server.add('Next', [await offer(server, 'next.bin', bytes(16 * MB))])
  await tab('unfinished')
  await expect(row('Next')).toContainText('Queued')

  await page.goto('/settings/downloads')
  await page.getByLabel('Parallel downloads').fill('2')
  await button('Save').click()
  await server.until('Next', 'running too', (p) => p.files[0]!.status === 'downloading')
  // At 128 KiB/s these would take minutes.
  await page.getByText('Advanced').click()
  await page.getByLabel(/Speed limit/).fill('0')
  await button('Save').click()
  await server.finished('Slow', 15_000)
  await server.finished('Next', 15_000)
})

test('another download folder: old packages stay, and can still be deleted', async ({ page, server }) => {
  const { button, tab, menu, row } = ui(page)
  const save = async (dir: string) => {
    await page.goto('/settings/downloads')
    await page.getByLabel('Download folder').fill(dir)
    await button('Save').click()
  }
  await server.add('Old', [await offer(server, 'old.bin', bytes(1000))])
  await server.finished('Old')
  const o = await offer(server, 'busy.bin', bytes(8 * MB), { hold: true })
  await server.add('Busy', [o])
  await server.until('Busy', 'running', (p) => p.files[0]!.status === 'downloading')

  const next = `${server.media}/other`
  await save(next)
  await expect(page.getByRole('alert')).toContainText('finish or remove the downloads in progress')
  await o.set({ hold: false })
  await server.finished('Busy')
  await save(next)
  await expect(page.getByText('Saved', { exact: true })).toBeVisible()

  await server.add('New', [await offer(server, 'new.bin', bytes(1000))])
  await server.finished('New')
  expect(tree(next)).toEqual(['New/new.bin'])
  await tab('finished')
  await menu('Old', 'Remove and delete files', true)
  await expect(row('Old')).toHaveCount(0)
  await expect.poll(() => tree(server.downloads)).toEqual(['Busy/busy.bin'])
})

test('a full disk: waits, and goes on once there is room', async ({ page, server }) => {
  const { tab, row, button } = ui(page)
  // One disk for all, so one at a time (--repeat-each).
  const dir = '/holsdir/small/used'
  await expect(() => mkdirSync(dir)).toPass({ intervals: [100] })
  try {
    writeFileSync(`${dir}/films`, bytes(12 * MB))
    await server.settings({ download_dir: `${dir}/downloads` })
    const content = bytes(14 * MB)
    await server.add('Full', [await offer(server, 'full.bin', content)])
    await tab('unfinished')
    await expect(row('Full')).toContainText("can't write to")
    await expect(row('Full')).toContainText(/space/i)
    rmSync(`${dir}/films`)
    await button('Retry 1 waiting').click()
    await server.finished('Full')
    expect(readFileSync(`${dir}/downloads/Full/full.bin`).equals(content)).toBe(true)
  } finally {
    await server.stop()
    rmSync(dir, { recursive: true })
  }
})

test('a container dropped on any page, links sent with Ctrl+Enter', async ({ page, server }) => {
  const { row, live } = ui(page)
  await live('/downloads')
  const container = dlc({ Dropped: [(await offer(server, 'x.rar', bytes(100))).url] }).toString()
  const drag = (type: string) =>
    page.evaluate(
      ([type, content]) => {
        const dataTransfer = new DataTransfer()
        dataTransfer.items.add(new File([content!], 'links.dlc'))
        document.body.dispatchEvent(new DragEvent(type!, { dataTransfer, bubbles: true, cancelable: true }))
      },
      [type, container],
    )
  await drag('dragover')
  await expect(page.getByText('Drop to add')).toBeVisible()
  await drag('drop')
  await expect(page).toHaveURL('/add')
  await expect(page.getByText('Drop to add')).toHaveCount(0)
  await expect(row('Dropped')).toContainText('1/1 online')

  await page.locator('textarea').fill((await offer(server, 'Typed.bin', bytes(100))).url)
  await page.keyboard.press('Control+Enter')
  await expect(row('Typed')).toContainText('1/1 online')
})

test("Click'n'Load from a web page in the browser", async ({ page, server, context }) => {
  // The button of a link site: looks for a download manager, then posts a form to it.
  const o = await offer(server, 'site.rar', bytes(100))
  // Chrome asks before a website may reach the local network, and only asks for https sites.
  await context.grantPermissions(['local-network-access'], { origin: 'https://links.example' })
  await context.route('https://links.example/', (r) =>
    r.fulfill({
      contentType: 'text/html',
      body: `<script src="${server.clicknload}/jdcheck.js"></script>
        <form action="${server.clicknload}/flash/add" method="post" target="hidden">
          <input type="hidden" name="urls" value="${o.url}"><input type="hidden" name="package" value="From a site">
          <button>Click'n'Load</button></form><iframe name="hidden"></iframe>
        <p id="found"></p><script>found.textContent = window.jdownloader ? 'ready' : 'none'</script>`,
    }),
  )
  const site = await context.newPage()
  await site.goto('https://links.example/')
  await expect(site.locator('#found')).toHaveText('ready')
  await site.getByRole('button').click()
  await page.goto('/')
  await expect(ui(page).row('From a site')).toContainText('1/1 online')
})

test('a removed account is not used any more', async ({ page, server }) => {
  const { button } = ui(page)
  const account = await useAccount(server, 'ddownload')
  await page.goto('/settings/accounts')
  const card = page.locator('.card')
  await expect(card).toContainText(account.login)
  await button(`Remove ${account.login}`).click()
  await expect(card).not.toContainText(account.login)
  await server.add('None', [await offer(server, 'x.bin', bytes(100), { on: 'ddownload' })])
  await server.until('None', 'failed', (p) => /needs a premium account/.test(p.files[0]!.error ?? ''))
})

test('eighty packages: select all, remove, read back in the log', async ({ page, server }) => {
  const { tab, button } = ui(page)
  await server.api('POST', '/packages', { urls: [(await offer(server, 'x.bin', bytes(100), { hold: true })).url], name: 'Zero' })
  const o = await offer(server, 'x.bin', bytes(100))
  await Promise.all(Array.from({ length: 80 }, (_, i) => server.api('POST', '/packages', { urls: [o.url], name: `P${i}` })))
  await page.goto('/add')
  await expect(page.getByText('· 81 packages')).toBeVisible()
  await button('Add all').click()
  // Loading another page would cut off the requests still to be sent.
  await expect.poll(async () => (await server.packages()).filter((p) => p.staged).length).toBe(0)
  await tab('unfinished')
  await expect(button('Start 81 paused')).toBeVisible()
  await page.getByLabel('Select all packages in this tab').check()
  await page.getByLabel('Select Zero').uncheck()
  await button('Remove 80').click()
  await button('Remove 80? Deletes partial files').click()
  await expect.poll(async () => (await server.packages()).map((p) => p.name)).toEqual(['Zero'])

  await page.goto('/settings/logs')
  const oldest = page.getByText('admin password set')
  await expect(oldest).toHaveCount(0)
  await expect(async () => {
    await button('Load older entries').click({ timeout: 500 })
    await expect(oldest).toBeVisible({ timeout: 500 })
  }).toPass()
  const saved = page.waitForEvent('download')
  await button('Download').click()
  expect(readFileSync(await (await saved).path(), 'utf8')).toContain('admin password set')
})

test('logged out elsewhere: the open page asks to log in, and comes back', async ({ page, server }) => {
  const { button, live } = ui(page)
  await live('/settings/hooks')
  await server.api('POST', '/auth/logout-all')
  await expect(page).toHaveURL(/\/login/)
  await page.getByLabel('Password').fill(PASSWORD)
  await button('Log in').click()
  await expect(page).toHaveURL('/settings/hooks')
})

test('the session ended without a word: the next click asks to log in', async ({ page, server, context }) => {
  const { live, button } = ui(page)
  await live('/settings/downloads')
  await expect(button('Save')).toBeVisible()
  await context.clearCookies()
  await button('Save').click()
  await expect(page).toHaveURL(/\/login/)
  expect(server.log).not.toContain('panicked')
})

test('the theme stays', async ({ page }) => {
  await page.goto('/')
  await page.getByRole('button', { name: 'Switch to dark theme' }).click()
  await page.reload()
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark')
  await expect(page.getByRole('button', { name: 'Switch to light theme' })).toBeVisible()
})

test('the API reference opens', async ({ page, server }) => {
  await page.goto('/api/docs')
  await expect(page.getByText('/api/v1/packages').first()).toBeVisible()
  expect((await (await fetch(`${server.url}/api/openapi.json`)).json()).openapi).toMatch(/^3/)
})
