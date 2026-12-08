<script setup lang="ts">
// The field for a file's new link, opened inside the file's row (ProblemPanel, StagedPackage).
import { ref } from 'vue'
import { api, errorMessage } from '../api/client'
import { useBusy } from '../busy'

const props = defineProps<{ file: { id: string; name: string } }>()
const emit = defineEmits<{ close: [] }>()
const { busy, run } = useBusy()
const url = ref('')
const error = ref<string | null>(null)
const vFocus = { mounted: (el: HTMLElement) => el.focus() }

const replace = () =>
  run('replace', async () => {
    const res = await api.POST('/api/v1/links/{id}/replace', { params: { path: { id: props.file.id } }, body: { url: url.value } })
    if (res.error) error.value = errorMessage(res.error)
    else emit('close')
  })
</script>

<template>
  <form class="grid grid-cols-2 gap-2 pt-1 pb-1.5 text-[13px] sm:flex sm:flex-wrap" @submit.prevent="replace" @keydown.esc="emit('close')">
    <!-- 16px on phones: iOS zooms into anything smaller. -->
    <input v-model="url" v-focus type="url" required class="input col-span-2 h-10 bg-panel text-base sm:h-8 sm:w-0 sm:flex-1 sm:text-[13px]" placeholder="Paste a link to the same file" autocomplete="off" :aria-label="`New link for ${file.name}`" />
    <button class="btn btn-primary h-10 sm:h-8" :disabled="busy('replace')">Replace</button>
    <button type="button" class="btn h-10 sm:h-8" @click="emit('close')">Cancel</button>
    <p v-if="error" class="col-span-2 w-full text-xs text-red" role="alert">{{ error }}</p>
  </form>
</template>
