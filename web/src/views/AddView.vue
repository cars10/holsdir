<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { api, errorMessage } from '../api/client'
import StagedPackage from '../components/StagedPackage.vue'
import Icon from '../components/Icon.vue'
import { bytes } from '../format'
import { useLive } from '../stores/live'
import { dragging, incoming } from '../intake'
import { useBusy } from '../busy'

const live = useLive()
const text = ref('')
const name = ref('')
const password = ref('')
const autostart = ref(false)
// Starts at the global setting; only a different choice is sent as a per-package override.
const globalOrganize = ref(false)
const organize = ref(false)
const organizeOverride = () => (organize.value === globalOrganize.value ? null : organize.value)
// Like organize: only a choice different from the global setting is sent.
const extractOn = ref(false)
const extract = ref(false)
const extractOverride = () => (extract.value === extractOn.value ? null : extract.value)
const downloadDir = ref('')
onMounted(async () => {
  const [s, sys] = await Promise.all([api.GET('/api/v1/settings'), api.GET('/api/v1/system')])
  globalOrganize.value = organize.value = s.data?.organize ?? false
  extractOn.value = extract.value = s.data?.extract ?? false
  downloadDir.value = sys.data?.download_dir ?? ''
})

// A staged package's own choice, else the global setting.
// Packages ticked for merging; the first one (in list order) receives the links.
const selected = ref(new Set<string>())
function select(id: string, on: boolean) {
  const next = new Set(selected.value)
  if (on) next.add(id)
  else next.delete(id)
  selected.value = next
}
const mergeable = computed(() => staged.value.filter((p) => selected.value.has(p.id)))
const mergeError = ref<string | null>(null)
const { busy, run } = useBusy()
const merge = () =>
  run('staged', async () => {
    const [target, ...rest] = mergeable.value
    if (!target) return
    const ids = rest.flatMap((p) => p.files.map((f) => f.id))
    const { error: err } = await api.POST('/api/v1/links/move', { body: { ids, package_id: target.id } })
    mergeError.value = err ? errorMessage(err) : null
    if (!err) selected.value = new Set([target.id])
  })


const error = ref<string | null>(null)

