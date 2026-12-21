import { reactive } from 'vue'
import type { IconName } from './components/Icon.vue'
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
  if (count('downloading')) return { label: `Downloading ${count('downloading')} · ${done}/${files.length} done`, tone: 'blue', active: true }
  if (archives.some((a) => a.status === 'extracting')) return { label: 'Extracting', tone: 'violet', active: true }
  if (archives.some((a) => a.status === 'organizing')) return { label: 'Organizing', tone: 'violet', active: true }
  if (archives.some((a) => a.status === 'needs_password')) return { label: 'Needs password', tone: 'red', active: false }
  if (archives.some((a) => a.status === 'failed')) return { label: 'Extraction failed', tone: 'red', active: false }
  if (archives.some((a) => a.status === 'pending') && files.every((f) => ['done', 'offline', 'failed'].includes(f.status)))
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
    }
    if (done < files.length) return { label: `Finished, ${files.length - done} missing`, tone: 'amber', active: false }
    switch (p.organize_status) {
      case 'done':
        return { label: 'Organized', tone: 'green', active: false }
    }
    return { label: 'Finished', tone: 'green', active: false }
  }
  if (count('waiting')) {
    const why = files.find((f) => f.status === 'waiting' && f.error)?.error
    return { label: why ? `Waiting: ${why}` : 'Waiting', tone: 'amber', active: true }
  }
  if (count('queued')) return { label: 'Queued', tone: 'gray', active: true }
  if (count('paused')) return { label: 'Paused', tone: 'gray', active: false }
  if (count('failed')) return { label: `${count('failed')} failed: ${files.find((f) => f.status === 'failed')!.error}`, tone: 'red', active: false }
  if (count('offline')) return { label: 'Incomplete', tone: 'red', active: false }
  return { label: 'Done', tone: 'green', active: false }
}

/** Something that needs the user. Missing files are fixed in the package's link rows, the rest in
 *  ProblemPanel. */
export interface Problem {
  kind: 'offline' | 'failed' | 'password' | 'extract' | 'organize'
  title: string
  hint?: string
  /** What it's about, with the reason where there is one. */
  items: { id: string; name: string; note?: string | null }[]
}

export function problems(p: Package): Problem[] {
  if (p.staged) return []
  const out: Problem[] = []
  const add = (kind: Problem['kind'], items: Problem['items'], title: string, hint?: string) => items.length && out.push({ kind, title, hint, items })
  const archives = (s: Schemas['ArchiveStatus']) => p.archives.filter((a) => a.status === s).map((a) => ({ id: a.id, name: a.first_part, note: s === 'failed' ? a.error : null }))
  // Finished without them: decided already.
  if (!p.finished_at) {
    const files = (s: Schemas['FileStatus']) => p.files.filter((f) => f.status === s).map((f) => ({ id: f.id, name: f.name, note: s === 'failed' ? f.error : null }))
    const of = (n: number) => `${n} of ${p.files.length} file${p.files.length === 1 ? '' : 's'}`
    const [offline, failed] = [files('offline'), files('failed')]
    add('offline', offline, `${of(offline.length)} offline`)
    add('failed', failed, `${of(failed.length)} failed`)
  }
  add('password', archives('needs_password'), 'Archive needs a password', 'None of the saved passwords works.')
  add('extract', archives('failed'), 'Extraction failed', p.finished_at ? 'Fix the cause and retry.' : 'Damaged? Open the package and redownload the broken part. Otherwise fix the cause and retry.')
  if (p.organize_status === 'failed') add('organize', [{ id: p.id, name: p.organize_note ?? 'unknown reason' }], 'Organizing failed', 'What could not be moved is still in the package folder. Fix the cause, then organize again.')
  return out
}

export type StepState = 'done' | 'running' | 'waiting' | 'paused' | 'warn' | 'failed' | 'skipped'

export interface Step {
  /** Short chip label; `stepNames` has the full word for the tooltip. */
  label: string
  state: StepState
  /** Shown on hover: what the state means for this package. */
  note: string
}

