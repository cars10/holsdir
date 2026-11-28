<script setup lang="ts">
import { computed, ref } from 'vue'
import { api, errorMessage, type Schemas } from '../api/client'
import { bytes, duration, speed } from '../format'
import { barClass, packageState, packageSteps, stepNames, stepStyle, type Tone } from '../packageState'
import { useLive } from '../stores/live'
import HosterIcon from './HosterIcon.vue'
import Icon from './Icon.vue'

// organizeDefault: the global organize setting, for packages without their own choice.
// order: shows ↑/↓ to move the package in the download queue (the Unfinished tab).
const props = defineProps<{ pkg: Schemas['PackageView']; organizeDefault?: boolean; order?: { up: boolean; down: boolean } }>()
const emit = defineEmits<{ move: [by: -1 | 1] }>()
const live = useLive()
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
const canToggle = computed(() => !props.pkg.finished_at && props.pkg.files.some((f) => !['done', 'offline'].includes(f.status)))
const blocked = computed(() => props.pkg.archives.filter((a) => a.status === 'failed' || a.status === 'needs_password'))
const password = ref('')
const retryError = ref<string | null>(null)

async function retry() {
  retryError.value = null
  const { error } = await api.POST('/api/v1/packages/{id}/extract', {
    params: { path: { id: props.pkg.id } },
    body: { password: password.value || null },
  })
  if (error) retryError.value = errorMessage(error)
  else password.value = ''
}

const archiveTone: Record<Schemas['ArchiveStatus'], Tone> = {
  pending: 'gray',
  extracting: 'violet',
  done: 'green',
  failed: 'red',
  needs_password: 'red',
}

const archiveNote: Record<Schemas['ArchiveStatus'], string> = {
  pending: 'waiting to unpack',
  extracting: 'unpacking',
  done: 'unpacked',
  failed: 'unpacking failed',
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

async function toggle() {
  const path = state.value.active ? '/api/v1/packages/{id}/pause' : '/api/v1/packages/{id}/resume'
  await api.POST(path, { params: { path: { id: props.pkg.id } } })
}

// The popover sits in the top layer (the table card clips overflow), so place it under its button.
function placeMenu(e: ToggleEvent) {
  if (e.newState !== 'open') return (confirming.value = null)
  const r = (e.target as HTMLElement).previousElementSibling!.getBoundingClientRect()
  menuPos.value = { top: r.bottom + 6, right: window.innerWidth - r.right }
}

const actions = computed(() => [
  { key: 'redownload', label: 'Redownload', note: 'Delete files, start over', danger: true, show: !props.pkg.staged },
  { key: 'reset', label: 'Reset', note: 'Delete files, wait paused until started', danger: true, show: !props.pkg.staged },
  { key: 'remove', label: 'Remove from list', note: props.pkg.finished_at ? 'Keeps files on disk' : 'Partial files are deleted', danger: !props.pkg.finished_at, show: true },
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
    note: 'Unpack archives that were skipped',
    danger: false,
    show: !props.pkg.staged && !props.pkg.archives.length && props.pkg.files.some((f) => f.status === 'done'),
  },
  { key: 'extract-on', label: 'Extract archives', note: 'For this package, whatever the setting', danger: false, show: !props.pkg.finished_at && props.pkg.extract !== true },
  { key: 'extract-off', label: "Don't extract", note: 'For this package, whatever the setting', danger: false, show: !props.pkg.finished_at && props.pkg.extract !== false },
  { key: 'organize-on', label: 'Organize when finished', note: 'For this package, whatever the setting', danger: false, show: !props.pkg.finished_at && props.pkg.organize !== true },
  { key: 'organize-off', label: "Don't organize", note: 'For this package, whatever the setting', danger: false, show: !props.pkg.finished_at && props.pkg.organize !== false },
])

// Trash button: one click removes a finished package (files stay); an unfinished one asks first,
// since its partial files are deleted.
const removeArmed = ref(false)
function removeClick() {
  if (props.pkg.finished_at || removeArmed.value) return run('remove', false)
  removeArmed.value = true
  setTimeout(() => (removeArmed.value = false), 3000)
}

