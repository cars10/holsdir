<script setup lang="ts">
import { computed, ref } from 'vue'
import { api, errorMessage, type Schemas } from '../api/client'
import { ago, bytes, duration, speed } from '../format'
import { barClass, packageState, packageSteps, stepNames, stepStyle, type Tone } from '../packageState'
import { useLive } from '../stores/live'
import { useBusy } from '../busy'
import HosterIcon from './HosterIcon.vue'
import Icon from './Icon.vue'

// organizeDefault/extractDefault: the global settings, for packages without their own choice.
// order: shows ↑/↓ to move the package in the download queue (the Unfinished tab).
const props = defineProps<{ pkg: Schemas['PackageView']; organizeDefault?: boolean; extractDefault?: boolean; order?: { up: boolean; down: boolean } }>()
const emit = defineEmits<{ move: [by: -1 | 1] }>()
const live = useLive()
// Every button here waits for its request: no second click while the first is on its way.
const { busy, run: act } = useBusy()
const open = ref(false)
const menu = ref<HTMLElement | null>(null)
const menuPos = ref({ top: 0, right: 0 })
// The action awaiting its second click; destructive ones need confirming.
const confirming = ref<string | null>(null)
const actionError = ref<string | null>(null)

const state = computed(() => packageState(props.pkg))
const steps = computed(() => packageSteps(props.pkg, props.pkg.organize ?? props.organizeDefault ?? false))
const total = computed(() => props.pkg.files.reduce((s, f) => s + (f.size ?? 0), 0))
const done = computed(() => props.pkg.files.reduce((s, f) => s + live.fileDone(f), 0))
const rate = computed(() => props.pkg.files.reduce((s, f) => s + (live.progress.get(f.id)?.speed ?? 0), 0))
const pct = computed(() => (total.value ? Math.min(100, (done.value / total.value) * 100) : 0))
const eta = computed(() => (rate.value ? (total.value - done.value) / rate.value : null))
const sizeKnown = computed(() => props.pkg.files.every((f) => f.size != null))
// One icon per hoster next to the name.
const hosters = computed(() => [...new Map(props.pkg.files.map((f) => [f.hoster, f])).values()])
// The line under the bar: progress while partly downloaded, otherwise just the size.
const meta = computed(() => {
  if (!sizeKnown.value) return bytes(done.value)
  if (!props.pkg.finished_at && done.value > 0) return `${pct.value.toFixed(0)}% · ${bytes(done.value)} / ${bytes(total.value)}`
  return bytes(total.value)
})
const toneText: Record<Tone, string> = { green: 'text-green', blue: 'text-blue', amber: 'text-amber', red: 'text-red', violet: 'text-violet', gray: 'text-muted' }
const canToggle = computed(() => !props.pkg.finished_at && props.pkg.files.some((f) => !['done', 'offline'].includes(f.status)))
const blocked = computed(() => props.pkg.archives.filter((a) => a.status === 'failed' || a.status === 'needs_password'))
const password = ref('')
const retryError = ref<string | null>(null)

const retry = () =>
  act('retry', async () => {
    retryError.value = null
    const { error } = await api.POST('/api/v1/packages/{id}/extract', {
      params: { path: { id: props.pkg.id } },
      body: { password: password.value || null },
    })
    if (error) retryError.value = errorMessage(error)
    else password.value = ''
  })

const archiveTone: Record<Schemas['ArchiveStatus'], Tone> = {
  pending: 'gray',
  extracting: 'violet',
  done: 'green',
  failed: 'red',
  needs_password: 'red',
}

const archiveNote: Record<Schemas['ArchiveStatus'], string> = {
  pending: 'waiting to extract',
  extracting: 'extracting',
  done: 'extracted',
  failed: 'extraction failed',
  needs_password: 'needs password',
}

