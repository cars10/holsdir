<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { api, errorMessage, type Schemas } from '../api/client'
import StagedPackage from '../components/StagedPackage.vue'
import Icon from '../components/Icon.vue'
import { bytes } from '../format'
import { useLive } from '../stores/live'
import { dragging, incoming } from '../intake'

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
async function merge() {
  const [target, ...rest] = mergeable.value
  if (!target) return
  const ids = rest.flatMap((p) => p.files.map((f) => f.id))
  const { error: err } = await api.POST('/api/v1/links/move', { body: { ids, package_id: target.id } })
  mergeError.value = err ? errorMessage(err) : null
  if (!err) selected.value = new Set([target.id])
}


const error = ref<string | null>(null)
const busy = ref(false)
const rejected = ref<Schemas['Rejected'][]>([])

// Mirrors the server's extraction so the count updates while typing.
const urls = computed(() => [...new Set(text.value.match(/https?:\/\/[^\s"'<>[\]]+/g) ?? [])])
const staged = computed(() => live.list.filter((p) => p.staged))
const stagedSize = computed(() => staged.value.flatMap((p) => p.files).reduce((s, f) => s + (f.size ?? 0), 0))

function done(res: Schemas['IntakeResult']) {
  rejected.value = res.rejected
  text.value = ''
  name.value = ''
  password.value = ''
}

async function submit() {
  busy.value = true
  error.value = null
  const { data, error: err } = await api.POST('/api/v1/packages', {
    body: { text: text.value, name: name.value || null, password: password.value || null, autostart: autostart.value, extract: extractOverride(), organize: organizeOverride() },
  })
  busy.value = false
  if (err) error.value = errorMessage(err)
  else done(data)
}

async function importDlc(file: File) {
  if (!file.name.toLowerCase().endsWith('.dlc')) {
    error.value = `${file.name} is not a .dlc container`
    return
  }
  busy.value = true
  error.value = null
  const { data, error: err } = await api.POST('/api/v1/containers/dlc', {
    body: { content: await file.text(), autostart: autostart.value, extract: extractOverride(), organize: organizeOverride() },
  })
  busy.value = false
  if (err) error.value = errorMessage(err)
  else done(data)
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

// start=false puts it into Downloads paused, to be started from there.
async function confirm(id: string, start: boolean) {
  await api.POST('/api/v1/packages/{id}/confirm', { params: { path: { id }, query: { start } } })
}

async function confirmAll(start: boolean) {
  for (const p of staged.value) await confirm(p.id, start)
}


</script>

<template>
  <section class="grid gap-4 lg:grid-cols-[420px_1fr]">
    <form class="card self-start" @submit.prevent="submit">
      <div class="px-4 pt-4 font-semibold">Paste anything <span class="font-normal text-muted">· URLs are extracted</span></div>
      <div class="flex flex-col gap-3 p-4">
        <textarea
          v-model="text"
          class="num min-h-48 w-full resize-y rounded-[10px] border border-line bg-panel-2 p-3 text-[12px] leading-relaxed outline-none focus:border-accent"
          placeholder="https://ddownload.com/…&#10;https://1fichier.com/?…"
        />
        <label
          class="flex cursor-pointer items-center gap-3 rounded-xl border-[1.5px] border-dashed p-4 text-muted"
          :class="dragging ? 'border-accent bg-accent/5' : 'border-line-2'"
        >
          <span class="grid size-10 place-items-center rounded-[10px] bg-violet/12 text-violet"><Icon name="logs" :size="18" /></span>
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
        <div v-if="rejected.length" class="rounded-lg border border-red/30 bg-red/5 p-3 text-xs">
          <div class="mb-1 font-semibold text-red">{{ rejected.length }} link{{ rejected.length === 1 ? '' : 's' }} not added</div>
          <div v-for="r in rejected" :key="r.url" class="num truncate text-muted" :title="r.url">{{ r.reason }} · {{ r.url }}</div>
        </div>
      </div>
      <div class="flex items-center gap-3 rounded-b-[14px] border-t border-line bg-panel-2 px-4 py-3">
        <span class="text-muted">{{ urls.length }} link{{ urls.length === 1 ? '' : 's' }}</span>
        <div class="flex-1" />
        <button class="btn btn-primary" :disabled="busy || !urls.length">{{ busy ? 'Adding…' : 'Add links' }}</button>
      </div>
    </form>

    <div class="card flex flex-col self-start">
      <div class="flex items-center gap-2 px-4 pt-4 pb-3 font-semibold">
        Staged <span class="font-normal text-muted">· {{ staged.length }} package{{ staged.length === 1 ? '' : 's' }}</span>
        <div class="flex-1" />
        <button v-if="mergeable.length > 1" class="btn h-[28px] px-2.5 text-xs font-medium" :title="`All links into ${mergeable[0]!.name}`" @click="merge">
          Merge {{ mergeable.length }} packages
        </button>
      </div>
      <p v-if="mergeError" class="px-4 pb-2 text-xs text-red" role="alert">{{ mergeError }}</p>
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
      <div v-if="!staged.length" class="border-t border-line px-4 py-10 text-center text-muted">
        Added links are checked and grouped here for review.
      </div>
      <div v-if="staged.length" class="flex items-center gap-3 rounded-b-[14px] border-t border-line bg-panel-2 px-4 py-3">
        <span class="num text-muted">{{ bytes(stagedSize) }} total</span>
        <div class="flex-1" />
        <button class="btn" title="Add to Downloads paused" @click="confirmAll(false)">Add all</button>
        <button class="btn btn-primary" @click="confirmAll(true)">Start all</button>
      </div>
    </div>
  </section>
</template>
