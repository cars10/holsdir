// Who gets in: login, sessions, the password, API tokens; and what the log tells.
import { bytes } from '../support/archives'
import { offer } from '../support/hosters'
import { PASSWORD, expect, test, ui } from '../support/holsdir'

test('login, logout, and back in', async ({ page }) => {
  const { button } = ui(page)
  await page.goto('/')
  await button('Log out').click()
  await expect(page).toHaveURL(/\/login/)
  await page.goto('/downloads')
  await expect(page, 'nothing without a login').toHaveURL(/\/login/)
  await page.getByLabel('Password').fill('wrong password')
  await button('Log in').click()
  await expect(page.getByRole('alert')).toBeVisible()
  await page.getByLabel('Password').fill(PASSWORD)
  await button('Log in').click()
  await expect(button('Log out')).toBeVisible()
})

test('nothing without a session', async ({ server }) => {
  for (const path of ['/packages', '/settings', '/accounts', '/log', '/tokens', '/ws']) {
    expect((await fetch(`${server.url}/api/v1${path}`)).status, path).toBe(401)
  }
  // Another site can make the browser send the cookie, but not this header.
  const forged = await fetch(`${server.url}/api/v1/packages`, { method: 'POST', headers: { cookie: server.cookie, 'content-type': 'application/json' }, body: '{"urls":["https://1fichier.com/?abcdefghij"]}' })
  expect(forged.status).toBe(403)
  expect(await server.packages()).toEqual([])
})

test('changing the password on a slow line does not log out this browser', async ({ page, server }) => {
  const { button, live } = ui(page)
  await live('/settings/password')
  // The server is done, and has closed the live connection, well before the new cookie arrives.
  await page.route('**/api/v1/auth/password', async (route) => {
    const r = route.request()
    const reply = await fetch(r.url(), { method: 'PUT', headers: await r.allHeaders(), body: r.postData() })
    expect(reply.status).toBe(204)
    await page.waitForTimeout(1000)
    await route.fulfill({ status: 204, headers: { 'set-cookie': reply.headers.get('set-cookie')! } })
  })
  await page.getByLabel('Current password').fill(PASSWORD)
  await page.getByLabel('New password', { exact: true }).fill('a-new-password')
  await page.getByLabel('Confirm new password').fill('a-new-password')
  await button('Change password').click()
  await expect(page.getByText('Password changed')).toBeVisible()
  await page.reload()
  await expect(button('Log out')).toBeVisible()
})

test('changing the password logs out the other browsers', async ({ page, server, browser }) => {
  const { button } = ui(page)
  const other = await browser.newPage({ baseURL: server.url })
  await server.logIn(page)
  await other.goto('/')
  await other.getByLabel('Password').fill(PASSWORD)
  await other.getByRole('button', { name: 'Log in' }).click()
  await expect(other.getByRole('button', { name: 'Log out' })).toBeVisible()

  await page.goto('/settings/password')
  const change = async (current: string, next: string, confirm = next) => {
    await page.getByLabel('Current password').fill(current)
    await page.getByLabel('New password', { exact: true }).fill(next)
    await page.getByLabel('Confirm new password').fill(confirm)
    await button('Change password').click()
  }
  await change(PASSWORD, 'a-new-password', 'a-typo-password')
  await expect(page.getByRole('alert')).toHaveText('Passwords do not match')
  await change('not the password', 'a-new-password')
  await expect(page.getByRole('alert')).not.toHaveText('Passwords do not match')
  await change(PASSWORD, 'a-new-password')
  await expect(page.getByText('Password changed')).toBeVisible()

  await page.goto('/downloads')
  await expect(button('Log out')).toBeVisible()
  await other.goto('/downloads')
  await expect(other).toHaveURL(/\/login/)
  await other.close()

  await page.goto('/settings/password')
  await button('Log out everywhere').click()
  await expect(page).toHaveURL(/\/login/)
})

test('an API token adds links, but gets no settings, until it is revoked', async ({ page, server }) => {
  const { button } = ui(page)
  await page.goto('/settings/tokens')
  await page.getByPlaceholder(/Token name/).fill('sonarr')
  await button('Create token').click()
  await expect(page.getByText("It won't be shown again")).toBeVisible()
  const token = await page.locator('code.break-all').innerText()
  const call = (method: string, path: string, body?: unknown) =>
    fetch(`${server.url}/api/v1${path}`, { method, headers: { authorization: `Bearer ${token}`, 'content-type': 'application/json' }, body: body && JSON.stringify(body) } as RequestInit)

  const o = await offer(server, 'token.bin', bytes(1000))
  const added = await call('POST', '/packages', { urls: [o.url], name: 'Token', autostart: true })
  expect(added.status).toBeLessThan(300)
  await server.finished('Token')
  for (const path of ['/settings', '/log', '/tokens']) expect((await call('GET', path)).status, path).toBe(403)

  await page.reload()
  await expect(page.locator('code.break-all'), 'shown once').toHaveCount(0)
  await button('Revoke sonarr').click()
  await expect(page.getByText('No tokens yet.')).toBeVisible()
  expect((await call('GET', '/packages')).status).toBe(401)
})

test('two browsers see the same, without reloading', async ({ page, server, context }) => {
  const [one, two] = [ui(page), await context.newPage()]
  await two.goto('/downloads?tab=all')
  await page.goto('/downloads?tab=all')
  const o = await offer(server, 'both.bin', bytes(8 << 20), { hold: true })
  await server.add('Both', [o])
  await expect(ui(two).row('Both')).toContainText('Downloading')
  await one.button('Pause Both').click()
  await expect(ui(two).row('Both')).toContainText('Paused')
  await o.set({ hold: false })
  await ui(two).button('Start Both').click()
  await expect(one.row('Both')).toContainText('Finished')
  await one.row('Both').getByTitle('Remove from list (keeps files)').click()
  await expect(ui(two).row('Both')).toHaveCount(0)
})

test('the log: search, level, one package', async ({ page, server }) => {
  const { tab, menu, button } = ui(page)
  // Found words are marked, which splits the text.
  const main = page.getByRole('main')
  await server.add('Good', [await offer(server, 'good.bin', bytes(1000))])
  await server.add('Bad', [await offer(server, 'bad.bin', bytes(1000), { on: 'ddownload' })])
  await server.finished('Good')
  await server.until('Bad', 'failed', (p) => p.files[0]!.status === 'failed')
  await page.goto('/settings/logs')
  await expect(page.getByText(/downloaded good\.bin/)).toBeVisible()
  await page.getByLabel('Search the log').fill('no such thing')
  await expect(page.getByText('Nothing matches these filters.')).toBeVisible()
  await page.getByLabel('Search the log').fill('premium account')
  await expect(main).toContainText('bad.bin: DDownload needs a premium account')
  await expect(page.getByText(/downloaded good\.bin/)).toHaveCount(0)
  await page.getByLabel('Search the log').fill('')
  await page.getByRole('tab', { name: 'Errors' }).click()
  await expect(page.getByText(/downloaded good\.bin/)).toHaveCount(0)
  await expect(main).toContainText('bad.bin: DDownload needs a premium account')

  await tab('finished')
  await menu('Good', 'Show log')
  await expect(page.getByText(/downloaded good\.bin/)).toBeVisible()
  await expect(main).not.toContainText('bad.bin: DDownload needs a')
  await button('All packages').click()
  await expect(main).toContainText('bad.bin: DDownload needs a premium account')
})