async function run(key: string, danger: boolean) {
  if (danger && confirming.value !== key) return (confirming.value = key)
  menu.value?.hidePopover()
  actionError.value = null
  const id = { path: { id: props.pkg.id } }
  const { error } =
    key === 'organize'
      ? await api.POST('/api/v1/packages/{id}/organize', { params: id })
      : key === 'organize-on' || key === 'organize-off'
      ? await api.PATCH('/api/v1/packages/{id}', { params: id, body: { organize: key === 'organize-on' } })
      : key === 'extract-now'
      ? await api.POST('/api/v1/packages/{id}/extract', { params: id, body: { password: null } })
      : key === 'extract-on' || key === 'extract-off'
      ? await api.PATCH('/api/v1/packages/{id}', { params: id, body: { extract: key === 'extract-on' } })
      : key === 'redownload' || key === 'reset'
      ? await api.POST('/api/v1/packages/{id}/redownload', { params: { ...id, query: { start: key === 'redownload' } } })
      : await api.DELETE('/api/v1/packages/{id}', { params: { ...id, query: { delete_files: key === 'delete' } } })
  if (error) actionError.value = errorMessage(error)
}
</script>

<template>
  <div class="border-b border-line transition-colors last:border-b-0 hover:bg-panel-2/60">
    <div class="grid grid-cols-[1fr_auto] items-center gap-x-4 gap-y-2 px-4 py-3 md:grid-cols-[minmax(0,1fr)_170px_200px_160px_90px_70px_211px]">
      <button class="flex min-w-0 items-center gap-2 text-left" :aria-expanded="open" @click="open = !open">
        <svg class="size-3.5 shrink-0 text-faint transition-transform" :class="{ 'rotate-90': open }" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4"><path d="M9 6l6 6-6 6" /></svg>
        <span class="min-w-0">
          <span class="block truncate font-semibold">{{ pkg.name }}</span>
          <span class="block truncate text-xs text-muted">{{ pkg.files.length }} file{{ pkg.files.length === 1 ? '' : 's' }} · {{ pkg.dir_name }}</span>
        </span>
      </button>
      <!-- Download, extract, organize: same three chips in every row. -->
      <span class="grid grid-cols-3 gap-1 md:order-none">
        <span
          v-for="st in steps"
          :key="st.label"
          class="inline-flex h-[22px] items-center justify-center gap-1 rounded px-1.5 text-[11px] font-semibold whitespace-nowrap"
          :class="stepStyle[st.state].cls"
          :title="`${stepNames[st.label]}: ${st.note}`"
        >
          <Icon v-if="stepStyle[st.state].icon === 'pause'" name="pause" :size="11" />
          <span v-else-if="stepStyle[st.state].icon" aria-hidden="true">{{ stepStyle[st.state].icon }}</span>{{ st.label }}
          <span class="sr-only">: {{ st.note }}</span>
        </span>
      </span>
      <div class="col-span-2 md:col-span-1">
        <div class="h-2 overflow-hidden rounded-sm bg-line"><div class="h-full rounded-sm transition-[width] duration-500" :class="[barClass[state.tone], { stripes: rate > 0 }]" :style="{ width: `${pct}%` }" /></div>
        <div class="num mt-1 text-[11px] text-muted">{{ sizeKnown ? `${pct.toFixed(0)}%` : '…' }}</div>
      </div>
      <span class="num hidden text-right whitespace-nowrap md:block">{{ sizeKnown ? `${bytes(done)} / ${bytes(total)}` : bytes(done) }}</span>
      <span class="num hidden text-right md:block">{{ speed(rate) }}</span>
      <span class="num hidden text-right text-muted md:block">{{ duration(eta) }}</span>
      <div class="col-span-2 flex justify-end gap-1.5 md:col-span-1">
        <template v-if="order">
          <button class="btn h-[30px] w-[26px] px-0 text-muted" :disabled="!order.up" :aria-label="`Move ${pkg.name} up`" title="Download earlier" @click="emit('move', -1)">↑</button>
          <button class="btn h-[30px] w-[26px] px-0 text-muted" :disabled="!order.down" :aria-label="`Move ${pkg.name} down`" title="Download later" @click="emit('move', 1)">↓</button>
        </template>
        <button v-if="canToggle" class="btn h-[30px] px-2.5" @click="toggle">{{ state.active ? 'Pause' : 'Start' }}</button>
        <button
          class="btn h-[30px] px-0"
          :class="removeArmed ? 'w-auto px-2 text-xs text-red' : 'w-[30px] text-muted'"
          :aria-label="removeArmed ? `Confirm removing ${pkg.name}` : `Remove ${pkg.name}`"
          :title="pkg.finished_at ? 'Remove from list (keeps files)' : 'Remove (deletes partial files)'"
          @click="removeClick"
        >
          <template v-if="removeArmed">Remove?</template><Icon v-else name="trash" :size="14" />
        </button>
        <button class="btn h-[30px] w-[30px] px-0 text-muted" :popovertarget="`menu-${pkg.id}`" :aria-label="`Actions for ${pkg.name}`">
          <Icon name="more" :size="16" />
        </button>
        <div
          :id="`menu-${pkg.id}`"
          ref="menu"
          popover
          class="m-0 w-60 rounded-lg border border-line-2 bg-panel p-1 text-text shadow-xl"
          :style="{ position: 'fixed', top: `${menuPos.top}px`, right: `${menuPos.right}px`, left: 'auto', bottom: 'auto' }"
          @toggle="placeMenu"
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
    <div v-if="actionError" class="border-t border-line bg-red/5 px-4 py-2 pl-10 text-xs text-red">{{ actionError }}</div>
    <!-- What happened to the package: downloaded → extracted → organized. -->
    <dl v-if="open && (pkg.download_path || extracted.length || pkg.moves.length || pkg.organize_note)" class="grid grid-cols-[88px_minmax(0,1fr)] gap-x-4 gap-y-2 border-t border-line bg-panel-2 px-4 py-3 pl-10 text-[12.5px]">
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
    <form v-if="blocked.length" class="flex flex-wrap items-center gap-2 border-t border-line bg-red/5 px-4 py-2.5 pl-10" @submit.prevent="retry">
      <span class="text-xs text-red">{{ blocked[0]?.error }}</span>
      <div class="flex-1" />
      <input v-model="password" class="input num h-[30px] w-48" placeholder="archive password" autocomplete="off" />
      <button class="btn h-[30px] px-2.5">Retry extraction</button>
      <span v-if="retryError" class="w-full text-xs text-red">{{ retryError }}</span>
    </form>
    <ul v-if="open" class="bg-panel-2">
      <li v-for="f in pkg.files" :key="f.id" class="grid grid-cols-[1fr_auto] items-center gap-x-4 gap-y-1 border-t border-line px-4 py-2.5 pl-10 text-[12.5px] md:grid-cols-[minmax(0,1fr)_200px_110px]">
        <div class="min-w-0">
          <div class="flex min-w-0 items-center gap-2">
            <HosterIcon :url="f.url" :title="f.hoster" />
            <span class="num truncate">{{ f.name }}</span>
            <a :href="f.url" target="_blank" rel="noopener noreferrer" class="shrink-0 rounded p-0.5 text-faint hover:text-accent" :title="f.url" :aria-label="`Open link for ${f.name}`" @click.stop><Icon name="external" :size="13" /></a>
          </div>
          <div class="truncate pl-[22px] text-xs" :class="f.error && f.status !== 'downloading' ? 'text-red' : 'text-muted'">{{ fileNote(f) }}</div>
        </div>
        <div class="col-span-2 h-1.5 overflow-hidden rounded-full bg-line md:col-span-1">
          <div class="h-full rounded-full" :class="barClass[fileTone[f.status]]" :style="{ width: `${filePct(f)}%` }" />
        </div>
        <span class="num hidden text-right text-muted md:block">{{ f.size != null ? bytes(f.size) : '–' }}</span>
      </li>
    </ul>
    <ul v-if="open && pkg.archives.length" class="bg-panel-2">
      <li v-for="a in pkg.archives" :key="a.id" class="grid grid-cols-[1fr_auto] items-center gap-x-4 gap-y-1 border-t border-line px-4 py-2.5 pl-10 text-[12.5px] md:grid-cols-[minmax(0,1fr)_200px_110px]">
        <div class="min-w-0">
          <div class="flex min-w-0 items-center gap-2" :title="a.first_part">
            <Icon name="archive" :size="14" class="shrink-0 text-violet" />
            <span class="num truncate">{{ '↳ '.repeat(a.depth) }}{{ archiveName(a.first_part) }}</span>
          </div>
          <div class="truncate pl-[22px] text-xs" :class="a.error ? 'text-red' : 'text-muted'">{{ a.error ?? archiveNote[a.status] }}</div>
        </div>
        <div class="col-span-2 h-1.5 overflow-hidden rounded-full bg-line md:col-span-1">
          <div class="h-full rounded-full" :class="barClass[archiveTone[a.status]]" :style="{ width: `${a.status === 'done' ? 100 : (live.archiveProgress.get(a.id) ?? 0)}%` }" />
        </div>
        <span class="hidden text-right text-xs text-muted md:block">archive</span>
      </li>
    </ul>
  </div>
</template>
