<script lang="ts">
import { reactive } from 'vue'
// Outside the component: a package drops out of Unfinished for a moment between its last
// download and its archives showing up, and the remounted row would come back collapsed.
const opened = reactive(new Set<string>())
</script>

<script setup lang="ts">
import { computed, onUnmounted, ref } from 'vue'
import { api, errorMessage, type Schemas } from '../api/client'
import { ago, bytes, duration, speed } from '../format'
import { barClass, onlineSummary, packageState, type Tone } from '../packageState'
import { useLive } from '../stores/live'
import { useBusy } from '../busy'
import LinkName from './LinkName.vue'
import MidTruncate from './MidTruncate.vue'
import Icon from './Icon.vue'
import PackageItem from './PackageItem.vue'
import ProblemPanel from './ProblemPanel.vue'
import ReplaceLink from './ReplaceLink.vue'

// One package on Downloads and the dashboard, in the shell it shares with StagedPackage
// (PackageItem): progress bar and status, actions, and link rows with progress. order: shows ↑/↓ to move it in the download queue. flat: never expands.
// selectable: a checkbox for removing several at once (only useful with more than one package).
const props = defineProps<{ pkg: Schemas['PackageView']; order?: { up: boolean; down: boolean }; flat?: boolean; selectable?: boolean; selected?: boolean }>()
const emit = defineEmits<{ move: [by: -1 | 1]; 'update:selected': [value: boolean] }>()
const live = useLive()
// Every button here waits for its request: no second click while the first is on its way.
const { busy, run: act } = useBusy()
const open = computed({
  get: () => !props.flat && opened.has(props.pkg.id),
  set: (v) => (v ? opened.add(props.pkg.id) : opened.delete(props.pkg.id)),
})
const menu = ref<HTMLElement | null>(null)
const menuPos = ref({ top: 0, right: 0 })
// The action awaiting its second click; destructive ones need confirming.
const confirming = ref<string | null>(null)
const actionError = ref<string | null>(null)
const send = (key: string, request: () => Promise<{ error?: unknown }>) =>
  act(key, async () => {
    actionError.value = null
    const { error } = await request()
    if (error) actionError.value = errorMessage(error)
  })
// The button outside the menu that asks for its second click: what it does can't be taken back.
const armed = ref<string | null>(null)
let disarm: ReturnType<typeof setTimeout> | undefined
function confirmed(key: string, run: () => unknown) {
  clearTimeout(disarm)
  if (armed.value === key) {
    armed.value = null
    return run()
  }
  armed.value = key
  disarm = setTimeout(() => (armed.value = null), 3000)
}