// "x.part1.rar" / "x.7z.001" → "x": the set, not its first file.
const extracted = computed(() => props.pkg.archives.filter((a) => a.extracted_to))
const doneFiles = computed(() => props.pkg.files.filter((f) => f.status === 'done').length)
const offlineFiles = computed(() => props.pkg.files.filter((f) => f.status === 'offline').length)

function basename(path: string) {
  return path.split('/').pop() ?? path
}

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
  const via = f.route ? ` · via ${f.route}` : ''
  if (f.status === 'downloading' && p) return `${p.connections} conn · ${speed(p.speed)}${via}`
  if (f.status === 'waiting' && f.retry_at) return `retry in ${duration(f.retry_at - Date.now() / 1000)} · ${f.error ?? ''}`
  if (f.error) return f.error
  return f.status
}

const toggle = () =>
  act('toggle', () => api.POST(state.value.active ? '/api/v1/packages/{id}/pause' : '/api/v1/packages/{id}/resume', { params: { path: { id: props.pkg.id } } }))

// The popover sits in the top layer (the table card clips overflow), so place it under its button.
// beforetoggle, not toggle: toggle fires after the first paint, which flashed the menu at the corner.
function placeMenu(e: ToggleEvent) {
  if (e.newState !== 'open') return (confirming.value = null)
  const r = (e.target as HTMLElement).previousElementSibling!.getBoundingClientRect()
  menuPos.value = { top: r.bottom + 6, right: window.innerWidth - r.right }
}

// Anything on disk to throw away: some bytes in, or a file got past queued.
const started = computed(() => !props.pkg.staged && props.pkg.files.some((f) => live.fileDone(f) > 0 || !['queued', 'paused', 'offline'].includes(f.status)))

// Extract/Organize are settings until their step begins: the chip toggles them, as on staged packages.
const extracts = computed(() => props.pkg.extract ?? props.extractDefault ?? false)
const organizes = computed(() => props.pkg.organize ?? props.organizeDefault ?? false)
const toggles = computed<Record<string, { on: boolean; flip: () => Promise<unknown> } | undefined>>(() => {
  if (props.pkg.finished_at) return {}
  const id = { path: { id: props.pkg.id } }
  return {
    EX: props.pkg.archives.length ? undefined : { on: extracts.value, flip: () => act('EX', () => api.PATCH('/api/v1/packages/{id}', { params: id, body: { extract: !extracts.value } })) },
    ORG: props.pkg.organize_status ? undefined : { on: organizes.value, flip: () => act('ORG', () => api.PATCH('/api/v1/packages/{id}', { params: id, body: { organize: !organizes.value } })) },
  }
})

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
const removeArmed = ref(false)
function removeClick() {
  if (props.pkg.finished_at || removeArmed.value) return run('remove', false)
  removeArmed.value = true
  setTimeout(() => (removeArmed.value = false), 3000)
}

// One key for all of them: they all change the whole package, so only one runs at a time.
function run(key: string, danger: boolean) {
  if (danger && confirming.value !== key) return (confirming.value = key)
  menu.value?.hidePopover()
  return act('action', async () => {
    actionError.value = null
    const id = { path: { id: props.pkg.id } }
    const { error } =
      key === 'organize'
        ? await api.POST('/api/v1/packages/{id}/organize', { params: id })
        : key === 'extract-now'
        ? await api.POST('/api/v1/packages/{id}/extract', { params: id, body: { password: null } })
        : key === 'redownload' || key === 'reset'
        ? await api.POST('/api/v1/packages/{id}/redownload', { params: { ...id, query: { start: key === 'redownload' } } })
        : await api.DELETE('/api/v1/packages/{id}', { params: { ...id, query: { delete_files: key === 'delete' } } })
    if (error) actionError.value = errorMessage(error)
  })
}
</script>

