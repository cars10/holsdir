<script setup lang="ts">
// Always-visible download status. Every section has the same three rows (label, value, detail)
// so they line up across the bar; the one progress bar is the line along the top.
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
function bytesOf(fs: Schemas['FileView'][]) {
  const s = fs.filter((f) => f.size != null)
  return { total: s.reduce((n, f) => n + f.size!, 0), done: s.reduce((n, f) => n + Math.min(live.fileDone(f), f.size!), 0) }
}
const overall = computed(() => bytesOf(files.value))
const pct = computed(() => (overall.value.total ? (overall.value.done / overall.value.total) * 100 : 0))
const eta = computed(() => (live.totalSpeed ? (overall.value.total - overall.value.done) / live.totalSpeed : null))
const count = (s: Schemas['FileStatus']) => files.value.filter((f) => f.status === s).length
const finishedFiles = computed(() => files.value.filter((f) => f.status === 'done' || f.status === 'offline').length)

const unpacking = computed(() =>
  active.value.flatMap((p) =>
    p.archives.filter((a) => a.status === 'extracting').map((a) => ({ pkg: p.name, name: a.first_part, pct: live.archiveProgress.get(a.id) ?? 0 })),
  ),
)

// Headline: the first downloading package in queue order (stable, unlike "fastest file").
const current = computed(() => {
  const p = active.value.find((p) => p.files.some((f) => f.status === 'downloading'))
  if (!p) return null
  const b = bytesOf(p.files)
  return { name: p.name, pct: b.total ? (b.done / b.total) * 100 : 0 }
})

const status = computed(() => {
  if (!live.connected) return { label: 'Offline', text: 'text-amber', dot: 'bg-amber' }
  if (live.paused) return { label: 'Paused', text: 'text-amber', dot: 'bg-amber' }
  if (count('downloading')) return { label: 'Downloading', text: 'text-accent', dot: 'bg-accent animate-pulse' }
  if (unpacking.value.length) return { label: 'Unpacking', text: 'text-violet', dot: 'bg-violet animate-pulse' }
  if (files.value.length) return { label: 'Waiting', text: 'text-blue', dot: 'bg-blue' }
  return { label: 'Idle', text: 'text-muted', dot: 'bg-faint' }
})

const headline = computed(() => current.value?.name ?? unpacking.value[0]?.pkg ?? (files.value.length ? `${files.value.length} files pending` : 'Nothing in the queue'))

const detail = computed(() => {
  const u = unpacking.value[0]
  if (u && !current.value) return { text: `Unpacking ${u.name} · ${u.pct.toFixed(0)}%`, cls: 'text-violet' }
  const parts = [current.value && `${current.value.pct.toFixed(0)}% of package`, `${count('downloading')} active`, `${count('queued')} queued`]
  if (count('waiting')) parts.push(`${count('waiting')} waiting`)
  if (u) parts.push(`unpacking ${unpacking.value.length}`)
  return { text: parts.filter(Boolean).join(' · '), cls: 'text-muted' }
})

async function togglePause() {
  await api.PATCH('/api/v1/settings', { body: { paused: !live.paused } })
}
</script>

<template>
  <footer class="fixed inset-x-0 bottom-[72px] z-20 border-t border-line-2 bg-panel md:bottom-0 md:left-[232px]" aria-label="Download status">
    <div class="h-1 bg-line">
      <div class="h-full bg-accent shadow-[0_0_10px_var(--glow)] transition-[width] duration-700" :style="{ width: `${pct}%` }" />
    </div>

    <!-- Rows: label (h-4) · value (h-9) · detail (h-4). -->
    <div class="flex items-center gap-8 px-4 py-4 md:px-6">
      <section class="grid min-w-0 flex-1 grid-rows-[1rem_2.25rem_1rem] gap-y-1 lg:max-w-[360px]">
        <span class="caps flex items-center gap-2" :class="status.text"><span class="size-1.5 rounded-full" :class="status.dot" />{{ status.label }}</span>
        <span class="self-center truncate text-[15px] font-semibold" :title="headline">{{ headline }}</span>
        <span class="num truncate text-xs" :class="detail.cls">{{ detail.text }}</span>
      </section>

      <section class="grid shrink-0 grid-rows-[1rem_2.25rem_1rem] gap-y-1 lg:min-w-0 lg:flex-1 lg:grid-cols-[9rem_1fr] lg:gap-x-5">
        <span class="caps lg:col-span-2">Speed</span>
        <span class="num self-center text-2xl font-medium" :class="live.totalSpeed ? 'text-accent glow' : 'text-muted'">{{ speed(live.totalSpeed) }}</span>
        <svg
          class="col-start-2 row-span-2 row-start-2 hidden h-full w-full lg:block"
          :viewBox="`0 0 ${SAMPLES - 1} 100`"
          preserveAspectRatio="none"
          aria-hidden="true"
        >
          <line x1="0" y1="100" :x2="SAMPLES - 1" y2="100" class="stroke-line" vector-effect="non-scaling-stroke" />
          <template v-if="chart">
            <polygon :points="chart.area" class="fill-accent/15" />
            <polyline :points="chart.line" class="fill-none stroke-accent" stroke-width="1.5" vector-effect="non-scaling-stroke" stroke-linejoin="round" />
          </template>
        </svg>
        <span class="num col-start-1 row-start-3 text-xs text-muted">peak {{ speed(peak) }}</span>
      </section>

      <section class="hidden w-[240px] shrink-0 grid-rows-[1rem_2.25rem_1rem] gap-y-1 sm:grid">
        <span class="caps">Total</span>
        <span class="num self-center text-2xl font-medium">{{ pct.toFixed(1) }}%</span>
        <span class="num truncate text-xs text-muted">{{ finishedFiles }}/{{ files.length }} files · {{ bytes(overall.done) }} / {{ bytes(overall.total) }} · ETA {{ duration(eta) }}</span>
      </section>

      <button
        class="btn h-10 w-[104px] shrink-0 font-semibold"
        :class="live.paused ? 'border-amber! text-amber' : ''"
        :aria-label="live.paused ? 'Resume all downloads' : 'Pause all downloads'"
        @click="togglePause"
      >
        {{ live.paused ? '▶ Resume' : '❚❚ Pause' }}
      </button>
    </div>
  </footer>
</template>
