// Which account a file is downloaded with, and what happens when there is none.
import { bytes } from '../support/archives'
import { hosterAccount, offer, useAccount } from '../support/hosters'
import { expect, test, ui } from '../support/holsdir'

// Every test brings the accounts it is about.
test.use({ premium: false })

const status = async (server: { api<T>(m: string, p: string): Promise<T> }, id: string) =>
  (await server.api<{ id: string; status: string }[]>('GET', '/accounts')).find((a) => a.id === id)!.status

test('without an account the file fails; adding one starts it again', async ({ page, server }) => {
  const { tab, row, button } = ui(page)
  await server.add('Premium', [await offer(server, 'premium.bin', bytes(5000), { on: 'ddownload' })])
  await tab('attention')
  await expect(row('Premium')).toContainText('needs a premium account')

  const account = await hosterAccount('ddownload')
  await page.goto('/settings/accounts')
  await page.getByLabel('Service').selectOption({ label: 'DDownload' })
  await page.locator('#secret').fill(account.secret)
  await button('Add account').click()
  await expect(page.getByRole('alert')).toHaveText('Username is required')
  await page.locator('#login').fill(account.login)
  await button('Add account').click()
  await server.finished('Premium')
})

test('an expired account is not used', async ({ page, server }) => {
  const expired = await useAccount(server, '1fichier', { expires: '2020-01-01' })
  await page.goto('/settings/accounts')
  await expect(page.locator('.card')).toContainText('expired')
  const o = await offer(server, 'free.bin', bytes(5000))
  await server.add('Free', [o])
  await server.finished('Free')
  expect((await o.stats()).via).toEqual(['free'])
  // Paid again.
  await expired.set({ expires: '2099-01-01' })
  await page.getByRole('button', { name: 'Check', exact: true }).click()
  await expect.poll(() => status(server, expired.id)).toBe('ok')
})

test('a disabled account is not used', async ({ page, server }) => {
  const account = await useAccount(server, '1fichier')
  await page.goto('/settings/accounts')
  await page.getByRole('button', { name: 'Disable' }).click()
  await expect(page.getByRole('button', { name: 'Enable' })).toBeVisible()
  const [off, on] = [await offer(server, 'off.bin', bytes(5000)), await offer(server, 'on.bin', bytes(5000))]
  await server.add('Off', [off])
  await server.finished('Off')
  expect((await off.stats()).via).toEqual(['free'])
  await page.getByRole('button', { name: 'Enable' }).click()
  await expect(page.getByRole('button', { name: 'Disable' })).toBeVisible()
  await server.add('On', [on])
  await server.finished('On')
  expect((await on.stats()).via).toEqual([account.key])
})

test('a used up account waits, a second one takes over', async ({ page, server }) => {
  const { tab, row } = ui(page)
  const first = await useAccount(server, 'ddownload', { quota: true })
  await server.add('Quota', [await offer(server, 'quota.bin', bytes(5000), { on: 'ddownload' })])
  await tab('unfinished')
  await expect(row('Quota')).toContainText('no usable account right now')
  expect(await status(server, first.id)).toBe('unavailable')

  const second = await useAccount(server, 'ddownload')
  const o = await offer(server, 'other.bin', bytes(5000), { on: 'ddownload' })
  await server.add('Other', [o])
  await server.finished('Other')
  expect((await o.stats()).via).toEqual([second.key])
})

test('a file bigger than the traffic left waits', async ({ page, server }) => {
  const { tab, row } = ui(page)
  await useAccount(server, 'ddownload', { trafficMb: 0 })
  const o = await offer(server, 'big.bin', bytes(5000), { on: 'ddownload' })
  await server.add('Traffic', [o])
  await tab('unfinished')
  await expect(row('Traffic')).toContainText('waiting for account traffic')
  expect((await o.stats()).links).toBe(0)
})

test('a changed password: the account is marked, fixing it starts the file', async ({ page, server }) => {
  const { button } = ui(page)
  const account = await useAccount(server, 'ddownload')
  await account.set({ password: 'changed-at-the-hoster', session: null })
  await server.add('Changed', [await offer(server, 'changed.bin', bytes(5000), { on: 'ddownload' })])
  await expect.poll(() => status(server, account.id)).toBe('invalid')
  await page.goto('/settings/accounts')
  await expect(page.locator('.card')).toContainText('invalid')
  await button('Edit').click()
  await page.getByLabel('New password').fill('changed-at-the-hoster')
  await button('Save').click()
  await expect.poll(() => status(server, account.id)).toBe('ok')
  await server.finished('Changed')
})

test('a session the hoster ended is opened again', async ({ server }) => {
  const account = await useAccount(server, 'ddownload')
  for (const name of ['Before', 'After']) {
    await server.add(name, [await offer(server, `${name}.bin`, bytes(5000), { on: 'ddownload' })])
    await server.finished(name)
    await account.set({ session: null })
  }
  expect(await status(server, account.id)).toBe('ok')
})

test('free mode: one file at a time, after the countdown', async ({ page, server }) => {
  const { tab, row } = ui(page)
  const files = [await offer(server, 'a.bin', bytes(5000), { countdown: 4 }), await offer(server, 'b.bin', bytes(5000), { countdown: 4 })]
  await server.add('Countdown', files)
  await tab('unfinished')
  await expect(row('Countdown')).toContainText('Downloading 1')
  await server.until('Countdown', 'one of two', (p) => {
    expect(p.files.filter((f) => f.status === 'downloading').length).toBeLessThan(2)
    return !!p.finished_at
  }, 45_000)
})

test('free mode: the hoster’s limit is waited out, not hammered', async ({ page, server }) => {
  const { tab, row } = ui(page)
  const files = [await offer(server, 'a.bin', bytes(5000), { freeError: 'You must wait at least 30 minutes' }), await offer(server, 'b.bin', bytes(5000))]
  await server.add('Limit', files)
  await tab('unfinished')
  await expect(row('Limit')).toContainText('Waiting')
  await server.until('Limit', 'waits', (p) => p.files.some((f) => f.status === 'waiting'))
  await page.waitForTimeout(1500)
  expect((await files[1]!.stats()).links, 'the other link isn’t tried').toBe(0)
})

test('accounts never show their password', async ({ page, server }) => {
  const account = await useAccount(server, 'ddownload')
  const all = JSON.stringify(await server.api('GET', '/accounts')) + (await server.messages()).join('\n') + server.log
  expect(all).toContain(account.login)
  expect(all).not.toContain(account.secret)
  await page.goto('/settings/accounts')
  await expect(page.locator('.card')).toContainText(account.login)
  expect(await page.content()).not.toContain(account.secret)
})
