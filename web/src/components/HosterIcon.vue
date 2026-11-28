<script setup lang="ts">
import { computed } from 'vue'

const props = defineProps<{ url: string; title?: string }>()

// shortcut: the browser loads the hoster's own /favicon.ico; proxy and cache it server-side if that ever matters.
const src = computed(() => {
  try {
    return `${new URL(props.url).origin}/favicon.ico`
  } catch {
    return ''
  }
})

function hide(e: Event) {
  ;(e.target as HTMLImageElement).style.visibility = 'hidden' // keeps the name aligned with its neighbours
}
</script>

<template>
  <img :src="src" alt="" width="14" height="14" loading="lazy" class="size-3.5 shrink-0" :title="title" @error="hide" />
</template>