const state = computed(() => {
  const s = packageState(props.pkg)
  return live.verifying(props.pkg.files) ? { ...s, label: 'Verifying' } : s
})
const total = computed(() => props.pkg.files.reduce((s, f) => s + (f.size ?? 0), 0))
const done = computed(() => props.pkg.files.reduce((s, f) => s + live.fileDone(f), 0))
const rate = computed(() => props.pkg.files.reduce((s, f) => s + (live.progress.get(f.id)?.speed ?? 0), 0))
const dlPct = computed(() => (total.value ? Math.min(100, (done.value / total.value) * 100) : 0))
// Once nothing is left to fetch, the bar follows the sets that extract (nested ones included). Before
// that it stays on the download, like DownloadBar: one set's progress says nothing about the package.
const toFetch = computed(() => props.pkg.files.some((f) => ['queued', 'downloading', 'waiting'].includes(f.status)))
const extracting = computed(() => props.pkg.archives.filter((a) => a.status === 'extracting'))
const exPct = computed(() => {
  const a = extracting.value
  return a.length && !toFetch.value ? a.reduce((s, x) => s + (live.archiveProgress.get(x.id) ?? 0), 0) / a.length : null
})
const pct = computed(() => exPct.value ?? dlPct.value)
const eta = computed(() => (rate.value ? (total.value - done.value) / rate.value : null))
// Dead links never get a size: the total is what can be downloaded.
const sizeKnown = computed(() => props.pkg.files.every((f) => f.size != null || f.status === 'offline'))
// The line under the bar, matching it: the running archive, progress while partly downloaded,
// otherwise just the size.
const meta = computed(() => {
  const ex = extracting.value[0]
  if (ex && exPct.value != null) {
    const all = props.pkg.archives
    const n = all.length > 1 ? ` (${all.indexOf(ex) + 1}/${all.length})` : ''
    return `${exPct.value.toFixed(0)}% · ${ex.depth ? 'nested ' : ''}${archiveName(basename(ex.first_part))}${n}`
  }
  if (!sizeKnown.value) return bytes(done.value)
  if (!props.pkg.finished_at && done.value > 0) return `${dlPct.value.toFixed(0)}% · ${bytes(done.value)} / ${bytes(total.value)}`
  return bytes(total.value)
})
// The link checks matter until the files are in: whether a link can still be downloaded.
const online = computed(() => (props.pkg.finished_at ? null : onlineSummary(props.pkg.files, live.checking)))
const toneText: Record<Tone, string> = { green: 'text-green', blue: 'text-blue', amber: 'text-amber', red: 'text-red', violet: 'text-violet', gray: 'text-muted' }
const canToggle = computed(() => !props.pkg.finished_at && props.pkg.files.some((f) => !['done', 'offline'].includes(f.status)))

const archiveTone: Record<Schemas['ArchiveStatus'], Tone> = {
  pending: 'gray',
  extracting: 'violet',
  organizing: 'violet',
  done: 'green',
  failed: 'red',
  needs_password: 'red',
}

const archiveNote: Record<Schemas['ArchiveStatus'], string> = {
  pending: 'waiting to extract',
  extracting: 'extracting',
  organizing: 'organizing',
  done: 'extracted',
  failed: 'extraction failed',
  needs_password: 'needs password',
}

const extracted = computed(() => props.pkg.archives.filter((a) => a.extracted_to))

function basename(path: string) {
  return path.split('/').pop() ?? path
}

// "x.part1.rar" / "x.7z.001" → "x": the set, not its first file.
function archiveName(first: string) {
  return first.replace(/(\.part0*1)?\.(rar|zip|7z)(\.0*1)?$/i, '').replace(/\.0*1$/, '')
}

const fileTone: Record<Schemas['FileStatus'], Tone> = {
  queued: 'gray',
  downloading: 'blue',
  waiting: 'amber',
  paused: 'gray',
  done: 'green',
  offline: 'red',
  failed: 'red',
}

function filePct(f: Schemas['FileView']) {
  return f.size ? Math.min(100, (live.fileDone(f) / f.size) * 100) : 0
}

function fileNote(f: Schemas['FileView']) {
  const p = live.progress.get(f.id)
  if (f.status === 'downloading' && p?.verifying) return 'verifying checksum'
  if (f.status === 'downloading' && p?.countdown) return `waiting for ${f.hoster} timer · ${duration(p.countdown)}`
  if (f.status === 'downloading' && p) return p.connections ? speed(p.speed) : 'getting download link'
  if (f.status === 'waiting' && f.retry_at) return `retry in ${duration(f.retry_at - Date.now() / 1000)} · ${f.error ?? ''}`
  if (f.error) return f.error
  return f.status
}

const noteClass = (f: Schemas['FileView']) => (f.error && f.status !== 'downloading' ? 'text-red' : 'text-muted')
function archiveText(a: Schemas['PackageView']['archives'][number]) {
  if (a.error) return a.error
  const pct = a.status === 'extracting' ? ` · ${(live.archiveProgress.get(a.id) ?? 0).toFixed(0)}%` : ''
  return `${archiveNote[a.status]}${pct}${a.depth ? ' · nested' : ''}`
}

// Per-link actions, only while downloading: a finished package is already extracted and moved.
const linkActions = computed(() => !props.pkg.finished_at)
type LinkAction = 'pause' | 'resume' | 'redownload' | 'remove'

