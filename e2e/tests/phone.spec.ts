// The same app on a phone: other buttons, a menu for the rest, swipes.
import { devices } from '@playwright/test'
import { MB, bytes } from '../support/archives'
import { offer } from '../support/hosters'
import { expect, test, ui } from '../support/holsdir'

const { defaultBrowserType: _, ...phone } = devices['Pixel 7']
test.use(phone)

test('add, pause, reorder and remove', async ({ page, server }) => {
  const { button, menu, row, addLinks, tab } = ui(page)
  const name = 'A.Very.Long.Release.Name.That.Does.Not.Fit.S01E01.German.DL.1080p.WEB.h264-GRP'
  await addLinks((await offer(server, 'x.bin', bytes(8 * MB), { hold: true })).url, { name })
  await expect(row(name)).toContainText('1/1 online')
  await button(`Start ${name}`).tap()
  await server.until(name, 'running', (p) => p.files[0]!.status === 'downloading')
  await server.add('Other', [await offer(server, 'y.bin', bytes(8 * MB), { hold: true })])
  await tab('unfinished')
  await menu('Other', 'Move up')
  await expect.poll(async () => (await server.packages()).sort((a, b) => b.priority - a.priority)[0]!.name).toBe('Other')
  await menu(name, 'Pause')
  await expect(row(name)).toContainText('Paused')
  await menu(name, 'Remove', true)
  await expect(row(name)).toHaveCount(0)
})

test('no page is wider than the screen', async ({ page, server }) => {
  await server.add('Long.Name.'.repeat(12), [await offer(server, `${'long.'.repeat(30)}bin`, bytes(100), { offline: true })])
  await server.api('POST', '/packages', { urls: [(await offer(server, 'staged.bin', bytes(100))).url], name: 'Staged.Name.'.repeat(12) })
  for (const path of ['/', '/add', '/downloads?tab=all', ...['accounts', 'downloads', 'extraction', 'organize', 'hooks', 'tokens', 'password', 'logs', 'system'].map((s) => `/settings/${s}`)]) {
    await page.goto(path)
    await expect(page.getByRole('contentinfo')).toBeVisible()
    await expect(page.getByRole('main')).not.toBeEmpty()
    const out = await page.evaluate(() => {
      const scrolls = (e: Element | null): boolean => !!e && e.tagName !== 'MAIN' && (/auto|scroll|hidden|clip/.test(getComputedStyle(e).overflowX) || scrolls(e.parentElement))
      return [...document.querySelectorAll('main *')].filter((e) => e.getBoundingClientRect().right > innerWidth + 1 && !scrolls(e)).map((e) => e.outerHTML.slice(0, 120))
    })
    expect(out, path).toEqual([])
  }
})

test('a swipe changes the tab', async ({ page, server }) => {
  await server.add('Done', [await offer(server, 'x.bin', bytes(100))])
  await server.finished('Done')
  await page.goto('/downloads?tab=attention')
  await expect(page.getByRole('tab', { name: /^Needs attention/ })).toHaveAttribute('aria-selected', 'true')
  const touch = await page.context().newCDPSession(page)
  const swipe = async (from: number, to: number) => {
    const at = (x: number) => [{ x, y: 500 }]
    await touch.send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: at(from) })
    for (let i = 1; i <= 5; i++) await touch.send('Input.dispatchTouchEvent', { type: 'touchMove', touchPoints: at(from + ((to - from) * i) / 5) })
    await touch.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] })
  }
  await swipe(330, 80)
  await expect(page).toHaveURL(/tab=finished/)
  await expect(ui(page).row('Done')).toBeVisible()
  // Ignored while the last one still slides in.
  await expect(async () => {
    await swipe(80, 330)
    await expect(page).toHaveURL(/tab=attention/, { timeout: 500 })
  }).toPass()
})
