<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { api, errorMessage, type Schemas } from '../api/client'
import Icon from '../components/Icon.vue'
import { useLive } from '../stores/live'

type Entry = Schemas['LogEntry']
type Level = Schemas['LogLevel']

const PAGE = 200
const route = useRoute()
const router = useRouter()
const live = useLive()

// The filters live in the query, so a package can link to its own log and a reload keeps them.
const levels = [
  { key: 'all', label: 'All', levels: '' },
  { key: 'problems', label: 'Problems', levels: 'warn,error' },
  { key: 'errors', label: 'Errors', levels: 'error' },
  { key: 'hooks', label: 'Hooks', levels: 'hook' },
] as const
type LevelKey = (typeof levels)[number]['key']
const query = (k: string) => (typeof route.query[k] === 'string' ? (route.query[k] as string) : '')
const packageId = computed(() => query('package') || null)
const level = computed<LevelKey>(() => (levels.some((l) => l.key === query('level')) ? (query('level') as LevelKey) : 'all'))
const search = ref(query('q'))

function setQuery(patch: Record<string, string | null>) {
  const next: Record<string, string> = {}
  for (const [k, v] of Object.entries({ ...route.query, ...patch })) if (typeof v === 'string' && v) next[k] = v
  router.replace({ query: next })
}

let typing: ReturnType<typeof setTimeout> | undefined
watch(search, (q) => {
  clearTimeout(typing)
  typing = setTimeout(() => setQuery({ q: q.trim() || null }), 300)
})

const entries = ref<Entry[]>([])
const loading = ref(false)
const more = ref(false)
const error = ref<string | null>(null)
// Answers to an older filter are dropped: typing fires requests faster than they come back.
let generation = 0

function params(extra: { before?: number; after?: number; limit?: number } = {}) {
  const q = query('q')
  const lv = levels.find((l) => l.key === level.value)!.levels
  return {
    ...(packageId.value ? { package: packageId.value } : {}),
    ...(q ? { q } : {}),
    ...(lv ? { level: lv } : {}),
    limit: PAGE,
    ...extra,
  }
}

async function fetchPage(extra: Parameters<typeof params>[0] = {}) {
  const { data, error: err } = await api.GET('/api/v1/log', { params: { query: params(extra) } })
  if (err) throw new Error(errorMessage(err))
  return data ?? []
}

async function reload() {
  const gen = ++generation
  loading.value = true
  try {
    const page = await fetchPage()
    if (gen !== generation) return
    entries.value = page
    more.value = page.length === PAGE
    error.value = null
  } catch (e) {
    if (gen === generation) error.value = (e as Error).message
  } finally {
    if (gen === generation) loading.value = false
  }
}

async function loadOlder() {
  const last = entries.value[entries.value.length - 1]
  if (!last) return
  const gen = generation
  loading.value = true
  try {
    const page = await fetchPage({ before: last.id })
    if (gen !== generation) return
    entries.value = [...entries.value, ...page]
    more.value = page.length === PAGE
  } catch (e) {
    error.value = (e as Error).message
  } finally {
    loading.value = false
  }
}

// New entries only; a full page means we fell behind, so start over.
async function poll() {
  if (loading.value) return
  const newest = entries.value[0]
  if (!newest) return reload()
  const gen = generation
  try {
    const page = await fetchPage({ after: newest.id })
    if (gen !== generation || !page.length) return
    if (page.length === PAGE) return reload()
    entries.value = [...page, ...entries.value]
  } catch {
    // The next poll tries again; a lost connection shows elsewhere.
  }
}

watch(() => [route.query.package, route.query.level, route.query.q], reload)
let timer: ReturnType<typeof setInterval> | undefined
onMounted(() => {
  reload()
  timer = setInterval(poll, 5000)
})
onUnmounted(() => {
  clearInterval(timer)
  clearTimeout(typing)
})

function packageName(e: Pick<Entry, 'package_id' | 'package_name'>) {
  if (!e.package_id) return null
  return e.package_name ?? live.packages.get(e.package_id)?.name ?? 'removed package'
}
const filteredName = computed(() => {
  if (!packageId.value) return null
  const e = entries.value.find((x) => x.package_id === packageId.value)
  return e ? packageName(e) : (live.packages.get(packageId.value)?.name ?? 'package')
})

// Grouped by day: the time column then only needs the time.
const days = computed(() => {
  const out: { label: string; entries: Entry[] }[] = []
  for (const e of entries.value) {
    const label = dayLabel(e.ts)
    if (out[out.length - 1]?.label !== label) out.push({ label, entries: [] })
    out[out.length - 1]!.entries.push(e)
  }
  return out
})
function dayLabel(ts: number) {
  const d = new Date(ts * 1000)
  const today = new Date()
  const yesterday = new Date(today.getTime() - 86400_000)
  const date = d.toLocaleDateString(undefined, { weekday: 'short', day: 'numeric', month: 'short', year: 'numeric' })
  if (d.toDateString() === today.toDateString()) return `Today · ${date}`
  if (d.toDateString() === yesterday.toDateString()) return `Yesterday · ${date}`
  return date
}
function time(ts: number) {
  return new Date(ts * 1000).toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit', second: '2-digit' })
}

const tone: Record<Level, { bar: string; text: string; label: string }> = {
  error: { bar: 'bg-red', text: 'text-red', label: 'error' },
  warn: { bar: 'bg-amber', text: 'text-amber', label: 'warning' },
  hook: { bar: 'bg-violet', text: 'text-violet', label: 'hook' },
  info: { bar: 'bg-transparent', text: 'text-muted', label: '' },
}

