// Other ways to set holsdir up than setup.spec.ts: nothing changed, everything off, no web UI.
import { spawnSync } from 'node:child_process'
import { rmSync } from 'node:fs'
import { packOne, video } from '../support/archives'
import { offer } from '../support/hosters'
import { PASSWORD, expect, freshTest as test, tree, ui, type Server } from '../support/holsdir'
import type { Page } from '@playwright/test'

async function createPassword(page: Page, server: Server) {
  await page.goto('/')
  await page.getByLabel('Setup token').fill(server.setupToken())
  await page.getByLabel('Password', { exact: true }).fill(PASSWORD)
  await page.getByLabel('Confirm password').fill(PASSWORD)
  await page.getByRole('button', { name: 'Create password' }).click()
  await expect(page).toHaveURL('/setup/accounts')
}

test('setup skipped: the defaults download and extract into /holsdir/downloads', async ({ page, fresh }) => {
  const { button, tab, addLinks, row } = ui(page)
  await createPassword(page, fresh)
  await button('Skip setup').click()
  await expect(page).toHaveURL('/')
  await page.goto('/setup/organize')
  await expect(page, 'the setup is over').toHaveURL('/')

  const name = fresh.id
  try {
    const file = await offer(fresh, 'stuff.7z', packOne('stuff.7z', { 'read me.txt': 'hello' }))
    await addLinks(file.url, { name })
    await expect(row(name), 'waits for review').toContainText('1/1 online')
    await button(`Start ${name}`).click()
    await tab('finished')
    await expect(row(name)).toContainText('Finished', { timeout: 30_000 })
    // No account: the free download.
    expect((await file.stats()).via).toEqual(['free'])
    expect(tree(`/holsdir/downloads/${name}`), 'extracted, archive deleted').toEqual(['read me.txt'])
  } finally {
    rmSync(`/holsdir/downloads/${name}`, { recursive: true, force: true })
  }
})

test('every step skipped, then finished', async ({ page, fresh }) => {
  const { button } = ui(page)
  await createPassword(page, fresh)
  await button('Continue without accounts').click()
  for (const step of ['downloads', 'extraction', 'organize']) {
    await expect(page).toHaveURL(`/setup/${step}`)
    await button('Skip step').click()
  }
  await expect(page.getByText('None (free mode)')).toBeVisible()
  await button('Go to dashboard').click()
  await expect(page).toHaveURL('/')
})

test('extraction and organizing off: archives stay as they are', async ({ page, fresh }) => {
  const { button, tab, addLinks, row } = ui(page)
  await createPassword(page, fresh)
  await button('Continue without accounts').click()
  await page.getByLabel('Download folder').fill(fresh.downloads)
  await page.getByRole('switch', { name: /Start added links/ }).click()
  await button('Save & continue').click()
  await page.getByRole('switch', { name: 'Extract automatically' }).click()
  await button('Save & continue').click()
  await expect(page.getByRole('switch', { name: 'Organize finished packages' })).not.toBeChecked()
  await button('Save & continue').click()
  await expect(page.locator('main').getByText('off', { exact: true })).toHaveCount(2)
  await button('Go to dashboard').click()

  const movie = 'Nosferatu.1922.German.720p.BluRay.x264-GRP'
  const file = await offer(fresh, `${movie}.7z`, packOne('x.7z', { [`${movie}.mkv`]: video() }))
  await addLinks(file.url)
  await tab('finished')
  await expect(row(movie)).toContainText('Finished', { timeout: 30_000 })
  expect(tree(fresh.downloads)).toEqual([`${movie}/${movie}.7z`])
})

test('a setup interrupted by a restart goes on at the same step', async ({ page, fresh }) => {
  const { button } = ui(page)
  await createPassword(page, fresh)
  await button('Continue without accounts').click()
  await expect(page.getByLabel('Download folder')).toBeVisible()
  await fresh.restart('SIGKILL')
  await page.goto('/')
  await expect(page).toHaveURL('/setup/downloads')
})

test('bad values are refused with a reason', async ({ page, fresh }) => {
  const { button } = ui(page)
  await createPassword(page, fresh)
  await page.goto('/setup/downloads')
  await page.getByLabel('Download folder').fill('relative/folder')
  await button('Save & continue').click()
  await expect(page.getByRole('alert')).toBeVisible()
  await expect(page).toHaveURL('/setup/downloads')

  await page.goto('/setup/organize')
  await page.getByRole('switch', { name: 'Organize finished packages' }).click()
  for (const [template, reason] of [
    ['{title', /\{/],
    ['{nope}', /nope/],
  ] as const) {
    await page.locator('#movie_template').fill(template)
    await button('Save & continue').click()
    await expect(page.getByRole('alert'), template).toHaveText(reason)
    await expect(page).toHaveURL('/setup/organize')
  }
})

test('the password can be set once, and not a short one', async ({ fresh }) => {
  const setup = (password: string) => fresh.request('POST', '/auth/setup', { setup_token: fresh.setupToken(), password })
  expect((await setup('short')).status).toBe(400)
  expect((await setup(PASSWORD)).status).toBe(204)
  expect((await setup('another password')).status).toBe(409)
  await fresh.restart()
  expect(fresh.log.match(/setup token/g), 'no new token after a restart').toHaveLength(1)
})

test('without the web UI and Click\'n\'Load, the API still works', async ({ page, fresh }) => {
  await fresh.setUp()
  fresh.env = { HOLSDIR_WEBUI_ENABLED: 'false', HOLSDIR_CLICKNLOAD_ENABLED: 'false' }
  await fresh.restart()
  expect((await page.goto('/'))!.status()).toBe(404)
  await expect(fetch(fresh.clicknload)).rejects.toThrow()
  expect(await fresh.packages()).toEqual([])
})

test('health check and password reset on the command line', async ({ page, fresh }) => {
  await fresh.setUp()
  const holsdir = (command: string, input = '') =>
    spawnSync('holsdir', [command], { input, encoding: 'utf8', env: { ...process.env, HOLSDIR_BIND: fresh.url.replace('http://', ''), HOLSDIR_DATA_DIR: fresh.data } })
  expect(holsdir('health').status).toBe(0)

  expect(holsdir('reset-password', 'new-password-1\nnew-password-2\n').status).not.toBe(0)
  expect(holsdir('reset-password', 'new-password-1\nnew-password-1\n').status).toBe(0)
  await page.goto('/')
  await page.getByLabel('Password').fill(PASSWORD)
  await page.getByRole('button', { name: 'Log in' }).click()
  await expect(page.getByRole('alert')).toBeVisible()
  await page.getByLabel('Password').fill('new-password-1')
  await page.getByRole('button', { name: 'Log in' }).click()
  await expect(page).toHaveURL('/')

  await fresh.stop()
  expect(holsdir('health').status).not.toBe(0)
})
