<script setup lang="ts">
// Things to act on. Live speed and totals are in the always-visible download bar, not here.
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { api, errorMessage, type Schemas } from '../api/client'
import HosterIcon from '../components/HosterIcon.vue'
import Icon from '../components/Icon.vue'
import { ago, bytes, duration } from '../format'
import { barClass, packageState, toneClass } from '../packageState'
import { useLive } from '../stores/live'

type Package = Schemas['PackageView']

const live = useLive()
const info = ref<Schemas['SystemInfo'] | null>(null)
const accounts = ref<Schemas['Account'][]>([])
const now = ref(Date.now() / 1000)

async function loadInfo() {
  info.value = (await api.GET('/api/v1/system')).data ?? null
}
async function loadAccounts() {
  accounts.value = (await api.GET('/api/v1/accounts')).data ?? []
}

let ticks: ReturnType<typeof setInterval>[] = []
onMounted(() => {
  loadInfo()
  loadAccounts()
  ticks = [setInterval(() => (now.value = Date.now() / 1000), 1000), setInterval(loadInfo, 30_000), setInterval(loadAccounts, 60_000)]
})
onUnmounted(() => ticks.forEach(clearInterval))

// --- Up next: unfinished packages in download order (live.list is sorted like the scheduler).
const queue = computed(() => live.list.filter((p) => !p.staged && !p.finished_at))

function progress(p: Package) {
  const sized = p.files.filter((f) => f.size != null)
  const total = sized.reduce((s, f) => s + f.size!, 0)
  const done = sized.reduce((s, f) => s + Math.min(live.fileDone(f), f.size!), 0)
  return { total, pct: total ? (done / total) * 100 : 0, files: `${p.files.filter((f) => f.status === 'done').length}/${p.files.length}` }
}

async function toggle(p: Package) {
  const path = packageState(p).active ? '/api/v1/packages/{id}/pause' : '/api/v1/packages/{id}/resume'
  await api.POST(path, { params: { path: { id: p.id } } })
}

// Moving renumbers the whole queue (n..1) so the order is total; new packages arrive at 0, i.e. last.
async function move(index: number, by: -1 | 1) {
  const order = [...queue.value]
  const [p] = order.splice(index, 1)
  order.splice(index + by, 0, p!)
  await Promise.all(
    order.map((q, i) => {
      const priority = order.length - i
      return q.priority === priority ? null : api.PATCH('/api/v1/packages/{id}', { params: { path: { id: q.id } }, body: { priority } })
    }),
  )
}

// --- Needs attention
interface Issue {
  key: string
  pkg: Package
  title: string
  note: string
  tone: 'red' | 'amber'
  kind: 'password' | 'extract' | 'failed' | 'offline' | 'waiting' | 'organize'
  url?: string
}

const issues = computed<Issue[]>(() => {
  const out: Issue[] = []
  for (const p of live.list) {
    if (p.staged) continue
    if (p.organize_status === 'failed' || p.organize_status === 'partial')
      out.push({
        key: `org-${p.id}`,
        pkg: p,
        title: p.name,
        note: p.organize_note ?? (p.organize_status === 'failed' ? 'organizing failed' : 'some files not recognised'),
        tone: p.organize_status === 'failed' ? 'red' : 'amber',
        kind: 'organize',
      })
    for (const a of p.archives) {
      if (a.status === 'needs_password') out.push({ key: a.id, pkg: p, title: a.first_part, note: 'needs a password', tone: 'red', kind: 'password' })
      if (a.status === 'failed') out.push({ key: a.id, pkg: p, title: a.first_part, note: a.error ?? 'extraction failed', tone: 'red', kind: 'extract' })
    }
    for (const f of p.files) {
      if (f.status === 'failed') out.push({ key: f.id, pkg: p, title: f.name, note: f.error ?? 'failed', tone: 'red', kind: 'failed', url: f.url })
      if (f.status === 'offline') out.push({ key: f.id, pkg: p, title: f.name, note: 'link is offline', tone: 'red', kind: 'offline', url: f.url })
      if (f.status === 'waiting')
        out.push({
          key: f.id,
          pkg: p,
          title: f.name,
          note: `${f.retry_at ? `retry in ${duration(f.retry_at - now.value)}` : 'waiting'}${f.error ? ` · ${f.error}` : ''}`,
          tone: 'amber',
          kind: 'waiting',
          url: f.url,
        })
    }
  }
  return out
})