// The search term, marked in the message.
function parts(message: string) {
  const q = query('q')
  if (!q) return [{ text: message, hit: false }]
  const out: { text: string; hit: boolean }[] = []
  const lower = message.toLowerCase()
  const needle = q.toLowerCase()
  let at = 0
  for (let i = lower.indexOf(needle); i !== -1; i = lower.indexOf(needle, at)) {
    if (i > at) out.push({ text: message.slice(at, i), hit: false })
    out.push({ text: message.slice(i, i + needle.length), hit: true })
    at = i + needle.length
  }
  if (at < message.length) out.push({ text: message.slice(at), hit: false })
  return out
}

// shortcut: the API caps a request at 1000 entries; add a streaming export endpoint if logs need to go further back.
async function download() {
  const data = await fetchPage({ limit: 1000 }).catch(() => [])
  const lines = data
    .slice()
    .reverse()
    .map((e) => [new Date(e.ts * 1000).toISOString(), e.level, packageName(e) ?? '-', e.message.replace(/\n/g, '\n\t')].join('\t'))
  const a = document.createElement('a')
  a.href = URL.createObjectURL(new Blob([lines.join('\n') + '\n'], { type: 'text/plain' }))
  a.download = `holsdir-log-${new Date().toISOString().slice(0, 10)}.txt`
  a.click()
  URL.revokeObjectURL(a.href)
}
</script>

<template>
  <div class="card overflow-hidden">
    <div class="card-head gap-3">
      <span class="font-semibold">Log <span class="hidden font-normal text-muted sm:inline">· downloads, extraction, organizing, actions and hooks</span></span>
      <div class="flex-1" />
      <button class="btn h-[30px] px-2.5" :disabled="!entries.length" title="Up to 1000 entries matching the filters" @click="download">
        <Icon name="downloads" :size="14" />Download
      </button>
    </div>

    <div class="flex flex-wrap items-center gap-2 border-t border-line px-4 py-3 sm:px-5">
      <input v-model="search" type="search" class="input num h-[34px] min-w-0 flex-1 basis-56 text-[13px]" placeholder="Search messages, file names, paths, packages…" aria-label="Search the log" />
      <div class="no-scrollbar flex max-w-full overflow-x-auto rounded-md border border-line bg-panel p-0.5" role="tablist" aria-label="Level">
        <button
          v-for="l in levels"
          :key="l.key"
          role="tab"
          :aria-selected="level === l.key"
          class="focus-inset inline-flex h-[28px] shrink-0 items-center rounded-[3px] px-3 font-medium transition-colors duration-100"
          :class="level === l.key ? 'bg-panel-2 text-text shadow-[inset_0_-2px_0_var(--accent)]' : 'text-muted hover:text-text'"
          @click="setQuery({ level: l.key === 'all' ? null : l.key })"
        >
          {{ l.label }}
        </button>
      </div>
    </div>

    <div v-if="packageId" class="flex items-start gap-3 border-t border-line bg-accent/5 px-4 py-2.5 sm:px-5">
      <div class="min-w-0 flex-1">
        <div class="caps">Package</div>
        <div class="num text-[13px] [overflow-wrap:anywhere]">{{ filteredName }}</div>
      </div>
      <button class="btn h-[30px] shrink-0 px-2.5" @click="setQuery({ package: null })"><Icon name="x" :size="14" />All packages</button>
    </div>

    <div v-if="error" class="border-t border-line bg-red/5 px-5 py-2 text-xs text-red">{{ error }}</div>

    <template v-for="d in days" :key="d.label">
      <div class="caps border-t border-line bg-panel-2 px-4 py-1.5 sm:px-5">{{ d.label }}</div>
      <div v-for="e in d.entries" :key="e.id" class="relative grid grid-cols-[4.75rem_minmax(0,1fr)] gap-x-3 border-t border-line px-4 py-2 text-[12.5px] sm:px-5">
        <span class="absolute inset-y-0 left-0 w-[3px]" :class="tone[e.level].bar" aria-hidden="true" />
        <span class="num pt-px text-faint" :title="new Date(e.ts * 1000).toLocaleString()">{{ time(e.ts) }}</span>
        <div class="min-w-0">
          <div class="num leading-relaxed whitespace-pre-wrap [overflow-wrap:anywhere]">
            <span v-if="tone[e.level].label" class="mr-2 font-sans text-[11px] font-semibold tracking-[0.06em] uppercase" :class="tone[e.level].text">{{ tone[e.level].label }}</span>
            <template v-for="(p, i) in parts(e.message)" :key="i"><mark v-if="p.hit" class="rounded-[2px] bg-amber/25 text-text">{{ p.text }}</mark><template v-else>{{ p.text }}</template></template>
          </div>
          <button
            v-if="!packageId && packageName(e)"
            class="mt-0.5 max-w-full text-left text-xs text-muted [overflow-wrap:anywhere] hover:text-accent hover:underline"
            title="Show only this package"
            @click="setQuery({ package: e.package_id ?? null })"
          >
            {{ packageName(e) }}
          </button>
        </div>
      </div>
    </template>

    <div v-if="more" class="border-t border-line px-5 py-3 text-center">
      <button class="btn h-[30px] px-3" :disabled="loading" @click="loadOlder">{{ loading ? 'Loading…' : 'Load older entries' }}</button>
    </div>
    <div v-if="!entries.length && !loading" class="border-t border-line px-5 py-8 text-center text-muted">
      {{ packageId || query('q') || level !== 'all' ? 'Nothing matches these filters.' : 'Nothing logged yet.' }}
    </div>
  </div>
</template>
