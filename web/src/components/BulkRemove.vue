<script setup lang="ts">
// "Remove N" for the ticked packages on Up next and Downloads. Like each row's trash button:
// finished packages go at once (their files stay), unfinished ones ask first, since their
// partial files are deleted.
import { computed, ref } from 'vue'
import { api, errorMessage, type Schemas } from '../api/client'
import { useBusy } from '../busy'

const props = defineProps<{ packages: Schemas['PackageView'][] }>()
const { busy, run } = useBusy()
const error = ref<string | null>(null)
const armed = ref(false)
const unfinished = computed(() => props.packages.some((p) => !p.finished_at))

function click() {
  if (unfinished.value && !armed.value) {
    armed.value = true
    setTimeout(() => (armed.value = false), 3000)
    return
  }
  armed.value = false
  // All at once: each package is independent.
  return run('remove', async () => {
    const res = await Promise.all(
      props.packages.map((p) => api.DELETE('/api/v1/packages/{id}', { params: { path: { id: p.id }, query: { delete_files: false } } })),
    )
    const err = res.find((r) => r.error)?.error
    error.value = err ? errorMessage(err) : null
  })
}
</script>

<template>
  <span v-if="error" class="truncate text-xs normal-case text-red" role="alert" :title="error">{{ error }}</span>
  <button
    class="btn h-[28px] px-2.5 text-xs font-medium"
    :class="armed ? 'text-red' : 'hover:text-red'"
    :disabled="busy('remove')"
    :title="unfinished ? 'Remove (deletes partial files)' : 'Remove from list (keeps files)'"
    @click="click"
  >
    {{ armed ? `Remove ${packages.length}? Deletes partial files` : `Remove ${packages.length}` }}
  </button>
</template>