<template>
  <div class="group border-b border-line transition-colors last:border-b-0 hover:bg-panel-2/60">
    <div class="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-5 px-5 py-3 md:grid-cols-[minmax(0,1fr)_96px_auto]">
      <button class="flex min-w-0 items-start gap-2 text-left" :aria-expanded="open" @click="open = !open">
        <svg class="mt-1 size-3.5 shrink-0 text-faint transition-transform" :class="{ 'rotate-90': open }" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4"><path d="M9 6l6 6-6 6" /></svg>
        <span class="min-w-0 flex-1">
          <span class="flex min-w-0 items-center gap-2">
            <span class="truncate font-semibold" :class="{ 'text-muted': pkg.finished_at && state.tone === 'green' }">{{ pkg.name }}</span>
            <HosterIcon v-for="h in hosters" :key="h.hoster" :url="h.url" :title="h.hoster" class="shrink-0" />
          </span>
          <!-- Finished packages need no bar: the status says it all. -->
          <span v-if="!pkg.finished_at" class="mt-1.5 block h-1 overflow-hidden rounded-xs bg-line">
            <span class="block h-full rounded-xs transition-[width] duration-500" :class="[barClass[state.tone], { stripes: rate > 0 }]" :style="{ width: `${pct}%` }" />
          </span>
          <span class="num mt-1 block truncate text-xs text-muted">
            <span class="inline-flex items-center gap-1 font-medium align-bottom" :class="toneText[state.tone]"><Icon v-if="pkg.finished_at && state.tone === 'green'" name="check" :size="12" />{{ state.label }}</span>
            · {{ meta }}
          </span>
        </span>
      </button>
      <!-- Speed and time left while bytes are moving; when it finished, once it has. -->
      <span class="num hidden text-right md:block">
        <template v-if="rate > 0">
          <span class="block">{{ speed(rate) }}</span>
          <span class="block text-xs text-muted">{{ duration(eta) }} left</span>
        </template>
        <span v-else-if="pkg.finished_at" class="text-xs text-muted" :title="new Date(pkg.finished_at * 1000).toLocaleString()">{{ ago(pkg.finished_at) }}</span>
      </span>
      <div class="flex justify-end gap-1.5">
        <template v-if="order">
          <!-- Reordering is occasional: only on hover/focus, so the row stays calm. -->
          <button class="btn h-[30px] w-[26px] px-0 text-muted opacity-0 group-hover:opacity-100 focus-visible:opacity-100" :disabled="!order.up" :aria-label="`Move ${pkg.name} up`" title="Download earlier" @click="emit('move', -1)"><Icon name="up" :size="14" /></button>
          <button class="btn h-[30px] w-[26px] px-0 text-muted opacity-0 group-hover:opacity-100 focus-visible:opacity-100" :disabled="!order.down" :aria-label="`Move ${pkg.name} down`" title="Download later" @click="emit('move', 1)"><Icon name="down" :size="14" /></button>
        </template>
        <button v-if="canToggle" class="btn h-[30px] px-2.5" :disabled="busy('toggle') || busy('action')" @click="toggle"><Icon :name="state.active ? 'pause' : 'play'" :size="13" />{{ state.active ? 'Pause' : 'Start' }}</button>
        <button
          class="btn h-[30px] px-0"
          :disabled="busy('action')"
          :class="removeArmed ? 'w-auto px-2 text-xs text-red' : 'w-[30px] text-muted'"
          :aria-label="removeArmed ? `Confirm removing ${pkg.name}` : `Remove ${pkg.name}`"
          :title="pkg.finished_at ? 'Remove from list (keeps files)' : 'Remove (deletes partial files)'"
          @click="removeClick"
        >
          <template v-if="removeArmed">Remove?</template><Icon v-else name="trash" :size="14" />
        </button>
        <button v-if="actions.some((a) => a.show)" class="btn h-[30px] w-[30px] px-0 text-muted" :disabled="busy('action')" :popovertarget="`menu-${pkg.id}`" :aria-label="`Actions for ${pkg.name}`">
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
      </div>
    </div>
    <div v-if="actionError" class="border-t border-line bg-red/5 px-5 py-2 pl-10 text-xs text-red">{{ actionError }}</div>
    <!-- The three steps, spelled out: the row itself only shows the current state. -->
    <div v-if="open" class="flex flex-wrap gap-x-4 gap-y-1.5 border-t border-line bg-panel-2 px-5 py-3 pl-10 text-xs text-muted">
      <span v-for="st in steps" :key="st.label" class="inline-flex items-center gap-1.5">
        <button
          v-if="toggles[st.label]"
          type="button"
          class="inline-flex h-[20px] items-center gap-1 rounded px-1.5 text-[11px] font-semibold"
          :class="toggles[st.label]!.on ? (st.label === 'EX' ? 'bg-violet/12 text-violet' : 'bg-accent/12 text-accent') : 'bg-panel text-muted ring-1 ring-line-2 ring-inset'"
          :aria-pressed="toggles[st.label]!.on"
          :disabled="busy(st.label)"
          :title="`Click to turn ${stepNames[st.label]?.toLowerCase()} ${toggles[st.label]!.on ? 'off' : 'on'} for this package`"
          @click="toggles[st.label]!.flip()"
        >
          <Icon :name="toggles[st.label]!.on ? 'check' : 'x'" :size="11" />{{ stepNames[st.label] }}
        </button>
        <span v-else class="inline-flex h-[20px] items-center gap-1 rounded px-1.5 text-[11px] font-semibold" :class="stepStyle[st.state].cls">
          <Icon v-if="stepStyle[st.state].icon" :name="stepStyle[st.state].icon!" :size="11" :class="{ 'motion-safe:animate-spin': st.state === 'running' }" />{{ stepNames[st.label] }}
        </span>
        {{ toggles[st.label] ? (toggles[st.label]!.on ? 'when downloaded' : 'off') : st.note }}
      </span>
    </div>
    <!-- What happened to the package: downloaded → extracted → organized. -->
    <dl v-if="open && (pkg.download_path || extracted.length || pkg.moves.length || pkg.organize_note)" class="grid grid-cols-[88px_minmax(0,1fr)] gap-x-4 gap-y-2 border-t border-line bg-panel-2 px-5 py-3 pl-10 text-[12.5px]">
      <template v-if="pkg.download_path">
        <dt class="caps pt-0.5">Downloaded</dt>
        <dd class="min-w-0">
          <div class="num truncate" :title="pkg.download_path">{{ pkg.download_path }}</div>
          <div class="text-xs text-muted">
            {{ bytes(total) }} · {{ doneFiles }} file{{ doneFiles === 1 ? '' : 's' }}<template v-if="offlineFiles"> · {{ offlineFiles }} offline</template>
            <span v-if="pkg.folder_removed" class="text-faint"> · folder deleted after organizing</span>
          </div>
        </dd>
      </template>
      <template v-if="extracted.length">
        <dt class="caps pt-0.5">Extracted</dt>
        <dd class="flex min-w-0 flex-col gap-1.5">
          <div v-for="a in extracted" :key="a.id" class="min-w-0">
            <div class="num truncate" :title="a.extracted_to!">{{ archiveName(a.first_part) }} → {{ a.extracted_to }}</div>
            <div class="text-xs text-muted">{{ bytes(a.extracted_bytes) }} in {{ a.extracted_files }} file{{ a.extracted_files === 1 ? '' : 's' }}</div>
          </div>
        </dd>
      </template>
      <template v-if="pkg.moves.length || pkg.organize_note">
        <dt class="caps pt-0.5">Organized</dt>
        <dd class="flex min-w-0 flex-col gap-1.5">
          <div v-for="(m, i) in pkg.moves" :key="i" class="min-w-0">
            <div class="num truncate" :title="m.target">{{ m.target }}</div>
            <div class="truncate text-xs text-muted" :title="m.source">
              {{ bytes(m.size) }} · from {{ basename(m.source) }}<span v-if="m.unsorted" class="text-amber"> · not recognised</span>
            </div>
          </div>
          <div v-if="pkg.organize_status === 'failed' || !pkg.moves.length" class="text-xs" :class="pkg.organize_status === 'failed' ? 'text-red' : 'text-muted'">
            {{ pkg.organize_note }}
          </div>
        </dd>
      </template>
    </dl>
    <form v-if="blocked.length" class="flex flex-wrap items-center gap-2 border-t border-line bg-red/5 px-5 py-3 pl-10" @submit.prevent="retry">
      <span class="text-xs text-red">{{ blocked[0]?.error }}</span>
      <div class="flex-1" />
      <input v-model="password" class="input num h-[30px] w-48" placeholder="archive password" autocomplete="off" />
      <button class="btn h-[30px] px-2.5" :disabled="busy('retry')">{{ busy('retry') ? 'Retrying…' : 'Retry extraction' }}</button>
      <span v-if="retryError" class="w-full text-xs text-red">{{ retryError }}</span>
    </form>
    <ul v-if="open" class="bg-panel-2">
      <li v-for="f in pkg.files" :key="f.id" class="grid grid-cols-[1fr_auto] items-center gap-x-4 gap-y-1 border-t border-line px-5 py-3 pl-10 text-[12.5px] md:grid-cols-[minmax(0,1fr)_200px_110px]">
        <div class="min-w-0">
          <div class="flex min-w-0 items-center gap-2">
            <HosterIcon :url="f.url" :title="f.hoster" />
            <span class="num truncate">{{ f.name }}</span>
            <a :href="f.url" target="_blank" rel="noopener noreferrer" class="shrink-0 rounded p-0.5 text-faint hover:text-accent" :title="f.url" :aria-label="`Open link for ${f.name}`" @click.stop><Icon name="external" :size="13" /></a>
          </div>
          <div class="truncate pl-[22px] text-xs" :class="f.error && f.status !== 'downloading' ? 'text-red' : 'text-muted'">{{ fileNote(f) }}</div>
        </div>
        <div class="col-span-2 h-1.5 overflow-hidden rounded-xs bg-line md:col-span-1">
          <div class="h-full rounded-xs" :class="barClass[fileTone[f.status]]" :style="{ width: `${filePct(f)}%` }" />
        </div>
        <span class="num hidden text-right text-muted md:block">{{ f.size != null ? bytes(f.size) : '–' }}</span>
      </li>
    </ul>
    <ul v-if="open && pkg.archives.length" class="bg-panel-2">
      <li v-for="a in pkg.archives" :key="a.id" class="grid grid-cols-[1fr_auto] items-center gap-x-4 gap-y-1 border-t border-line px-5 py-3 pl-10 text-[12.5px] md:grid-cols-[minmax(0,1fr)_200px_110px]">
        <div class="min-w-0">
          <div class="flex min-w-0 items-center gap-2" :title="a.first_part">
            <Icon name="archive" :size="14" class="shrink-0 text-violet" />
            <span class="num truncate">{{ '↳ '.repeat(a.depth) }}{{ archiveName(a.first_part) }}</span>
          </div>
          <div class="truncate pl-[22px] text-xs" :class="a.error ? 'text-red' : 'text-muted'">{{ a.error ?? archiveNote[a.status] }}</div>
        </div>
        <div class="col-span-2 h-1.5 overflow-hidden rounded-xs bg-line md:col-span-1">
          <div class="h-full rounded-xs" :class="barClass[archiveTone[a.status]]" :style="{ width: `${a.status === 'done' ? 100 : (live.archiveProgress.get(a.id) ?? 0)}%` }" />
        </div>
        <span class="hidden text-right text-xs text-muted md:block">archive</span>
      </li>
    </ul>
  </div>
</template>