const passwords = ref<Record<string, string>>({})
const issueError = ref<Record<string, string>>({})

async function retryExtract(i: Issue) {
  const { error } = await api.POST('/api/v1/packages/{id}/extract', {
    params: { path: { id: i.pkg.id } },
    body: { password: passwords.value[i.key] || null },
  })
  issueError.value[i.key] = error ? errorMessage(error) : ''
  if (!error) passwords.value[i.key] = ''
}

async function organizeAgain(i: Issue) {
  const { error } = await api.POST('/api/v1/packages/{id}/organize', { params: { path: { id: i.pkg.id } } })
  issueError.value[i.key] = error ? errorMessage(error) : ''
}

async function retryFiles(i: Issue) {
  await api.POST('/api/v1/packages/{id}/resume', { params: { path: { id: i.pkg.id } } })
}

// --- Recently finished
const finished = computed(() =>
  live.list
    .filter((p) => p.finished_at)
    .sort((a, b) => b.finished_at! - a.finished_at!)
    .slice(0, 6),
)

function unpackNote(p: Package) {
  const organized = { done: 'organized', partial: 'partly unsorted', failed: 'organize failed', pending: 'organizing', running: 'organizing' }
  if (p.organize_status) return organized[p.organize_status]
  if (!p.archives.length) return 'no archives'
  if (p.archives.every((a) => a.status === 'done')) return 'unpacked'
  if (p.archives.some((a) => a.status === 'extracting' || a.status === 'pending')) return 'unpacking'
  return 'unpack failed'
}

// --- Accounts
const accountDot: Record<Schemas['AccountStatus'], string> = {
  ok: 'bg-accent',
  unchecked: 'bg-faint',
  unavailable: 'bg-amber',
  expired: 'bg-red',
  invalid: 'bg-red',
}

function accountNote(a: Schemas['Account']) {
  if (!a.enabled) return 'disabled'
  if (a.status !== 'ok') return a.status_message ?? a.status
  const parts = [a.premium ? 'premium' : 'free']
  if (a.expires_at) parts.push(`${Math.max(0, Math.floor((a.expires_at - now.value) / 86400))} days left`)
  return parts.join(' · ')
}

// --- Storage: red under 5 %, amber under 15 %.
function diskTone(d: Schemas['Disk']) {
  const free = d.total ? d.free / d.total : 1
  return free < 0.05 ? 'red' : free < 0.15 ? 'amber' : 'green'
}
</script>

