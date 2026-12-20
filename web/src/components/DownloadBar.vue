<script setup lang="ts">
import { useBusy } from '../busy'
// Always-visible download status, one slim row: speed, overall progress, counts, pause.
// The package list already names what is downloading, so the bar only sums it up.
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { api, type Schemas } from '../api/client'
import { bytes, duration, speed } from '../format'
import { packageState } from '../packageState'
import Icon from './Icon.vue'
import { useLive } from '../stores/live'

const live = useLive()
const SAMPLES = 120

// Sampled client-side once a second so the graph keeps moving even when the server goes quiet.
const history = ref<number[]>([])
let timer: ReturnType<typeof setInterval> | undefined
onMounted(() => (timer = setInterval(() => (history.value = [...history.value, live.totalSpeed].slice(-SAMPLES)), 1000)))
onUnmounted(() => clearInterval(timer))

const peak = computed(() => Math.max(0, ...history.value))

// Area chart, right-aligned so new samples enter from the right. Headroom keeps a steady
// speed from filling the whole box.
const chart = computed(() => {
  const h = history.value
  if (h.length < 2) return null
  const top = Math.max(peak.value * 1.25, 1)
  const x0 = SAMPLES - h.length
  const pts = h.map((v, i) => `${x0 + i},${(100 - (v / top) * 100).toFixed(1)}`)
  return { line: pts.join(' '), area: `${x0},100 ${pts.join(' ')} ${SAMPLES - 1},100` }
})

const active = computed(() => live.list.filter((p) => !p.staged && packageState(p).active))
// Only packages with files still to fetch: a fully downloaded package that is extracting
// would otherwise pin the bar at 100%.
const toFetch = (p: Schemas['PackageView']) => p.files.some((f) => f.status === 'queued' || f.status === 'downloading' || f.status === 'waiting')
const files = computed(() => active.value.filter(toFetch).flatMap((p) => p.files))
// Files without a known size are left out of the byte totals rather than counted as zero.
function bytesOf(fs: Schemas['FileView'][]) {
  const s = fs.filter((f) => f.size != null)
  return { total: s.reduce((n, f) => n + f.size!, 0), done: s.reduce((n, f) => n + Math.min(live.fileDone(f), f.size!), 0) }
}
const overall = computed(() => bytesOf(files.value))
const pct = computed(() => (overall.value.total ? (overall.value.done / overall.value.total) * 100 : 0))
const eta = computed(() => (live.totalSpeed ? (overall.value.total - overall.value.done) / live.totalSpeed : null))
const count = (s: Schemas['FileStatus']) => files.value.filter((f) => f.status === s).length
const extracting = computed(() =>
  active.value.flatMap((p) =>
    p.archives.filter((a) => a.status === 'extracting').map((a) => ({ pkg: p.name, name: a.first_part, pct: live.archiveProgress.get(a.id) ?? 0 })),
  ),
)

// Nothing left to download: the strip shows extraction progress instead.
const extractOnly = computed(() => !files.value.length && extracting.value.length > 0)
const extractPct = computed(() => extracting.value.reduce((s, x) => s + x.pct, 0) / (extracting.value.length || 1))

const status = computed(() => {
  if (!live.connected) return { label: 'Offline', text: 'text-amber', dot: 'bg-amber' }
  if (live.paused) return { label: 'Paused', text: 'text-amber', dot: 'bg-amber' }
  if (live.verifying(files.value)) return { label: 'Verifying', text: 'text-text', dot: 'bg-accent animate-pulse' }
  if (count('downloading')) return { label: 'Downloading', text: 'text-text', dot: 'bg-accent animate-pulse' }
  if (extracting.value.length) return { label: 'Extracting', text: 'text-violet', dot: 'bg-violet animate-pulse' }
  if (files.value.length) return { label: 'Waiting', text: 'text-muted', dot: 'bg-accent' }
  return { label: 'Idle', text: 'text-muted', dot: 'bg-faint' }
})

// On phones the moving graph says it; the label would only take its room.
const downloading = computed(() => status.value.label === 'Downloading')

