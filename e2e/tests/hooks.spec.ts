// The user's scripts on events.
import { existsSync, readFileSync } from 'node:fs'
import { bytes, packOne, video } from '../support/archives'
import { offer } from '../support/hosters'
import { expect, test, tree, ui, type Server } from '../support/holsdir'

const hook = (event: string, command: string, enabled = true) => ({ event, command, enabled })
const lines = (path: string) => (existsSync(path) ? readFileSync(path, 'utf8').trim().split('\n') : [])
const out = (server: Server) => `${server.data}/hooks.txt`

test('added in the settings, runs with the package’s details', async ({ page, server }) => {
  const { button } = ui(page)
  await page.goto('/settings/hooks')
  await button('Add hook').click()
  await page.getByPlaceholder('/scripts/notify.sh').fill(`echo "$HOLSDIR_EVENT|$HOLSDIR_PACKAGE_NAME|$HOLSDIR_PACKAGE_DIR|$PWD" > ${out(server)}; cat > ${out(server)}.json; echo said hello`)
  await button('Save').click()
  await expect(page.getByText('Saved', { exact: true })).toBeVisible()

  const name = `It's "quoted" $(touch ${server.data}/injected)`
  await server.add(name, [await offer(server, 'x.bin', bytes(100))])
  const p = await server.finished(name)
  await expect.poll(async () => (await server.messages()).some((m) => m.includes('said hello'))).toBe(true)
  const dir = `${server.downloads}/${p.dir_name}`
  expect(lines(out(server))).toEqual([`package_finished|${name}|${dir}|${dir}`])
  const event = JSON.parse(readFileSync(`${out(server)}.json`, 'utf8'))
  expect([event.event, event.package.id]).toEqual(['package_finished', p.id])
  expect(existsSync(`${server.data}/injected`), 'names are never run').toBe(false)
})

test('all events of a package', async ({ server }) => {
  await server.settings({ organize: true, hooks: [hook('*', `echo $HOLSDIR_EVENT >> ${out(server)}`)] })
  const name = 'Nosferatu.1922.720p.BluRay.x264-GRP'
  await server.add(name, [await offer(server, 'x.7z', packOne('x.7z', { [`${name}.mkv`]: video() }))])
  await server.organized(name)
  // Hooks run side by side, so the last one to start need not be the last to write.
  await expect.poll(() => lines(out(server))).toEqual(expect.arrayContaining(['package_finished', 'package_organized', 'queue_empty']))
  const events = lines(out(server))
  for (const e of ['links_added', 'package_queued', 'download_started', 'file_done', 'download_done', 'extraction_done', 'package_finished', 'queue_empty']) expect(events).toContain(e)
  expect(events.filter((e) => e === 'package_finished')).toHaveLength(1)
})

test('failing, hanging and disabled hooks change nothing for the download', async ({ page, server }) => {
  await server.settings({
    hook_timeout_secs: 1,
    hooks: [hook('package_finished', 'echo oh no >&2; exit 3'), hook('package_finished', 'sleep 60'), hook('package_finished', `touch ${server.data}/disabled`, false)],
  })
  await server.add('Fine', [await offer(server, 'x.bin', bytes(100))])
  await server.finished('Fine')
  await page.goto('/settings/logs')
  await expect(page.getByText(/exited 3: oh no/)).toBeVisible()
  await expect(page.getByText(/`sleep 60` .*(timed out|timeout|killed)/)).toBeVisible()
  expect(existsSync(`${server.data}/disabled`)).toBe(false)
  expect(tree(server.downloads)).toEqual(['Fine/x.bin'])
})

test('a failed package tells the reason', async ({ server }) => {
  await server.settings({ hooks: [hook('package_failed', `echo "$HOLSDIR_REASON" > ${out(server)}`)] })
  await server.add('Broken', [await offer(server, 'ok.bin', bytes(100)), await offer(server, 'gone.bin', bytes(100), { offline: true })])
  await expect.poll(() => lines(out(server)), { timeout: 20_000 }).toEqual([expect.stringMatching(/^files missing: /)])
})