function linkClick(f: Schemas['FileView'], action: LinkAction) {
  const params = { path: { id: f.id } }
  // One key per link: its actions all change the same file.
  const go = () =>
    send(`link:${f.id}`, () =>
      action === 'remove'
        ? api.DELETE('/api/v1/links/{id}', { params })
        : action === 'pause'
          ? api.POST('/api/v1/links/{id}/pause', { params })
          : action === 'resume'
            ? api.POST('/api/v1/links/{id}/resume', { params })
            : api.POST('/api/v1/links/{id}/redownload', { params }),
    )
  return action === 'redownload' || action === 'remove' ? confirmed(`${f.id}:${action}`, go) : go()
}

// --- Missing files: the same quick fixes as in a staged package.
const offline = computed(() => (props.pkg.finished_at ? [] : props.pkg.files.filter((f) => f.status === 'offline')))
const failed = computed(() => (props.pkg.finished_at ? [] : props.pkg.files.filter((f) => f.status === 'failed')))
const missing = computed(() => offline.value.length + failed.value.length)
// Nothing left to wait for: the package can finish with what is there.
const canFinish = computed(
  () =>
    missing.value > 0 &&
    missing.value < props.pkg.files.length &&
    props.pkg.files.every((f) => ['done', 'offline', 'failed'].includes(f.status)) &&
    !props.pkg.archives.some((a) => ['pending', 'extracting', 'organizing'].includes(a.status)),
)
/** The missing file getting a new link. */
const replacing = ref<string | null>(null)
const replaceable = (f: Schemas['FileView']) => linkActions.value && (f.status === 'offline' || f.status === 'failed')
function replaceOffline() {
  open.value = true
  replacing.value = offline.value[0]!.id
}
const checking = computed(() => props.pkg.files.some((f) => live.checking.has(f.id)))
const recheck = () => send('action', () => api.POST('/api/v1/packages/{id}/check', { params: { path: { id: props.pkg.id } } }))
const finish = () => send('action', () => api.POST('/api/v1/packages/{id}/finish', { params: { path: { id: props.pkg.id } } }))
const each = async (files: Schemas['FileView'][], request: (params: { path: { id: string } }) => Promise<{ error?: unknown }>) =>
  (await Promise.all(files.map((f) => request({ path: { id: f.id } })))).find((r) => r.error) ?? {}
// Not the package's resume: that would start paused links too.
const retryable = computed(() => (props.pkg.finished_at || props.pkg.staged ? [] : props.pkg.files.filter((f) => f.status === 'failed' || f.status === 'waiting')))
const retryLabel = computed(() => {
  const waiting = retryable.value.length - failed.value.length
  return [failed.value.length && `${failed.value.length} failed`, waiting && `${waiting} waiting`].filter(Boolean).join(', ')
})
const retryAll = () => send('action', () => each(retryable.value, (params) => api.POST('/api/v1/links/{id}/resume', { params })))
const removeOffline = () => send('action', () => each(offline.value, (params) => api.DELETE('/api/v1/links/{id}', { params })))
// Redownload and remove delete files the extractor may be reading right now.
const unpacking = computed(() => props.pkg.archives.some((a) => a.status === 'extracting' || a.status === 'organizing'))
const linkBlocked = (la: LinkAction) => unpacking.value && (la === 'redownload' || la === 'remove')

