<script setup lang="ts">
// Always-visible download status, Steam/JDownloader style: speed graph, overall progress, queue counts.
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { api, type Schemas } from '../api/client'
import { bytes, duration, speed } from '../format'
import { packageState } from '../packageState'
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
const files = computed(() => active.value.flatMap((p) => p.files))
// Files without a known size are left out of the byte totals rather than counted as zero.
const sized = (fs: Schemas['FileView'][]) => fs.filter((f) => f.size != null)
const bytesOf = (fs: Schemas['FileView'][]) => {
  const s = sized(fs)
  return { total: s.reduce((n, f) => n + f.size!, 0), done: s.reduce((n, f) => n + Math.min(live.fileDone(f), f.size!), 0) }
}
const overall = computed(() => bytesOf(files.value))
const total = computed(() => overall.value.total)
const done = computed(() => overall.value.done)
const pct = computed(() => (total.value ? (done.value / total.value) * 100 : 0))
const eta = computed(() => (live.totalSpeed ? (total.value - done.value) / live.totalSpeed : null))
const count = (s: string) => files.value.filter((f) => f.status === s).length
const finishedFiles = computed(() => files.value.filter((f) => f.status === 'done' || f.status === 'offline').length)

// Archives being unpacked right now, with their live percentage.
const unpacking = computed(() =>
  active.value.flatMap((p) =>
    p.archives.filter((a) => a.status === 'extracting').map((a) => ({ pkg: p.name, name: a.first_part, pct: live.archiveProgress.get(a.id) ?? 0 })),
  ),
)

// Headline: the first downloading package in queue order (stable, unlike "fastest file"),
// with that package's progress; else what is being unpacked.
const current = computed(() => {
  const p = active.value.find((p) => p.files.some((f) => f.status === 'downloading'))
  if (p) {
    const b = bytesOf(p.files)
    return { kind: 'download' as const, pkg: p.name, pct: b.total ? (b.done / b.total) * 100 : 0 }
  }
  const u = unpacking.value[0]
  return u ? { kind: 'unpack' as const, pkg: u.pkg, pct: u.pct } : null
})

const status = computed(() => {
  if (!live.connected) return { label: 'Offline', cls: 'text-amber' }
  if (live.paused) return { label: 'Paused', cls: 'text-amber' }
  if (count('downloading')) return { label: 'Downloading', cls: 'text-accent glow' }
  if (unpacking.value.length) return { label: 'Unpacking', cls: 'text-violet' }
  if (files.value.length) return { label: 'Waiting', cls: 'text-blue' }
  return { label: 'Idle', cls: 'text-muted' }
})

async function togglePause() {
  await api.PATCH('/api/v1/settings', { body: { paused: !live.paused } })
}
</script>

<template>
  <footer class="fixed inset-x-0 bottom-[72px] z-20 border-t border-line-2 bg-panel md:bottom-0 md:left-[232px]" aria-label="Download status">
    <!-- Overall progress as a line across the whole bar. -->
    <div class="h-[5px] bg-line">
      <div class="h-full bg-accent shadow-[0_0_10px_var(--glow)] transition-[width] duration-700" :style="{ width: `${pct}%` }" />
    </div>

    <div class="flex items-stretch divide-x divide-line">
      <!-- Status + current package -->
      <div class="flex min-w-0 flex-1 flex-col justify-center gap-1 px-4 py-4 md:px-5 lg:w-[340px] lg:flex-none">
        <div class="pixel text-lg leading-none uppercase" :class="status.cls">{{ status.label }}</div>
        <div class="truncate text-[14px] font-semibold">{{ current?.pkg ?? (files.length ? `${files.length} files pending` : 'Nothing in the queue') }}</div>
        <div class="flex items-center gap-2">
          <div class="h-2 flex-1 overflow-hidden rounded-sm bg-line">
            <div
              class="stripes h-full rounded-sm transition-[width] duration-500"
              :class="current?.kind === 'unpack' ? 'bg-violet' : 'bg-blue'"
              :style="{ width: `${current?.pct ?? 0}%` }"
            />
          </div>
          <span class="num w-10 text-right text-xs text-muted">{{ current ? `${current.pct.toFixed(0)}%` : '' }}</span>
        </div>
        <div v-if="unpacking.length && current?.kind === 'download'" class="num truncate text-xs text-violet" :title="unpacking[0]!.name">
          Unpacking {{ unpacking[0]!.name }} · {{ unpacking[0]!.pct.toFixed(0) }}%{{ unpacking.length > 1 ? ` (+${unpacking.length - 1})` : '' }}
        </div>
        <div v-else-if="current?.kind === 'unpack'" class="num truncate text-xs text-violet" :title="unpacking[0]!.name">{{ unpacking[0]!.name }}</div>
      </div>

      <!-- Speed graph: labels sit above the plot, never on it. -->
      <div class="hidden min-w-0 flex-1 flex-col justify-center gap-1.5 px-5 py-4 lg:flex">
        <div class="flex items-baseline justify-between">
          <span class="caps">Speed · last 2 min</span>
          <span class="caps">Peak <span class="num text-text normal-case">{{ speed(peak) }}</span></span>
        </div>
        <svg class="h-[72px] w-full rounded-sm bg-bg" :viewBox="`0 0 ${SAMPLES - 1} 100`" preserveAspectRatio="none" aria-hidden="true">
          <template v-if="chart">
            <polygon :points="chart.area" class="fill-accent/20" />
            <polyline :points="chart.line" class="fill-none stroke-accent" stroke-width="2" vector-effect="non-scaling-stroke" stroke-linejoin="round" />
          </template>
        </svg>
      </div>

      <!-- Speed -->
      <div class="flex shrink-0 flex-col justify-center gap-1.5 px-4 py-4 md:px-5">
        <span class="caps">Download</span>
        <span class="num text-3xl font-medium leading-none" :class="live.totalSpeed ? 'text-accent glow' : 'text-muted'">{{ speed(live.totalSpeed) }}</span>
      </div>

      <!-- Overall -->
      <div class="hidden shrink-0 flex-col justify-center gap-1.5 px-5 py-4 sm:flex">
        <span class="caps">Total</span>
        <span class="num text-3xl font-medium leading-none">{{ pct.toFixed(1) }}%</span>
        <span class="num text-xs text-muted"><span class="text-text">{{ finishedFiles }}/{{ files.length }} done</span> · {{ bytes(done) }} / {{ bytes(total) }} · ETA {{ duration(eta) }}</span>
      </div>

      <div class="hidden shrink-0 flex-col justify-center gap-0.5 px-5 py-4 text-xs xl:flex">
        <span><span class="num font-semibold text-blue">{{ count('downloading') }}</span> <span class="text-muted">active</span></span>
        <span><span class="num font-semibold">{{ count('queued') }}</span> <span class="text-muted">queued</span></span>
        <span><span class="num font-semibold text-amber">{{ count('waiting') }}</span> <span class="text-muted">waiting</span></span>
      </div>

      <div class="flex shrink-0 items-center px-4 md:px-5">
        <button
          class="btn h-11 px-5 font-semibold"
          :class="live.paused ? 'border-amber! text-amber' : ''"
          :aria-label="live.paused ? 'Resume all downloads' : 'Pause all downloads'"
          @click="togglePause"
        >
          {{ live.paused ? '▶ Resume' : '❚❚ Pause' }}
        </button>
      </div>
    </div>
  </footer>
</template>
