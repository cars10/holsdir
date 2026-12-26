import { tree, ui } from '../support/holsdir'
import { expect, gb, links, password, test, trafficLeft, useRealAccount } from './support'

test('the whole way: links in, video in the library', async ({ page, server }) => {
  const { row, button, addLinks, tab } = ui(page)
  const id = await useRealAccount(server)
  await server.settings({ organize: true })
  const before = await trafficLeft(server, id)

  await addLinks(links.join('\n'), { password })
  // The links are only ids: the names, and that they belong together, come from the site.
  await expect(page.getByText(`${links.length}/${links.length} online`)).toBeVisible({ timeout: 60_000 })
  const [p] = await server.packages()
  expect(p!.files).toHaveLength(links.length)
  await expect(row(p!.name)).toBeVisible()
  await button(`Start ${p!.name}`).click()
  await tab('unfinished')

  const from = Date.now()
  const downloaded = await server.until(p!.name, 'downloaded', (p) => p.files.every((f) => f.status === 'done'), 20 * 60_000)
  const size = downloaded.files.reduce((n, f) => n + f.size!, 0)
  console.log(`downloaded ${gb(size)} in ${Math.round((Date.now() - from) / 1000)} s`)
  // Or it waits for someone to fix it, for as long as the test may run.
  const unpacked = await server.until(p!.name, 'unpacked', (p) => p.archives.length > 0 && p.archives.every((a) => !['pending', 'extracting'].includes(a.status)), 10 * 60_000)
  expect(unpacked.archives.map((a) => a.error)).toEqual([null])
  const done = await server.organized(p!.name, 5 * 60_000)
  expect(done.organize_status, done.organize_note ?? '').toBe('done')
  expect(tree(server.media)).toEqual([expect.stringMatching(/^(Movies|Series)\/.*\.(mkv|mp4)$/)])
  expect(tree(server.downloads)).toEqual([])

  const cost = before - (await trafficLeft(server, id))
  console.log(`traffic used: ${gb(cost)}`)
  // DDownload counts a file in full once, however often it is asked for shortly after.
  expect(cost).toBeLessThan(size * 1.1)
})
