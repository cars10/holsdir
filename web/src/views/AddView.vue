<script setup lang="ts">
import { computed, ref } from 'vue'
import { useRouter } from 'vue-router'
import { api, errorMessage } from '../api/client'

const router = useRouter()
const text = ref('')
const name = ref('')
const password = ref('')
const error = ref<string | null>(null)
const busy = ref(false)

// Pulls every http(s) URL out of pasted text (forum posts, notes, one per line...).
const urls = computed(() => [...new Set(text.value.match(/https?:\/\/[^\s"'<>]+/g) ?? [])])

async function submit() {
  busy.value = true
  error.value = null
  const { error: err } = await api.POST('/api/v1/packages', {
    body: { urls: urls.value, name: name.value || null, password: password.value || null },
  })
  busy.value = false
  if (err) {
    error.value = errorMessage(err)
    return
  }
  router.push('/downloads')
}
</script>

<template>
  <form class="card max-w-3xl" @submit.prevent="submit">
    <div class="px-4 pt-4 font-semibold">Paste links <span class="font-normal text-muted">· URLs are extracted from any text</span></div>
    <div class="flex flex-col gap-4 p-4">
      <textarea
        v-model="text"
        class="num min-h-56 w-full resize-y rounded-[10px] border border-line bg-panel-2 p-3 text-[12px] leading-relaxed outline-none focus:border-accent"
        placeholder="https://example.com/file.part1.rar&#10;https://example.com/file.part2.rar"
        autofocus
      />
      <div class="grid gap-4 sm:grid-cols-2">
        <div>
          <label class="label" for="name">Package name</label>
          <input id="name" v-model="name" class="input" placeholder="auto (from file names)" />
        </div>
        <div>
          <label class="label" for="pw">Archive password</label>
          <input id="pw" v-model="password" class="input num" autocomplete="off" />
        </div>
      </div>
      <p v-if="error" class="text-red" role="alert">{{ error }}</p>
    </div>
    <div class="flex items-center gap-3 rounded-b-[14px] border-t border-line bg-panel-2 px-4 py-3">
      <span class="text-muted">{{ urls.length }} link{{ urls.length === 1 ? '' : 's' }} found</span>
      <div class="flex-1" />
      <button class="btn btn-primary" :disabled="busy || !urls.length">Add package</button>
    </div>
  </form>
</template>
