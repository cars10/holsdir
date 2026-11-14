<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { api, errorMessage, type Schemas } from '../api/client'
import Icon from './Icon.vue'

const events = [
  '*',
  'links_added',
  'package_queued',
  'download_started',
  'file_done',
  'download_done',
  'extraction_done',
  'extraction_failed',
  'package_finished',
  'package_failed',
  'queue_empty',
]

const hooks = ref<Schemas['Hook'][]>([])
const timeout = ref(600)
const saved = ref(false)
const error = ref<string | null>(null)

onMounted(async () => {
  const { data } = await api.GET('/api/v1/settings')
  hooks.value = data?.hooks ?? []
  timeout.value = data?.hook_timeout_secs ?? 600
})

async function save() {
  error.value = null
  const { data, error: err } = await api.PATCH('/api/v1/settings', {
    body: { hooks: hooks.value.filter((h) => h.command.trim()), hook_timeout_secs: timeout.value },
  })
  if (err) {
    error.value = errorMessage(err)
    return
  }
  hooks.value = data.hooks
  saved.value = true
  setTimeout(() => (saved.value = false), 1500)
}
</script>

<template>
  <form class="card max-w-3xl" @submit.prevent="save">
    <div class="px-4 pt-4 font-semibold">Hooks</div>
    <p class="px-4 pt-1 text-muted">
      Shell commands run in the background on events. Context comes as <code class="num">HOLSDIR_*</code> environment variables and JSON on stdin; output goes to the package log.
      Examples are in <code class="num">examples/hooks</code>.
    </p>
    <div class="flex flex-col gap-2 p-4">
      <div v-for="(h, i) in hooks" :key="i" class="flex items-center gap-2">
        <input v-model="h.enabled" type="checkbox" class="accent-accent" :aria-label="`Enable hook ${i + 1}`" />
        <select v-model="h.event" class="input w-44 shrink-0">
          <option v-for="e in events" :key="e" :value="e">{{ e === '*' ? 'every event' : e }}</option>
        </select>
        <input v-model="h.command" class="input num" placeholder="/scripts/notify.sh" />
        <button type="button" class="btn h-[34px] px-2 text-muted" :aria-label="`Remove hook ${i + 1}`" @click="hooks.splice(i, 1)"><Icon name="trash" :size="14" /></button>
      </div>
      <div v-if="!hooks.length" class="text-faint">No hooks.</div>
    </div>
    <div class="flex items-center gap-3 px-4 pb-4">
      <button type="button" class="btn" @click="hooks.push({ event: 'package_finished', command: '', enabled: true })">Add hook</button>
      <label class="flex items-center gap-2 text-muted">Timeout <input v-model.number="timeout" type="number" min="1" class="input num h-[30px] w-20" /> s</label>
      <div class="flex-1" />
      <span v-if="saved" class="text-accent">Saved</span>
      <span v-if="error" class="text-red" role="alert">{{ error }}</span>
      <button class="btn btn-primary">Save</button>
    </div>
  </form>
</template>