<template>
  <div class="grid items-start gap-4 lg:grid-cols-[minmax(0,1fr)_380px]">
    <div class="flex min-w-0 flex-col gap-4">
      <!-- Up next -->
      <section class="card overflow-hidden">
        <header class="flex items-center gap-2 px-4 pt-4 pb-3">
          <h2 class="font-semibold">Up next</h2>
          <span class="text-muted">· {{ queue.length }} package{{ queue.length === 1 ? '' : 's' }}</span>
          <div class="flex-1" />
          <RouterLink to="/downloads" class="text-xs text-muted hover:text-text">All downloads →</RouterLink>
        </header>
        <ol>
          <!-- Phones: name and buttons on one line, progress below. Wider: one row. -->
          <li v-for="(p, i) in queue" :key="p.id" class="flex flex-wrap items-center gap-x-4 gap-y-2 border-t border-line px-4 py-3">
            <span class="num w-4 shrink-0 text-right text-xs text-faint">{{ i + 1 }}</span>
            <div class="min-w-0 flex-1">
              <div class="truncate font-semibold" :title="p.name">{{ p.name }}</div>
              <div class="num text-xs text-muted">{{ progress(p).files }} files · {{ bytes(progress(p).total) }}</div>
            </div>
            <span class="hidden h-[22px] w-[130px] shrink-0 items-center justify-center rounded-full px-2 text-[11px] font-semibold md:inline-flex" :class="toneClass[packageState(p).tone]">
              {{ packageState(p).label }}
            </span>
            <div class="order-last flex w-full items-center gap-2 pl-8 md:order-none md:w-[170px] md:pl-0">
              <div class="h-1.5 flex-1 overflow-hidden rounded-full bg-line">
                <div class="h-full rounded-full transition-[width] duration-500" :class="barClass[packageState(p).tone]" :style="{ width: `${progress(p).pct}%` }" />
              </div>
              <span class="num w-9 text-right text-xs text-muted">{{ progress(p).pct.toFixed(0) }}%</span>
            </div>
            <div class="flex shrink-0 items-center gap-1">
              <button class="btn h-[28px] w-[64px] px-0 text-xs" @click="toggle(p)">{{ packageState(p).active ? 'Pause' : 'Start' }}</button>
              <button class="btn h-[28px] w-[28px] px-0 text-muted" :disabled="i === 0" :aria-label="`Move ${p.name} up`" @click="move(i, -1)">↑</button>
              <button class="btn h-[28px] w-[28px] px-0 text-muted" :disabled="i === queue.length - 1" :aria-label="`Move ${p.name} down`" @click="move(i, 1)">↓</button>
            </div>
          </li>
        </ol>
        <p v-if="!queue.length" class="border-t border-line px-4 py-8 text-center text-muted">
          Nothing queued. <RouterLink to="/add" class="text-accent">Add links</RouterLink> or paste them anywhere.
        </p>
      </section>

      <!-- Recently finished -->
      <section class="card overflow-hidden">
        <header class="px-4 pt-4 pb-3 font-semibold">Recently finished</header>
        <ul>
          <li v-for="p in finished" :key="p.id" class="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-4 border-t border-line px-4 py-2.5 md:grid-cols-[minmax(0,1fr)_90px_100px_80px]">
            <span class="truncate font-medium" :title="p.name">{{ p.name }}</span>
            <span class="num hidden text-right text-xs text-muted md:block">{{ bytes(progress(p).total) }}</span>
            <span class="hidden text-xs md:block" :class="['unpack failed', 'organize failed'].includes(unpackNote(p)) ? 'text-red' : unpackNote(p) === 'partly unsorted' ? 'text-amber' : 'text-muted'">{{ unpackNote(p) }}</span>
            <span class="num text-right text-xs text-faint">{{ ago(p.finished_at!) }}</span>
          </li>
        </ul>
        <p v-if="!finished.length" class="border-t border-line px-4 py-8 text-center text-muted">Finished packages show up here.</p>
      </section>
    </div>

    <div class="flex min-w-0 flex-col gap-4">
      <!-- Needs attention -->
      <section class="card overflow-hidden">
        <header class="flex items-center gap-2 px-4 pt-4 pb-3">
          <h2 class="font-semibold">Needs attention</h2>
          <span v-if="issues.length" class="num inline-flex h-[20px] items-center rounded-full bg-red/12 px-2 text-[11px] font-semibold text-red">{{ issues.length }}</span>
        </header>
        <ul>
          <li v-for="i in issues" :key="i.key" class="border-t border-line px-4 py-2.5">
            <div class="flex items-center gap-2">
              <HosterIcon v-if="i.url" :url="i.url" />
              <Icon v-else name="archive" :size="14" class="shrink-0 text-violet" />
              <span class="num min-w-0 flex-1 truncate text-[12.5px]" :title="i.title">{{ i.title }}</span>
              <a v-if="i.url" :href="i.url" target="_blank" rel="noopener noreferrer" class="shrink-0 text-faint hover:text-accent" :aria-label="`Open link for ${i.title}`"><Icon name="external" :size="13" /></a>
              <button v-if="i.kind === 'failed' || i.kind === 'extract'" class="btn h-[24px] px-2 text-xs" @click="i.kind === 'failed' ? retryFiles(i) : retryExtract(i)">Retry</button>
              <button v-if="i.kind === 'organize' && i.tone === 'red'" class="btn h-[24px] px-2 text-xs" @click="organizeAgain(i)">Retry</button>
            </div>
            <div class="truncate pl-[22px] text-xs" :class="i.tone === 'red' ? 'text-red' : 'text-amber'" :title="i.note">{{ i.note }} <span class="text-faint">· {{ i.pkg.name }}</span></div>
            <form v-if="i.kind === 'password'" class="mt-2 flex gap-2 pl-[22px]" @submit.prevent="retryExtract(i)">
              <input v-model="passwords[i.key]" class="input num h-[28px] flex-1" placeholder="archive password" autocomplete="off" :aria-label="`Password for ${i.title}`" />
              <button class="btn h-[28px] px-2.5 text-xs">Unpack</button>
            </form>
            <p v-if="issueError[i.key]" class="pl-[22px] text-xs text-red" role="alert">{{ issueError[i.key] }}</p>
          </li>
        </ul>
        <p v-if="!issues.length" class="border-t border-line px-4 py-6 text-center text-muted">All good.</p>
      </section>

      <!-- Accounts -->
      <section class="card overflow-hidden">
        <header class="flex items-center px-4 pt-4 pb-3">
          <h2 class="font-semibold">Accounts</h2>
          <div class="flex-1" />
          <RouterLink to="/accounts" class="text-xs text-muted hover:text-text">Manage →</RouterLink>
        </header>
        <ul>
          <li v-for="a in accounts" :key="a.id" class="grid grid-cols-[8px_minmax(0,1fr)_auto] items-center gap-x-3 border-t border-line px-4 py-2.5">
            <span class="size-2 rounded-full" :class="a.enabled ? accountDot[a.status] : 'bg-faint'" :title="a.status" />
            <div class="min-w-0">
              <div class="truncate font-medium">{{ a.service }} <span class="font-normal text-muted">· {{ a.login }}</span></div>
              <div class="truncate text-xs text-muted">{{ accountNote(a) }}</div>
            </div>
            <span class="num text-right text-xs" :class="a.traffic_left != null ? 'text-text' : 'text-faint'" title="Traffic left">
              {{ a.traffic_left != null ? bytes(a.traffic_left) : 'unlimited' }}
            </span>
          </li>
        </ul>
        <p v-if="!accounts.length" class="border-t border-line px-4 py-6 text-center text-muted">
          No accounts. Free downloads still work; <RouterLink to="/accounts" class="text-accent">add one</RouterLink> for premium speed.
        </p>
      </section>

      <!-- Storage -->
      <section class="card overflow-hidden">
        <header class="px-4 pt-4 pb-3 font-semibold">Storage</header>
        <div v-for="d in info?.disks ?? []" :key="d.role" class="border-t border-line px-4 py-3">
          <div class="flex items-baseline gap-2">
            <span class="caps">{{ d.role === 'extract' ? 'Extract to' : 'Downloads' }}</span>
            <span class="num min-w-0 flex-1 truncate text-xs text-faint" :title="d.path">{{ d.path }}</span>
            <span class="num text-xs" :class="{ red: 'text-red', amber: 'text-amber', green: 'text-text' }[diskTone(d)]">{{ bytes(d.free) }} free</span>
          </div>
          <div class="mt-2 h-1.5 overflow-hidden rounded-full bg-line">
            <div class="h-full rounded-full" :class="barClass[diskTone(d)]" :style="{ width: `${d.total ? ((d.total - d.free) / d.total) * 100 : 0}%` }" />
          </div>
          <div class="num mt-1 text-right text-[11px] text-faint">{{ bytes(d.total - d.free) }} of {{ bytes(d.total) }} used</div>
        </div>
        <p v-if="info && !info.disks.length" class="border-t border-line px-4 py-6 text-center text-muted">Disk space isn't available on this platform.</p>
      </section>
    </div>
  </div>
</template>
