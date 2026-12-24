import { expect, test } from 'vitest'
import type { Schemas } from './api/client'
import { byHoster, onlineSummary, packageState, packageSteps, problems } from './packageState'
import { archive, file, pkg } from './testing'

type Status = Schemas['FileStatus']
const files = (...s: Status[]) => s.map((status, i) => file({ id: `${i}`, name: `${i}.rar`, status, error: status === 'failed' || status === 'waiting' ? 'why' : null }))
const archives = (...s: Schemas['ArchiveStatus'][]) => s.map((status, i) => archive({ id: `${i}`, status }))

test.each<[string, Partial<Schemas['PackageView']>]>([
  ['Downloading 1 · 1/3 done', { files: files('done', 'downloading', 'failed'), archives: archives('extracting') }],
  ['Extracting', { files: files('done', 'queued'), archives: archives('extracting', 'failed') }],
  ['Needs password', { files: files('done'), archives: archives('needs_password', 'failed') }],
  ['Extraction failed', { files: files('done'), archives: archives('failed') }],
  ['Waiting to extract', { files: files('done', 'offline'), archives: archives('pending') }],
  ['Queued', { files: files('done', 'queued'), archives: archives('pending') }],
  ['Waiting: why', { files: files('waiting', 'queued') }],
  ['Paused', { files: files('done', 'paused', 'failed') }],
  ['1 failed: why', { files: files('done', 'failed', 'offline') }],
  ['Incomplete', { files: files('done', 'offline') }],
  ['Finished', { files: files('done'), finished_at: 1 }],
  ['Finished, 1 missing', { files: files('done', 'offline'), finished_at: 1, organize_status: 'done' }],
  ['Organizing', { files: files('done'), finished_at: 1, organize_status: 'pending' }],
  ['Organize failed', { files: files('done'), finished_at: 1, organize_status: 'failed' }],
  ['Partly unsorted', { files: files('done'), finished_at: 1, organize_status: 'partial' }],
  ['Organized', { files: files('done'), finished_at: 1, organize_status: 'done' }],
])('status line: %s', (label, p) => {
  expect(packageState(pkg(p)).label).toBe(label)
})

test('problems: missing files only until the package is finished', () => {
  const p = pkg({ files: files('done', 'offline', 'failed'), archives: archives('needs_password') })
  expect(problems(p).map((x) => [x.kind, x.title])).toEqual([
    ['offline', '1 of 3 files offline'],
    ['failed', '1 of 3 files failed'],
    ['password', 'Archive needs a password'],
  ])
  expect(problems(p)[1]!.items).toEqual([{ id: '2', name: '2.rar', note: 'why' }])
  expect(problems({ ...p, finished_at: 1 }).map((x) => x.kind)).toEqual(['password'])
  expect(problems({ ...p, staged: true })).toEqual([])
})

test('steps: always download, extract, organize', () => {
  const states = (over: Partial<Schemas['PackageView']>) => packageSteps(pkg(over), true).map((s) => s.state)
  expect(states({ files: files('queued') })).toEqual(['skipped', 'skipped', 'skipped'])
  expect(states({ files: files('done', 'downloading'), archives: archives('organizing') })).toEqual(['running', 'done', 'running'])
  expect(states({ files: files('done'), archives: archives('done', 'failed') })).toEqual(['done', 'failed', 'skipped'])
  expect(states({ files: files('done', 'offline'), finished_at: 1, organize_status: 'partial' })).toEqual(['warn', 'skipped', 'warn'])
  expect(states({ files: files('failed') })[0]).toBe('failed')
})

test('files are grouped by hoster, biggest group first', () => {
  const p = pkg({ files: [file({ id: '1', hoster: 'a' }), file({ id: '2', hoster: 'b' }), file({ id: '3', hoster: 'b' })] })
  expect(byHoster(p).map((g) => g.map((f) => f.id))).toEqual([['2', '3'], ['1']])
})

test('link check summary', () => {
  const [on, off, unknown] = [file({ id: 'on', online: true }), file({ id: 'off', online: false }), file({ id: 'unknown' })]
  const text = (f: Schemas['FileView'][], checking: string[] = []) => onlineSummary(f, new Set(checking)).text
  expect(text([on, off, unknown], ['unknown'])).toBe('checking 2/3 · 1 offline')
  expect(text([on, off, unknown])).toBe('1/3 offline')
  expect(text([on, unknown])).toBe('1/2 online · 1 not checked')
  expect(text([on])).toBe('1/1 online')
})
