// Links in: pasted, from folders, containers and Click'n'Load; duplicates, dead ones, review.
import { existsSync, readFileSync } from 'node:fs'
import { bytes, clicknload, dlc, packOne } from '../support/archives'
import { folder, offer } from '../support/hosters'
import { expect, test, tree, ui } from '../support/holsdir'

const small = () => bytes(1000)

test('one paste becomes a package per archive, every link once', async ({ page, server }) => {
  const { addLinks, row, expand } = ui(page)
  const [a1, a2, b] = [await offer(server, 'Alpha.part1.rar', small()), await offer(server, 'Alpha.part2.rar', small()), await offer(server, 'Beta.zip', small(), { on: 'ddownload' })]
  await addLinks(`Mirror 1: ${a1.url} (and ${a2.url}).
    again <a href="${a1.url}">${a1.url}&af=123</a>
    ${b.url}/Beta.zip.html ${b.url}, https://www.ddl.to/${b.id}`)
  await expect(row('Alpha')).toContainText('2/2 online')
  await expect(row('Beta')).toContainText('1/1 online')
  await expand('Alpha')
  await expect(row('Alpha').getByRole('tab', { name: 'Links' })).toContainText('2')
  expect((await server.packages()).map((p) => [p.name, p.files.length]).sort()).toEqual([
    ['Alpha', 2],
    ['Beta', 1],
  ])
})

test('links that say nothing but an id are grouped by the names the hoster gives', async ({ page, server }) => {
  const { addLinks, row } = ui(page)
  const parts = await Promise.all([1, 2, 3].map((n) => offer(server, `Gamma.part${n}.rar`, small(), { on: 'ddownload' })))
  await addLinks(parts.map((o) => o.url).join('\n'))
  await expect(row('Gamma')).toContainText('3/3 online')
  expect((await server.packages()).map((p) => [p.name, p.files.length])).toEqual([['Gamma', 3]])
})

test('the same links added again get a folder of their own', async ({ page, server }) => {
  const { addLinks, button, tab } = ui(page)
  const content = small()
  const file = await offer(server, 'Twice.bin', content)
  await addLinks(file.url)
  await expect(button('Start Twice')).toBeVisible()
  await addLinks(file.url)
  await expect(button('Start Twice')).toHaveCount(2)
  await button('Start all').click()
  await tab('finished')
  await expect(button('Expand Twice')).toHaveCount(2, { timeout: 30_000 })
  expect(tree(server.downloads)).toEqual(['Twice (2)/Twice.bin', 'Twice/Twice.bin'])
  for (const f of tree(server.downloads)) expect(readFileSync(`${server.downloads}/${f}`).equals(content)).toBe(true)
})

test('a click too many adds nothing twice', async ({ page, server }) => {
  const file = await offer(server, 'Once.bin', small())
  await page.goto('/add')
  await page.locator('textarea').fill(file.url)
  await page.getByRole('button', { name: 'Add links', exact: true }).dblclick()
  await expect(ui(page).row('Once')).toContainText('1/1 online')
  expect(await server.packages()).toHaveLength(1)
})

test('a link that gives nothing is named, the rest is added', async ({ page, server }) => {
  const { addLinks, row, button } = ui(page)
  const good = await offer(server, 'Good.bin', small())
  await addLinks(`${good.url} https://1fichier.com/dir/doesnotexist`)
  await expect(page.getByRole('alert')).toContainText('1 link not added')
  await expect(page.getByRole('alert')).toContainText('https://1fichier.com/dir/doesnotexist')
  await expect(row('Good')).toContainText('1/1 online')
  await button('Dismiss').click()
  await expect(page.getByRole('alert')).toHaveCount(0)

  await page.locator('textarea').fill('no links in here')
  await expect(button('Add links')).toBeDisabled()
})

test('any other link is taken as a plain download', async ({ page, server }) => {
  const { addLinks, row, button } = ui(page)
  const content = small()
  const files = [await offer(server, 'Plain file.bin', content, { on: 'direct' }), await offer(server, 'gone.bin', content, { on: 'direct', offline: true })]
  await addLinks(`${files.map((o) => o.url).join(' ')} https://unreachable.example/x.bin`, { name: 'Direct' })
  await expect(row('Direct')).toContainText('1/3 offline')
  await button('Remove 1 offline').click()
  await expect(row('Direct')).toContainText('1/2 online · 1 not checked')
  await button('Start Direct').click()
  await server.until('Direct', 'one done, one tried again', (p) => p.files.some((f) => f.status === 'done') && p.files.some((f) => f.status === 'waiting'))
  expect(readFileSync(`${server.downloads}/Direct/Plain file.bin`).equals(content)).toBe(true)
})