/** Download, extract, organize: always all three, so every row lines up. */
export function packageSteps(p: Package, organizeOn: boolean): Step[] {
  const count = (s: Schemas['FileStatus']) => p.files.filter((f) => f.status === s).length
  const done = count('done')
  let dl: Step
  if (p.finished_at) dl = count('offline') ? { label: 'DL', state: 'warn', note: `${count('offline')} link(s) offline` } : { label: 'DL', state: 'done', note: 'downloaded' }
  else if (count('downloading')) dl = { label: 'DL', state: 'running', note: `downloading ${count('downloading')}, ${done}/${p.files.length} done` }
  else if (count('waiting')) dl = { label: 'DL', state: 'waiting', note: 'waiting to retry' }
  else if (count('queued')) dl = { label: 'DL', state: 'skipped', note: `queued, ${done}/${p.files.length} done` }
  else if (count('paused')) dl = { label: 'DL', state: 'paused', note: 'paused' }
  else if (count('failed') && !done) dl = { label: 'DL', state: 'failed', note: 'nothing could be downloaded' }
  else dl = { label: 'DL', state: 'done', note: 'downloaded' }

  const a = p.archives
  const bad = a.find((x) => x.status === 'failed' || x.status === 'needs_password')
  let ex: Step
  if (bad) ex = { label: 'EX', state: 'failed', note: bad.error ?? (bad.status === 'needs_password' ? 'needs a password' : 'failed') }
  else if (a.some((x) => x.status === 'extracting')) ex = { label: 'EX', state: 'running', note: 'extracting' }
  else if (a.some((x) => x.status === 'pending')) ex = { label: 'EX', state: 'waiting', note: 'waiting to extract' }
  else if (a.length) ex = { label: 'EX', state: 'done', note: `${a.length} archive(s) extracted` }
  else ex = { label: 'EX', state: 'skipped', note: p.finished_at ? 'no archives' : 'nothing extracted yet' }

  const o = p.organize_status
  const moving = a.some((x) => x.status === 'organizing')
  const org: Step = moving
    ? { label: 'ORG', state: 'running', note: 'moving extracted files into the library' }
    : o === 'done'
      ? { label: 'ORG', state: 'done', note: p.organize_note ?? 'organized' }
      : o === 'partial'
        ? { label: 'ORG', state: 'warn', note: p.organize_note ?? 'some files not recognised' }
        : o === 'failed'
          ? { label: 'ORG', state: 'failed', note: p.organize_note ?? 'failed' }
          : o
            ? { label: 'ORG', state: 'running', note: 'organizing' }
            : { label: 'ORG', state: 'skipped', note: organizeOn ? 'after the download' : 'off for this package' }
  return [dl, ex, org]
}

export type PackageTab = 'links' | 'archives' | 'organized' | 'settings'
/** The open tab of each expanded package: outside the component, so it survives a remount. */
export const packageTab = reactive(new Map<string, PackageTab>())

export const stepNames: Record<string, string> = { DL: 'Download', EX: 'Extract', ORG: 'Organize' }

export const stepStyle: Record<StepState, { icon?: IconName; cls: string }> = {
  done: { icon: 'check', cls: 'bg-green/12 text-green' },
  running: { icon: 'refresh', cls: 'bg-blue/12 text-blue' },
  waiting: { icon: 'clock', cls: 'bg-amber/12 text-amber' },
  paused: { icon: 'pause', cls: 'bg-panel-2 text-muted ring-1 ring-line-2 ring-inset' },
  warn: { icon: 'alert', cls: 'bg-amber/12 text-amber' },
  failed: { icon: 'x', cls: 'bg-red/12 text-red' },
  skipped: { cls: 'text-faint ring-1 ring-line-2 ring-inset' },
}

export const barClass: Record<Tone, string> = {
  green: 'bg-green',
  blue: 'bg-blue',
  amber: 'bg-amber',
  red: 'bg-red',
  violet: 'bg-violet',
  gray: 'bg-faint',
}

/** A package's files grouped by hoster, biggest group first. */
export function byHoster(p: Package) {
  const groups = new Map<string, Schemas['FileView'][]>()
  for (const f of p.files) groups.set(f.hoster, [...(groups.get(f.hoster) ?? []), f])
  return [...groups.values()].sort((a, b) => b.length - a.length)
}

/** The Extract/Organize chips in an expanded package, staged or not. */
export const chip = 'inline-flex h-[24px] items-center gap-1 rounded-xs px-2.5 text-[11.5px] font-semibold'
export const chipOff = 'bg-panel-2 text-muted ring-1 ring-line-2 ring-inset'

/** What the link checks found, for a package's status line: staged ones, and unfinished ones in
 *  Downloads. `checking`: ids whose check runs right now. */
export function onlineSummary(files: Schemas['FileView'][], checking: Set<string>) {
  const n = files.length
  const off = files.filter((f) => f.online === false).length
  const pending = files.filter((f) => checking.has(f.id)).length
  const unchecked = files.filter((f) => f.online == null).length
  if (pending) return { text: `checking ${n - pending}/${n}${off ? ` · ${off} offline` : ''}`, cls: off ? 'text-red' : 'text-muted', dot: 'bg-faint animate-pulse' }
  if (off) return { text: `${off}/${n} offline`, cls: 'text-red', dot: 'bg-red' }
  if (unchecked) return { text: `${n - unchecked}/${n} online · ${unchecked} not checked`, cls: 'text-muted', dot: 'bg-faint' }
  return { text: `${n}/${n} online`, cls: 'text-green', dot: 'bg-green' }
}

/** One link's check result as a dot: its colour and tooltip. */
export function onlineDot(f: Schemas['FileView'], checking: Set<string>) {
  if (checking.has(f.id)) return { cls: 'bg-faint animate-pulse', title: 'checking…' }
  if (f.online === true) return { cls: 'bg-green', title: 'online' }
  if (f.online === false) return { cls: 'bg-red', title: 'offline' }
  return { cls: 'bg-faint', title: 'not checked' }
}