// Mirrors the server's extraction so the count updates while typing.
const urls = computed(() => [...new Set(text.value.match(/https?:\/\/[^\s"'<>[\]]+/g) ?? [])])
const staged = computed(() => live.list.filter((p) => p.staged))
const stagedSize = computed(() => staged.value.flatMap((p) => p.files).reduce((s, f) => s + (f.size ?? 0), 0))

// Adding replies at once (background): checking the links with their hosters runs on the
// server and shows up as an intake in the Staged list, then as packages. So the form clears
// right away and more links can go in while the first ones are checked.
const intakes = computed(() => [...live.intakes.values()])

async function submit() {
  error.value = null
  const body = { text: text.value, name: name.value || null, password: password.value || null, autostart: autostart.value, extract: extractOverride(), organize: organizeOverride(), background: true }
  const { error: err } = await run('add', () => api.POST('/api/v1/packages', { body })) ?? {}
  if (err) return (error.value = errorMessage(err))
  // Cleared only once it was taken, so a refused paste (e.g. no links) is still there to fix.
  if (text.value === body.text) text.value = ''
  name.value = ''
  password.value = ''
}

async function importDlc(file: File) {
  if (!file.name.toLowerCase().endsWith('.dlc')) {
    error.value = `${file.name} is not a .dlc container`
    return
  }
  error.value = null
  const content = await file.text()
  const { error: err } =
    (await run('add', () => api.POST('/api/v1/containers/dlc', { body: { content, autostart: autostart.value, extract: extractOverride(), organize: organizeOverride(), background: true } }))) ?? {}
  if (err) error.value = errorMessage(err)
}

// Pasted or dropped anywhere in the app (see intake.ts).
watch(
  incoming,
  (v) => {
    if (!v) return
    incoming.value = null
    if (v.file) importDlc(v.file)
    else if (v.text) text.value = text.value.trim() ? `${text.value.trimEnd()}\n${v.text}` : v.text
  },
  { immediate: true },
)

function onPick(e: Event) {
  const file = (e.target as HTMLInputElement).files?.[0]
  if (file) importDlc(file)
  ;(e.target as HTMLInputElement).value = ''
}

// start=false puts it into Downloads paused, to be started from there. All at once: each
// package is independent.
const confirmAll = (start: boolean) =>
  run('staged', () => Promise.all(staged.value.map((p) => api.POST('/api/v1/packages/{id}/confirm', { params: { path: { id: p.id }, query: { start } } }))))


</script>

<template>
  <section class="grid gap-6 lg:grid-cols-[420px_1fr]">
    <form class="card self-start" @submit.prevent="submit">
      <div class="card-head border-b border-line">Paste anything <span class="font-normal text-muted">· URLs are extracted</span></div>
      <div class="flex flex-col gap-3 p-5">
        <textarea
          v-model="text"
          class="num min-h-48 w-full resize-y rounded-md border border-line bg-panel-2 p-3 text-[12px] leading-relaxed outline-none focus:border-accent"
          placeholder="https://ddownload.com/…&#10;https://1fichier.com/?…"
        />
        <label
          class="flex cursor-pointer items-center gap-3 rounded-md border border-dashed p-3 text-muted"
          :class="dragging ? 'border-accent bg-accent/5' : 'border-line-2'"
        >
          <span class="grid size-10 place-items-center rounded-md bg-violet/12 text-violet"><Icon name="logs" :size="18" /></span>
          <span>
            <span class="block font-medium text-text">Drop a .dlc container anywhere</span>
            <span class="block text-xs">or click to choose · paste links anywhere</span>
          </span>
          <input type="file" accept=".dlc" class="hidden" @change="onPick" />
        </label>
        <div class="grid grid-cols-2 gap-3">
          <div>
            <label class="label" for="name">Package name</label>
            <input id="name" v-model="name" class="input" placeholder="auto" />
          </div>
          <div>
            <label class="label" for="pw">Archive password</label>
            <input id="pw" v-model="password" class="input num" autocomplete="off" />
          </div>
        </div>
        <div class="flex flex-wrap gap-x-5 gap-y-2">
          <label class="flex items-center gap-2 text-muted"><input v-model="autostart" type="checkbox" class="accent-accent" /> Start immediately (skip review)</label>
          <label class="flex items-center gap-2 text-muted"><input v-model="extract" type="checkbox" class="accent-accent" /> Extract archives</label>
          <label class="flex items-center gap-2 text-muted"><input v-model="organize" type="checkbox" class="accent-accent" /> Organize when finished</label>
        </div>
        <p v-if="error" class="text-red" role="alert">{{ error }}</p>
        <!-- How finished intakes went, also ones started elsewhere (Click'n'Load, the API). -->
        <div v-for="n in live.intakeNotices" :key="n.id" class="rounded-md border border-red/30 bg-red/5 p-3 text-xs" role="alert">
          <div class="mb-1 flex items-center gap-2 font-semibold text-red">
            <span class="flex-1">{{ n.error ?? `${n.rejected.length} link${n.rejected.length === 1 ? '' : 's'} not added` }}</span>
            <button type="button" class="rounded p-0.5 text-faint hover:text-text" aria-label="Dismiss" @click="live.intakeNotices.splice(live.intakeNotices.indexOf(n), 1)"><Icon name="x" :size="13" /></button>
          </div>
          <div v-for="r in n.rejected" :key="r.url" class="num truncate text-muted" :title="r.url">{{ r.reason }} · {{ r.url }}</div>
        </div>
      </div>
      <div class="flex items-center gap-3 rounded-b-md border-t border-line bg-panel-2 px-5 py-3">
        <span class="text-muted">{{ urls.length }} link{{ urls.length === 1 ? '' : 's' }}</span>
        <div class="flex-1" />
        <button class="btn btn-primary" :disabled="busy('add') || !urls.length">{{ busy('add') ? 'Adding…' : 'Add links' }}</button>
      </div>
    </form>

    <div class="card flex flex-col self-start">
      <div class="card-head">
        Staged <span class="font-normal text-muted">· {{ staged.length }} package{{ staged.length === 1 ? '' : 's' }}</span>
        <div class="flex-1" />
        <button v-if="mergeable.length > 1" class="btn h-[28px] px-2.5 text-xs font-medium" :disabled="busy('staged')" :title="`All links into ${mergeable[0]!.name}`" @click="merge">
          Merge {{ mergeable.length }} packages
        </button>
      </div>
      <p v-if="mergeError" class="px-5 pb-2 text-xs text-red" role="alert">{{ mergeError }}</p>
      <StagedPackage
        v-for="p in staged"
        :key="p.id"
        :pkg="p"
        :download-dir="downloadDir"
        :organize-default="globalOrganize"
        :extract-default="extractOn"
        :selected="selected.has(p.id)"
        :selectable="staged.length > 1"
        @update:selected="(on) => select(p.id, on)"
      />
      <!-- Links still with their hosters: listed, checked or decrypted before they're grouped.
           Below the staged packages, where its packages will appear, and as tall as a package
           row, so the list doesn't jump when it turns into packages. -->
      <div v-for="i in intakes" :key="i.id" class="flex items-start gap-3 border-t border-line px-5 py-3 text-muted" aria-live="polite">
        <span class="mt-0.5 grid size-5 shrink-0 place-items-center"><Icon name="refresh" :size="14" class="motion-safe:animate-spin" /></span>
        <div class="min-w-0 flex-1">
          <div class="flex h-6 items-center truncate text-[14px] font-semibold" :class="i.name ? 'text-text' : ''">{{ i.name ?? (i.links ? 'New links' : 'Container') }}</div>
          <div class="mt-1 truncate text-xs">{{ i.links ? `checking ${i.links} link${i.links === 1 ? '' : 's'} with the hosters…` : 'decrypting…' }}</div>
        </div>
        <span class="h-[30px]" aria-hidden="true" />
      </div>
      <div v-if="!staged.length && !intakes.length" class="border-t border-line px-5 py-10 text-center text-muted">
        Added links are checked and grouped here for review.
      </div>
      <!-- Already there while the first links are checked, so it doesn't pop in under them. -->
      <div v-if="staged.length || intakes.length" class="flex items-center gap-3 rounded-b-md border-t border-line bg-panel-2 px-5 py-3">
        <span class="num text-muted">{{ bytes(stagedSize) }} total</span>
        <div class="flex-1" />
        <button class="btn" title="Add to Downloads paused" :disabled="busy('staged') || !staged.length" @click="confirmAll(false)">Add all</button>
        <button class="btn btn-primary" :disabled="busy('staged') || !staged.length" @click="confirmAll(true)">Start all</button>
      </div>
    </div>
  </section>
</template>