test('dead links are shown, and replaced or removed before the start', async ({ page, server }) => {
  const { addLinks, row, button, expand } = ui(page)
  const [ok, dead, dead2, mirror] = [
    await offer(server, 'Set.part1.rar', small()),
    await offer(server, 'Set.part2.rar', small(), { offline: true }),
    await offer(server, 'Set.part3.rar', small(), { offline: true }),
    await offer(server, 'Set.part2.rar', small(), { on: 'ddownload' }),
  ]
  await addLinks([ok, dead, dead2].map((o) => o.url).join('\n'), { name: 'Set' })
  await expect(row('Set')).toContainText('2/3 offline')

  await expand('Set')
  await row('Set').getByRole('button', { name: /^Replace link of/ }).first().click()
  const field = page.getByPlaceholder('Paste a link to the same file')
  await field.fill('https://1fichier.com/dir/abcdef')
  await button('Replace').click()
  await expect(row('Set').getByRole('alert')).toHaveText("that's a folder; paste the link of the file itself")
  await field.fill(mirror.url)
  await button('Replace').click()
  await expect(row('Set')).toContainText('1/3 offline')
  await button('Remove 1 offline').click()
  await expect(row('Set')).toContainText('2/2 online')
})

test('a link that came back is found by checking again', async ({ page, server }) => {
  const { addLinks, row, button } = ui(page)
  const file = await offer(server, 'Back.bin', small(), { offline: true })
  await addLinks(file.url, { name: 'Back' })
  await expect(row('Back')).toContainText('1/1 offline')
  await file.set({ offline: false })
  await button('Check again').click()
  await expect(row('Back')).toContainText('1/1 online')
})

test('folders are listed; a protected one takes the password from the form', async ({ page, server }) => {
  const { addLinks, row } = ui(page)
  const files = [await offer(server, 'Folder.part1.rar', small()), await offer(server, 'Folder.part2.rar', small())]
  // One link is also pasted by itself.
  await addLinks(`${await folder(files)} ${files[0]!.url}`)
  await expect(row('Folder')).toContainText('2/2 online')

  const secret = await folder([await offer(server, 'Secret.zip', small())], 'folder-pw')
  await addLinks(secret, { password: 'wrong' })
  await expect(page.getByRole('alert')).toContainText('1 link not added')
  await addLinks(secret, { password: 'folder-pw' })
  await expect(row('Secret')).toContainText('1/1 online')
})

test('empty and missing folders say so', async ({ page }) => {
  const { addLinks } = ui(page)
  await addLinks(await folder([]))
  await expect(page.getByRole('alert')).toContainText('folder is empty')
  await addLinks('https://1fichier.com/dir/doesnotexist')
  await expect(page.getByRole('alert')).toHaveCount(1)
  await expect(page.getByRole('alert')).toContainText('doesnotexist')
})

test('a DLC container is decrypted into its packages', async ({ page, server }) => {
  const { row } = ui(page)
  const [s1, s2, extra] = [await offer(server, 's1.part1.rar', small()), await offer(server, 's1.part2.rar', small()), await offer(server, 'extra.zip', small())]
  await page.goto('/add')
  const pick = (name: string, buffer: Buffer) => page.locator('input[type=file]').setInputFiles({ name, mimeType: 'application/octet-stream', buffer })
  await pick('links.dlc', dlc({ 'Season 1': [s1.url, s2.url], Extras: [extra.url, await folder([])] }))
  await expect(row('Season 1')).toContainText('2/2 online')
  await expect(row('Extras')).toContainText('1/1 online')
  await expect(page.getByRole('alert')).toContainText('folder is empty')
  await page.getByRole('button', { name: 'Dismiss' }).click()

  await pick('notes.txt', Buffer.from('hello'))
  await expect(page.getByRole('alert')).toHaveText('notes.txt is not a .dlc container')
  await pick('broken.dlc', Buffer.from('not a container'))
  await expect(page.getByText('not a DLC container')).toBeVisible()
  // The key service refuses: its daily limit, usually.
  await pick('refused.dlc', Buffer.from('A'.repeat(64) + 'K'.repeat(88)))
  await expect(page.getByText('DLC key service rejected the container')).toBeVisible()
})

test("Click'n'Load waits for review, even with automatic start", async ({ page, server }) => {
  const { row, live } = ui(page)
  await server.settings({ auto_confirm: true })
  await live('/settings/system')
  const [plain, crypted] = [await offer(server, 'plain.rar', small()), await offer(server, 'crypted.rar', small())]
  const post = (path: string, fields: Record<string, string>) =>
    fetch(`${server.clicknload}${path}`, { method: 'POST', body: new URLSearchParams(fields) }).then(async (r) => [r.status, (await r.text()).trim().split(' ')[0]])

  expect(await (await fetch(`${server.clicknload}/jdcheck.js`)).text()).toContain('jdownloader=true')
  expect(await post('/flash/add', { urls: plain.url, package: 'Plain', passwords: 'cnl-pw' })).toEqual([200, 'success'])
  // An open page goes where the links are.
  await expect(page).toHaveURL('/add')
  await expect(row('Plain')).toContainText('1/1 online')

  expect(await post('/flash/addcrypted2', { ...clicknload([crypted.url]), package: 'Crypted' })).toEqual([200, 'success'])
  await expect(row('Crypted')).toContainText('1/1 online')
  expect(await post('/flash/addcrypted2', { crypted: 'AAAA', jk: 'nothing' })).toEqual([400, 'failed'])

  const p = await server.package('Plain')
  expect([p.staged, p.password]).toEqual([true, 'cnl-pw'])
  expect((await plain.stats()).downloads).toBe(0)
})

