<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { api, errorMessage, type Schemas } from '../api/client'

const form = ref<Schemas['Settings'] | null>(null)
const saved = ref(false)
const error = ref<string | null>(null)

onMounted(async () => {
  const { data } = await api.GET('/api/v1/settings')
  form.value = data ?? null
})

async function save() {
  if (!form.value) return
  error.value = null
  const { max_parallel_downloads, max_conns_per_file, speed_limit_kib, max_retries, auto_confirm, direct_http } = form.value
  const { data, error: err } = await api.PATCH('/api/v1/settings', {
    body: { max_parallel_downloads, max_conns_per_file, speed_limit_kib, max_retries, auto_confirm, direct_http },
  })
  if (err) {
    error.value = errorMessage(err)
    return
  }
  form.value = data
  saved.value = true
  setTimeout(() => (saved.value = false), 1500)
}

const fields = [
  { key: 'max_parallel_downloads', label: 'Parallel downloads', hint: '1–64' },
  { key: 'max_conns_per_file', label: 'Connections per file', hint: '1–32, hosters may lower it' },
  { key: 'speed_limit_kib', label: 'Speed limit (KiB/s)', hint: '0 = unlimited' },
  { key: 'max_retries', label: 'Retries', hint: 'for temporary errors' },
] as const
</script>

<template>
  <form v-if="form" class="card max-w-3xl" @submit.prevent="save">
    <div class="px-4 pt-4 font-semibold">Downloads</div>
    <p class="px-4 pt-1 text-muted">Changes apply immediately, also to running downloads.</p>
    <div class="grid gap-4 p-4 sm:grid-cols-2">
      <div v-for="f in fields" :key="f.key">
        <label class="label" :for="f.key">{{ f.label }}</label>
        <input :id="f.key" v-model.number="form[f.key]" type="number" min="0" class="input num" />
        <div class="mt-1 text-xs text-faint">{{ f.hint }}</div>
      </div>
    </div>
    <div class="flex flex-col gap-2 px-4 pb-4 text-muted">
      <label class="flex items-center gap-2"><input v-model="form.auto_confirm" type="checkbox" class="accent-accent" /> Start added links immediately (skip review)</label>
      <label class="flex items-center gap-2"><input v-model="form.direct_http" type="checkbox" class="accent-accent" /> Accept plain http(s) links from hosts without a plugin</label>
    </div>
    <div class="flex items-center gap-3 px-4 pb-4">
      <button class="btn btn-primary">Save</button>
      <span v-if="saved" class="text-accent">Saved</span>
      <span v-if="error" class="text-red" role="alert">{{ error }}</span>
    </div>
  </form>
</template>
