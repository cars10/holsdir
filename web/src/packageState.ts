import type { Schemas } from './api/client'

type Package = Schemas['PackageView']

export type Tone = 'green' | 'blue' | 'amber' | 'red' | 'violet' | 'gray'

export interface PackageState {
  label: string
  tone: Tone
  active: boolean
}

/** One status line for a whole package, derived from its files. */
export function packageState(p: Package): PackageState {
  const files = p.files
  const count = (s: Schemas['FileStatus']) => files.filter((f) => f.status === s).length
  const done = count('done')
  const archives = p.archives
  if (count('downloading')) return { label: `Downloading ${done}/${files.length}`, tone: 'blue', active: true }
  if (archives.some((a) => a.status === 'extracting')) return { label: 'Extracting', tone: 'violet', active: true }
  if (archives.some((a) => a.status === 'needs_password')) return { label: 'Needs password', tone: 'red', active: false }
  if (archives.some((a) => a.status === 'failed')) return { label: 'Extraction failed', tone: 'red', active: false }
  if (archives.some((a) => a.status === 'pending') && files.every((f) => f.status === 'done' || f.status === 'offline'))
    return { label: 'Waiting to extract', tone: 'violet', active: true }
  if (p.finished_at) {
    switch (p.organize_status) {
      case 'pending':
      case 'running':
        return { label: 'Organizing', tone: 'violet', active: true }
      case 'failed':
        return { label: 'Organize failed', tone: 'red', active: false }
      case 'partial':
        return { label: 'Partly unsorted', tone: 'amber', active: false }
      case 'done':
        return { label: 'Organized', tone: 'green', active: false }
    }
    return { label: 'Finished', tone: 'green', active: false }
  }
  if (count('downloading')) return { label: `Downloading ${done}/${files.length}`, tone: 'blue', active: true }
  if (count('waiting')) return { label: 'Waiting', tone: 'amber', active: true }
  if (count('queued')) return { label: 'Queued', tone: 'gray', active: true }
  if (count('paused')) return { label: 'Paused', tone: 'gray', active: false }
  if (count('offline')) return { label: 'Offline', tone: 'red', active: false }
  if (count('failed')) return { label: 'Failed', tone: 'red', active: false }
  return { label: 'Done', tone: 'green', active: false }
}

export interface Badge {
  label: string
  tone: Tone
}

/** One badge per step a finished package went through (downloaded, extracted, organized);
 *  an unfinished one shows its live state. */
export function packageBadges(p: Package): Badge[] {
  if (!p.finished_at) return [packageState(p)]
  const offline = p.files.filter((f) => f.status === 'offline').length
  const out: Badge[] = [offline ? { label: `Downloaded · ${offline} offline`, tone: 'amber' } : { label: 'Downloaded', tone: 'green' }]
  const a = p.archives
  if (a.some((x) => x.status === 'needs_password')) out.push({ label: 'Needs password', tone: 'red' })
  else if (a.some((x) => x.status === 'failed')) out.push({ label: 'Extract failed', tone: 'red' })
  else if (a.some((x) => x.status === 'extracting' || x.status === 'pending')) out.push({ label: 'Extracting', tone: 'violet' })
  else if (a.length) out.push({ label: 'Extracted', tone: 'violet' })
  const organized: Partial<Record<NonNullable<Package['organize_status']>, Badge>> = {
    pending: { label: 'Organizing', tone: 'violet' },
    running: { label: 'Organizing', tone: 'violet' },
    done: { label: 'Organized', tone: 'green' },
    partial: { label: 'Partly unsorted', tone: 'amber' },
    failed: { label: 'Organize failed', tone: 'red' },
  }
  const o = p.organize_status && organized[p.organize_status]
  if (o) out.push(o)
  return out
}

export const toneClass: Record<Tone, string> = {
  green: 'text-accent bg-accent/12',
  blue: 'text-blue bg-blue/12',
  amber: 'text-amber bg-amber/12',
  red: 'text-red bg-red/12',
  violet: 'text-violet bg-violet/12',
  gray: 'text-muted bg-panel-2 ring-1 ring-line ring-inset',
}

export const barClass: Record<Tone, string> = {
  green: 'bg-accent',
  blue: 'bg-blue',
  amber: 'bg-amber',
  red: 'bg-red',
  violet: 'bg-violet',
  gray: 'bg-faint',
}