const linkTitles: Record<LinkAction, string> = { pause: 'Pause link', resume: 'Start link', redownload: 'Redownload link', remove: 'Remove link' }
const linkTitle = (f: Schemas['FileView'], la: LinkAction) => (la === 'resume' && f.status !== 'paused' ? 'Retry link now' : linkTitles[la])
const linkIcon: Record<LinkAction, 'pause' | 'play' | 'refresh' | 'trash'> = { pause: 'pause', resume: 'play', redownload: 'refresh', remove: 'trash' }
// Files and archives share the columns (name, status, bar, size, actions); the actions column
// only while links can change.
const rowGrid = computed(() =>
  linkActions.value
    ? 'grid-cols-[1fr_auto] md:grid-cols-[minmax(0,1fr)_minmax(0,180px)_120px_80px_112px]'
    : 'grid-cols-[1fr_auto] md:grid-cols-[minmax(0,1fr)_minmax(0,180px)_120px_80px]',
)
const canPause = (f: Schemas['FileView']) => ['queued', 'waiting', 'downloading'].includes(f.status)
const canResume = (f: Schemas['FileView']) => ['paused', 'failed', 'waiting'].includes(f.status)
// Only with bytes to throw away; without, a failed link is simply started again. A dead link has
// nothing to fetch; it's checked again or replaced.
const canRedownload = (f: Schemas['FileView']) => f.status !== 'offline' && live.fileDone(f) > 0

// While one asks for its second click, it's the only one: the confirm text needs the room.
function linkButtons(f: Schemas['FileView']): LinkAction[] {
  if (armed.value?.startsWith(`${f.id}:`)) return [armed.value.split(':')[1] as LinkAction]
  const all: [boolean, LinkAction][] = [[canPause(f), 'pause'], [canResume(f), 'resume'], [canRedownload(f), 'redownload'], [true, 'remove']]
  return all.filter(([show]) => show).map(([, a]) => a)
}

const toggle = () =>
  act('toggle', () => api.POST(state.value.active ? '/api/v1/packages/{id}/pause' : '/api/v1/packages/{id}/resume', { params: { path: { id: props.pkg.id } } }))

// The popover sits in the top layer (the table card clips overflow), so place it under its button.
// beforetoggle, not toggle: toggle fires after the first paint, which flashed the menu at the corner.
// While open it follows its button on scroll (capture: any scrolling container counts).
function placeMenu(e: ToggleEvent) {
  if (e.newState !== 'open') {
    removeEventListener('scroll', follow, true)
    return (confirming.value = null)
  }
  follow()
  addEventListener('scroll', follow, { capture: true, passive: true })
}
function follow() {
  const r = menu.value!.previousElementSibling!.getBoundingClientRect()
  menuPos.value = { top: r.bottom + 6, right: window.innerWidth - r.right }
}
onUnmounted(() => removeEventListener('scroll', follow, true))

// Anything on disk to throw away.
const started = computed(() => !props.pkg.staged && props.pkg.files.some((f) => live.fileDone(f) > 0))

const actions = computed(() => [
  { key: 'redownload', label: 'Redownload', note: 'Delete files, start over', danger: true, show: started.value },
  { key: 'reset', label: 'Reset', note: 'Delete files, wait paused until started', danger: true, show: started.value },
  { key: 'delete', label: 'Remove and delete files', note: 'Cannot be undone', danger: true, show: !!props.pkg.finished_at },
  {
    key: 'organize',
    label: props.pkg.organize_status ? 'Organize again' : 'Organize now',
    note: 'Rename and move into the media library',
    danger: false,
    show: !!props.pkg.finished_at && !['pending', 'running'].includes(props.pkg.organize_status ?? ''),
  },
  {
    key: 'extract-now',
    label: 'Extract now',
    note: 'Extract archives that were skipped',
    danger: false,
    show: !props.pkg.staged && !props.pkg.archives.length && props.pkg.files.some((f) => f.status === 'done'),
  },
])

// Trash button: one click removes a finished package (files stay); an unfinished one asks first,
// since its partial files are deleted.
const removeArmed = computed(() => armed.value === 'package')
const removeClick = () => (props.pkg.finished_at ? run('remove', false) : confirmed('package', () => run('remove', false)))

// Phones get ↑/↓, start/pause and remove in the menu instead: the hover-only buttons can't be
// reached by touch, and the rest would take room from the name.
function moveClick(by: -1 | 1) {
  menu.value?.hidePopover()
  emit('move', by)
}
function toggleClick() {
  menu.value?.hidePopover()
  toggle()
}