test('pasting anywhere opens the form with the links', async ({ page }) => {
  await page.goto('/downloads')
  await expect(page.getByText('Nothing left to download.')).toBeVisible()
  await page.evaluate(() => {
    const clipboardData = new DataTransfer()
    clipboardData.setData('text/plain', 'https://1fichier.com/?abcdefghij')
    document.body.dispatchEvent(new ClipboardEvent('paste', { clipboardData, bubbles: true }))
  })
  await expect(page).toHaveURL('/add')
  await expect(page.locator('textarea')).toHaveValue('https://1fichier.com/?abcdefghij')
})

test('review: rename, split, merge, remove, discard', async ({ page, server }) => {
  const { addLinks, row, button, expand } = ui(page)
  const mixed = [await offer(server, 'a.bin', small()), await offer(server, 'b.bin', small()), await offer(server, 'c.bin', small(), { on: 'ddownload' })]
  await addLinks(mixed.map((o) => o.url).join(' '), { name: 'Mixed' })
  await expect(row('Mixed')).toContainText('3/3 online')

  await button('Rename Mixed').click()
  await page.getByLabel('New name for Mixed').fill('Renamed')
  await page.keyboard.press('Enter')
  await expect(row('Renamed')).toBeVisible()

  await button('Split by hoster (2)').click()
  await expect(row('Renamed (ddownload)')).toContainText('1/1 online')
  await expand('Renamed')
  await page.getByLabel('Select b.bin').check()
  await button('Split into new package').click()
  await expect(row('Renamed (2)')).toContainText('1/1 online')

  await page.getByLabel('Select all staged packages').check()
  await button('Merge 3 packages').click()
  await expect.poll(async () => (await server.packages()).map((p) => p.files.length)).toEqual([3])

  const [merged] = await server.packages()
  if (await button(`Expand ${merged!.name}`).isVisible()) await expand(merged!.name)
  await row(merged!.name).getByText('a.bin').hover()
  await button('Remove a.bin').click()
  await expect(row(merged!.name)).toContainText('2/2 online')
  await button(`Discard ${merged!.name}`).click()
  await expect(page.getByText('Added links are checked and grouped here for review.')).toBeVisible()
  expect(await server.packages()).toEqual([])
  expect(existsSync(server.downloads) ? tree(server.downloads) : []).toEqual([])
})

test('added paused, started later', async ({ page, server }) => {
  const { addLinks, row, button, tab } = ui(page)
  const file = await offer(server, 'Later.bin', small())
  await addLinks(file.url)
  await expect(row('Later')).toContainText('1/1 online')
  await button('Add').click()
  await tab('unfinished')
  await expect(row('Later')).toContainText('Paused')
  expect((await file.stats()).downloads).toBe(0)
  await button('Start 1 paused').click()
  await server.finished('Later')
})

test('names from a hoster never leave the package folder', async ({ server }) => {
  const evil = await offer(server, '../../../evil.bin', small())
  const dots = await offer(server, '..', small())
  await server.add('../../outside', [evil, dots])
  const [p] = await server.packages()
  await server.finished(p!.name)
  const files = tree(server.downloads)
  expect(files).toHaveLength(2)
  for (const f of files) expect(f.split('/')).toHaveLength(2)
  for (const dir of ['/holsdir', '/holsdir/downloads', '/']) expect(existsSync(`${dir}/evil.bin`), dir).toBe(false)
})

test('extracting can be left out for one package, and done later', async ({ page, server }) => {
  const { button, row, menu, tab } = ui(page)
  const file = await offer(server, 'Kept.7z', packOne('Kept.7z', { 'inside.txt': 'hello' }))
  await page.goto('/add')
  await expect(page.getByLabel('Extract archives')).toBeChecked()
  await page.getByLabel('Extract archives').uncheck()
  await page.getByLabel(/Start immediately/).check()
  await page.locator('textarea').fill(file.url)
  await button('Add links').click()
  await server.finished('Kept')
  expect(tree(server.downloads)).toEqual(['Kept/Kept.7z'])

  await tab('finished')
  await expect(row('Kept')).toBeVisible()
  await menu('Kept', 'Extract now')
  await expect.poll(() => tree(server.downloads)).toEqual(['Kept/inside.txt'])
})
