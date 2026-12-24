// Made-up API objects for the tests: only what a test cares about has to be spelled out.
import type { Schemas } from './api/client'

export const file = (over: Partial<Schemas['FileView']> = {}): Schemas['FileView'] => ({
  id: 'f', package_id: 'p', url: 'https://h/f', hoster: 'h', name: 'f.rar', size: 100, bytes_done: 0,
  status: 'queued', resumable: true, retries: 0, ...over,
})

export const archive = (over: Partial<Schemas['ArchiveView']> = {}): Schemas['ArchiveView'] => ({
  id: 'a', package_id: 'p', first_part: 'a.rar', depth: 0, status: 'pending', created_at: 0, ...over,
})

export const pkg = (over: Partial<Schemas['PackageView']> = {}): Schemas['PackageView'] => ({
  id: 'p', name: 'p', dir_name: 'p', priority: 0, created_at: 0, staged: false, folder_removed: false,
  moves: [], files: [], archives: [], ...over,
})