const counts = computed(() =>
  [
    count('downloading') && `${count('downloading')} active`,
    count('queued') && `${count('queued')} queued`,
    count('waiting') && `${count('waiting')} waiting`,
    extracting.value.length && `${extracting.value.length} extracting`,
  ]
    .filter(Boolean)
    .join(' · '),
)
const stats = computed(() => [
  { label: 'Loaded', value: `${bytes(overall.value.done)} / ${bytes(overall.value.total)}`, cls: '' },
  { label: 'Left', value: duration(eta.value), cls: '' },
  { label: 'Queue', value: counts.value || '–', cls: 'hidden xl:block' },
])
// Bytes moving (or about to): the full strip. Otherwise just the status line.
const busy = computed(() => files.value.length > 0 || extractOnly.value)

const pending = useBusy()
const togglePause = () => pending.run('pause', () => api.PATCH('/api/v1/settings', { body: { paused: !live.paused } }))
</script>

<template>
  <footer
    class="border-t bg-panel"
    :class="live.paused ? 'border-amber/60 bg-amber/5' : 'border-line-2'"
    aria-label="Download status"
  >
    <div class="mx-auto flex h-14 max-w-[1400px] items-center gap-3 px-4 sm:gap-5 md:px-10">
      <span class="caps flex shrink-0 items-center gap-2" :class="status.text"><span class="size-1.5 rounded-xs" :class="status.dot" /><span :class="{ 'max-sm:sr-only': downloading }">{{ status.label }}</span></span>

      <template v-if="extractOnly">
        <span class="num min-w-0 truncate text-xs text-muted sm:max-w-[40%]" :title="extracting.map((x) => x.name).join(', ')">{{ extracting.map((x) => x.name).join(', ') }}</span>
        <div class="hidden h-1.5 min-w-16 flex-1 overflow-hidden rounded-xs bg-line sm:block">
          <div class="bar-fill bg-violet" :style="{ width: `${extractPct}%` }" />
        </div>
        <span class="num shrink-0 text-lg font-medium">{{ extractPct.toFixed(0) }}%</span>
      </template>
      <template v-else-if="busy">
        <span class="num shrink-0 text-lg font-medium whitespace-nowrap" :class="live.totalSpeed ? 'text-text' : 'text-muted'">{{ speed(live.totalSpeed) }}</span>
        <svg class="h-8 lg:block lg:w-28 lg:flex-none" :class="downloading ? 'min-w-0 flex-1 sm:hidden' : 'hidden'" :viewBox="`0 0 ${SAMPLES - 1} 100`" preserveAspectRatio="none" role="img" :aria-label="`Speed over the last 2 minutes, peak ${speed(peak)}`">
          <title>peak {{ speed(peak) }}</title>
          <line x1="0" y1="100" :x2="SAMPLES - 1" y2="100" class="stroke-line" vector-effect="non-scaling-stroke" />
          <template v-if="chart">
            <polygon :points="chart.area" class="fill-accent/8" />
            <polyline :points="chart.line" class="fill-none stroke-accent" stroke-width="1.5" vector-effect="non-scaling-stroke" stroke-linejoin="round" />
          </template>
        </svg>
        <div class="hidden h-1.5 min-w-16 flex-1 overflow-hidden rounded-xs bg-line sm:block">
          <div class="bar-fill bg-accent" :style="{ width: `${pct}%` }" />
        </div>
        <span class="num shrink-0 text-lg font-medium">{{ pct.toFixed(0) }}%</span>
        <!-- Label over value, split by rules, so the numbers don't run together. -->
        <dl class="hidden shrink-0 divide-x divide-line md:flex">
          <div v-for="st in stats" :key="st.label" class="px-4 last:pr-0" :class="st.cls">
            <dt class="caps text-[10px]">{{ st.label }}</dt>
            <dd class="num text-[13px] whitespace-nowrap">{{ st.value }}</dd>
          </div>
        </dl>
      </template>
      <span v-else class="flex-1 truncate text-xs text-muted">{{ live.connected ? 'Nothing queued' : 'Reconnecting…' }}</span>

      <!-- Idle with nothing queued there is nothing to pause; paused it must stay to resume. -->
      <button
        v-if="busy || live.paused"
        class="btn ml-auto h-9 shrink-0 px-2.5 font-semibold sm:px-3"
        :class="live.paused ? 'border-amber! text-amber' : ''"
        :aria-label="live.paused ? 'Resume all downloads' : 'Pause all downloads'"
        :disabled="pending.busy('pause')"
        @click="togglePause"
      >
        <Icon :name="live.paused ? 'play' : 'pause'" :size="14" /><span class="hidden sm:inline">{{ live.paused ? 'Resume' : 'Pause' }}</span>
      </button>
    </div>
  </footer>
</template>