// One key for all of them: they all change the whole package, so only one runs at a time.
function run(key: string, danger: boolean) {
  if (danger && confirming.value !== key) return (confirming.value = key)
  menu.value?.hidePopover()
  const id = { path: { id: props.pkg.id } }
  return send('action', () =>
    key === 'organize'
      ? api.POST('/api/v1/packages/{id}/organize', { params: id })
      : key === 'extract-now'
        ? api.POST('/api/v1/packages/{id}/extract', { params: id, body: { password: null } })
        : key === 'redownload' || key === 'reset'
          ? api.POST('/api/v1/packages/{id}/redownload', { params: { ...id, query: { start: key === 'redownload' } } })
          : api.DELETE('/api/v1/packages/{id}', { params: { ...id, query: { delete_files: key === 'delete' } } }),
  )
}
</script>

<template>
  <PackageItem v-model:open="open" :pkg="pkg" :flat="flat" :selectable="selectable" :selected="selected" @update:selected="(on) => emit('update:selected', on)">
    <template #name><span class="truncate font-semibold" :class="{ 'text-muted': pkg.finished_at && state.tone === 'green' }" :title="pkg.name">{{ pkg.name }}</span></template>
    <!-- Finished packages need no bar: the status says it all. -->
    <span v-if="!pkg.finished_at" class="mt-1.5 block h-1 overflow-hidden rounded-xs bg-line">
      <span class="bar-fill block" :class="[barClass[state.tone], { stripes: rate > 0 || extracting.length }]" :style="{ width: `${pct}%` }" />
    </span>
    <span class="num mt-1 block truncate text-xs text-muted">
      <!-- Online and size first, like a staged package; the state last. -->
      <template v-if="online">
        <span class="inline-flex items-center gap-1.5 font-medium align-bottom" :class="online.cls"><span class="size-2 shrink-0 rounded-xs" :class="online.dot" />{{ online.text }}</span> ·
      </template>
      {{ meta }} ·
      <!-- Plain inline: a long reason is cut where the line ends, not dropped as a whole. -->
      <span class="font-medium" :class="toneText[state.tone]" :title="state.label"><Icon v-if="pkg.finished_at && state.tone === 'green'" name="check" :size="12" class="mr-1 inline align-[-2px]" />{{ state.label }}</span>
    </span>
    <!-- Speed and time left while bytes are moving; when it finished, once it has. -->
    <template #side>
      <span class="num hidden w-24 shrink-0 text-right md:block">
        <template v-if="rate > 0">
          <span class="block">{{ speed(rate) }}</span>
          <span class="block text-xs text-muted">{{ duration(eta) }} left</span>
        </template>
        <span v-else-if="pkg.finished_at" class="text-xs text-muted" :title="new Date(pkg.finished_at * 1000).toLocaleString()">{{ ago(pkg.finished_at) }}</span>
      </span>
    </template>
    <template #actions>
      <template v-if="order">
        <!-- Reordering is occasional: only on hover/focus, so the row stays calm. -->
        <button class="btn hidden h-[30px] w-[26px] px-0 text-muted opacity-0 group-hover:opacity-100 pointer-coarse:opacity-100 focus-visible:opacity-100 md:inline-flex" :disabled="!order.up" :aria-label="`Move ${pkg.name} up`" title="Download earlier" @click="emit('move', -1)"><Icon name="up" :size="14" /></button>
        <button class="btn hidden h-[30px] w-[26px] px-0 text-muted opacity-0 group-hover:opacity-100 pointer-coarse:opacity-100 focus-visible:opacity-100 md:inline-flex" :disabled="!order.down" :aria-label="`Move ${pkg.name} down`" title="Download later" @click="emit('move', 1)"><Icon name="down" :size="14" /></button>
      </template>
      <button
        v-if="canToggle"
        class="btn hidden h-[30px] px-2.5 md:inline-flex"
        :disabled="busy('toggle') || busy('action')"
        :aria-label="`${state.active ? 'Pause' : 'Start'} ${pkg.name}`"
        @click="toggle"
      >
        <Icon :name="state.active ? 'pause' : 'play'" :size="13" />{{ state.active ? 'Pause' : 'Start' }}
      </button>
      <button
        class="btn hidden h-[30px] px-0 md:inline-flex"
        :disabled="busy('action')"
        :class="removeArmed ? 'w-auto px-2 text-xs text-red' : 'w-[30px] text-muted'"
        :aria-label="removeArmed ? `Confirm removing ${pkg.name}` : `Remove ${pkg.name}`"
        :title="pkg.finished_at ? 'Remove from list (keeps files)' : 'Remove (deletes partial files)'"
        @click="removeClick"
      >
        <template v-if="removeArmed">Remove?</template><Icon v-else name="trash" :size="14" />
      </button>
      <button
        class="btn h-[30px] w-[30px] px-0 text-muted"
        :disabled="busy('action')"
        :popovertarget="`menu-${pkg.id}`"
        :aria-label="`Actions for ${pkg.name}`"
      >
        <Icon name="more" :size="16" />
      </button>
      <div
        :id="`menu-${pkg.id}`"
        ref="menu"
        popover
        class="m-0 w-60 rounded-lg border border-line-2 bg-panel p-1 text-text shadow-xl"
        :style="{ position: 'fixed', top: `${menuPos.top}px`, right: `${menuPos.right}px`, left: 'auto', bottom: 'auto' }"
        @beforetoggle="placeMenu"
      >
        <template v-if="order">
          <button class="flex w-full flex-col items-start rounded-md px-3 py-2 text-left hover:bg-panel-2 disabled:opacity-50 md:hidden" :disabled="!order.up" @click="moveClick(-1)">
            <span class="font-medium">Move up</span><span class="text-xs text-muted">Download earlier</span>
          </button>
          <button class="flex w-full flex-col items-start rounded-md px-3 py-2 text-left hover:bg-panel-2 disabled:opacity-50 md:hidden" :disabled="!order.down" @click="moveClick(1)">
            <span class="font-medium">Move down</span><span class="text-xs text-muted">Download later</span>
          </button>
        </template>
        <button v-if="canToggle" class="flex w-full flex-col items-start rounded-md px-3 py-2 text-left hover:bg-panel-2 disabled:opacity-50 md:hidden" :disabled="busy('toggle')" @click="toggleClick">
          <span class="font-medium">{{ state.active ? 'Pause' : 'Start' }}</span><span class="text-xs text-muted">{{ state.active ? 'Stop downloading for now' : 'Download now' }}</span>
        </button>
        <button
          class="flex w-full flex-col items-start rounded-md px-3 py-2 text-left hover:bg-panel-2 md:hidden"
          :class="confirming === 'remove' ? 'bg-red/10 text-red hover:bg-red/15' : ''"
          @click="run('remove', !pkg.finished_at)"
        >
          <span class="font-medium">{{ confirming === 'remove' ? 'Remove? Click to confirm' : 'Remove' }}</span>
          <span class="text-xs" :class="confirming === 'remove' ? 'text-red' : 'text-muted'">{{ pkg.finished_at ? 'From the list, files stay' : 'Deletes partial files' }}</span>
        </button>
        <RouterLink
          :to="{ name: 'settings', params: { section: 'logs' }, query: { package: pkg.id } }"
          class="flex w-full flex-col items-start rounded-md px-3 py-2 text-left hover:bg-panel-2"
          @click="menu?.hidePopover()"
        >
          <span class="font-medium">Show log</span><span class="text-xs text-muted">Everything that happened to it</span>
        </RouterLink>
        <template v-for="a in actions" :key="a.key">
          <button
            v-if="a.show"
            class="flex w-full flex-col items-start rounded-md px-3 py-2 text-left hover:bg-panel-2"
            :class="confirming === a.key ? 'bg-red/10 text-red hover:bg-red/15' : ''"
            @click="run(a.key, a.danger)"
          >
            <span class="font-medium">{{ confirming === a.key ? `${a.label}? Click to confirm` : a.label }}</span>
            <span class="text-xs" :class="confirming === a.key ? 'text-red' : 'text-muted'">{{ a.note }}</span>
          </button>
        </template>
      </div>
    </template>
    <template #below>
      <div v-if="actionError" class="border-t border-line bg-red/5 pkg-pad py-2 text-xs text-red">{{ actionError }}</div>
      <div v-if="missing || retryable.length" class="-mt-1 flex flex-wrap items-center gap-x-4 gap-y-1 pkg-pad pb-3">
        <button v-if="retryable.length" class="quick-btn" :disabled="busy('action')" @click="retryAll">Retry {{ retryLabel }}</button>
        <button v-if="offline.length" class="quick-btn" :disabled="busy('action') || checking" @click="recheck">{{ checking ? 'Checking…' : 'Check again' }}</button>
        <button v-if="offline.length" class="quick-btn" :disabled="busy('action') || checking" @click="replaceOffline">Replace {{ offline.length }} offline</button>
        <button v-if="offline.length" class="quick-btn" :class="{ 'text-red hover:text-red': armed === 'remove' }" :disabled="busy('action') || unpacking" @click="confirmed('remove', removeOffline)">Remove {{ offline.length }} offline{{ armed === 'remove' ? '? Click to confirm' : '' }}</button>
        <button v-if="canFinish" class="quick-btn" :class="{ 'text-red hover:text-red': armed === 'finish' }" :disabled="busy('action')" title="Keeps what is there. Single links can't be fixed afterwards." @click="confirmed('finish', finish)">Finish without {{ missing }} missing{{ armed === 'finish' ? '? Click to confirm' : '' }}</button>
      </div>
      <ProblemPanel :pkg="pkg" />
    </template>
    <template #results>
      <template v-if="extracted.length">
        <dt class="caps">Extracted</dt>
        <dd class="flex min-w-0 flex-col gap-1.5">
          <div v-for="a in extracted" :key="a.id" class="min-w-0">
            <MidTruncate class="num" :text="archiveName(a.first_part)" />
            <div class="flex min-w-0 text-xs text-muted">
              <span class="shrink-0 whitespace-pre">{{ bytes(a.extracted_bytes) }} in {{ a.extracted_files }} file{{ a.extracted_files === 1 ? '' : 's' }} → </span>
              <MidTruncate class="num" :text="a.extracted_to!" />
            </div>
          </div>
        </dd>
      </template>
      <template v-if="pkg.moves.length || pkg.organize_note">
        <dt class="caps">Organized</dt>
        <dd class="flex min-w-0 flex-col gap-1.5">
          <div v-for="(m, i) in pkg.moves" :key="i" class="min-w-0">
            <MidTruncate class="num" :text="m.target" :tail="Math.min(basename(m.target).length + 1, 40)" />
            <div class="flex min-w-0 text-xs text-muted">
              <span class="shrink-0 whitespace-pre">{{ bytes(m.size) }} · from </span>
              <MidTruncate :text="basename(m.source)" />
              <span v-if="m.unsorted" class="shrink-0 whitespace-pre text-amber"> · not recognised</span>
            </div>
          </div>
          <div v-if="pkg.organize_status === 'failed' || !pkg.moves.length" class="text-xs" :class="pkg.organize_status === 'failed' ? 'text-red' : 'text-muted'">
            {{ pkg.organize_note }}
          </div>
        </dd>
      </template>
    </template>
    <template #links>
      <ul>
        <li v-for="f in pkg.files" :key="f.id" class="group/link link-row grid items-center gap-x-4 gap-y-1" :class="rowGrid">
          <div class="min-w-0">
            <LinkName :file="f" :dot="!!online" />
            <div class="truncate text-xs md:hidden" :class="[noteClass(f), online ? 'pl-[36px]' : 'pl-[22px]']" :title="fileNote(f)">{{ fileNote(f) }}</div>
          </div>
          <span class="hidden truncate text-xs md:block" :class="noteClass(f)" :title="fileNote(f)">{{ fileNote(f) }}</span>
          <div class="order-2 col-span-2 h-1 overflow-hidden rounded-xs bg-line md:order-none md:col-span-1">
            <div class="bar-fill" :class="barClass[fileTone[f.status]]" :style="{ width: `${filePct(f)}%` }" />
          </div>
          <!-- As in a staged package: in place of the size. Phones have no size column, so it's
               with the actions there. -->
          <button v-if="replaceable(f)" class="hidden text-right font-medium text-accent hover:underline disabled:opacity-50 md:block" :disabled="live.checking.has(f.id)" :aria-label="`Replace link of ${f.name}`" @click="replacing = f.id">Replace</button>
          <span v-else class="num hidden text-right text-muted md:block">{{ f.size != null ? bytes(f.size) : '–' }}</span>
          <!-- Occasional actions: shown on hover/focus so the list stays calm; always on touch. -->
          <div v-if="linkActions" class="order-1 flex justify-end gap-1 md:order-none">
            <button v-if="replaceable(f)" class="px-2 font-medium text-accent disabled:opacity-50 md:hidden" :disabled="live.checking.has(f.id)" :aria-label="`Replace link of ${f.name}`" @click="replacing = f.id">Replace</button>
            <button
              v-for="la in linkButtons(f)"
              :key="la"
              class="btn h-[24px] px-0 text-muted"
              :class="armed === `${f.id}:${la}` ? 'w-auto px-2 text-xs text-red' : 'w-[24px] opacity-0 group-hover/link:opacity-100 pointer-coarse:opacity-100 focus-visible:opacity-100'"
              :disabled="busy(`link:${f.id}`) || linkBlocked(la)"
              :title="linkBlocked(la) ? `${linkTitle(f, la)}: not while extracting` : linkTitle(f, la)"
              :aria-label="`${linkTitle(f, la)}: ${f.name}`"
              @click="linkClick(f, la)"
            >
              <template v-if="armed === `${f.id}:${la}`">{{ la === 'remove' ? 'Remove?' : 'Redownload?' }}</template>
              <Icon v-else :name="linkIcon[la]" :size="13" />
            </button>
          </div>
          <ReplaceLink v-if="replacing === f.id && replaceable(f)" class="order-3 col-span-full max-w-2xl md:order-none" :file="f" @close="replacing = null" />
        </li>
        <li v-for="a in pkg.archives" :key="a.id" class="link-row grid items-center gap-x-4 gap-y-1" :class="rowGrid">
          <div class="min-w-0">
            <div class="flex min-w-0 items-center gap-2" :title="a.first_part">
              <Icon name="archive" :size="14" class="shrink-0 text-violet" />
              <MidTruncate class="num" :text="'↳ '.repeat(a.depth) + archiveName(a.first_part)" />
            </div>
            <div class="truncate pl-[22px] text-xs md:hidden" :class="a.error ? 'text-red' : 'text-muted'" :title="a.error ?? undefined">{{ archiveText(a) }}</div>
          </div>
          <span class="hidden truncate text-xs md:block" :class="a.error ? 'text-red' : 'text-muted'" :title="a.error ?? undefined">{{ archiveText(a) }}</span>
          <div class="col-span-2 h-1 overflow-hidden rounded-xs bg-line md:col-span-1">
            <div class="bar-fill" :class="barClass[archiveTone[a.status]]" :style="{ width: `${a.status === 'done' || a.status === 'organizing' ? 100 : (live.archiveProgress.get(a.id) ?? 0)}%` }" />
          </div>
          <span class="num hidden text-right text-xs text-muted md:block">archive</span>
          <span v-if="linkActions" class="hidden md:block" />
        </li>
      </ul>
    </template>
  </PackageItem>
</template>
