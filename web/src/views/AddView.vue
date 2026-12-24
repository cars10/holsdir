<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { api, errorMessage } from '../api/client'
import StagedList from '../components/StagedList.vue'
import Icon from '../components/Icon.vue'
import { useLive } from '../stores/live'
import { useDefaults } from '../stores/defaults'
import { dragging, incoming } from '../intake'
import { useBusy } from '../busy'

const live = useLive()
const text = ref('')
const name = ref('')
const password = ref('')
// Start at the global settings; only a different choice is sent as a per-package override.
const defaults = useDefaults()
const organize = ref(false)
const extract = ref(false)
const autostart = ref(false)
watch(() => defaults.organize, (v) => (organize.value = v), { immediate: true })
watch(() => defaults.extract, (v) => (extract.value = v), { immediate: true })
watch(() => defaults.autostart, (v) => (autostart.value = v), { immediate: true })
const organizeOverride = () => (organize.value === defaults.organize ? null : organize.value)
const extractOverride = () => (extract.value === defaults.extract ? null : extract.value)
const autostartOverride = () => (autostart.value === defaults.autostart ? null : autostart.value)

const { busy, run } = useBusy()

const error = ref<string | null>(null)

// Mirrors the server's extraction so the count updates while typing.
const urls = computed(() => [...new Set(text.value.match(/https?:\/\/[^\s"'<>[\]]+/g) ?? [])])

async function submit() {
  error.value = null
  const body = { text: text.value, name: name.value || null, password: password.value || null, autostart: autostartOverride(), extract: extractOverride(), organize: organizeOverride(), background: true }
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
    (await run('add', () => api.POST('/api/v1/containers/dlc', { body: { content, autostart: autostartOverride(), extract: extractOverride(), organize: organizeOverride(), background: true } }))) ?? {}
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

</script>

<template>
  <section class="grid grid-cols-1 gap-6 lg:grid-cols-[420px_minmax(0,1fr)]">
    <form class="card self-start" @submit.prevent="submit">
      <div class="card-head border-b border-line">Paste anything <span class="hidden font-normal text-muted sm:inline">· URLs are extracted</span></div>
      <div class="flex flex-col gap-3 p-5">
        <textarea
          v-model="text"
          @keydown.enter.ctrl.exact.prevent="!busy('add') && urls.length && submit()"
          @keydown.enter.meta.exact.prevent="!busy('add') && urls.length && submit()"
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
          <label v-if="defaults.organize" class="flex items-center gap-2 text-muted"><input v-model="organize" type="checkbox" class="accent-accent" /> Organize when finished</label>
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

    <StagedList class="self-start" />
  </section>
</template>
