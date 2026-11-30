<script setup lang="ts">
// Cuts long names in the middle ("American.Horror…SAUERKRAUT.part03.rar"): the end is what tells
// release files and paths apart. The tail never shrinks; the head takes the ellipsis.
import { computed } from 'vue'

const props = withDefaults(defineProps<{ text: string; tail?: number }>(), { tail: 20 })
const cut = computed(() => Math.max(0, props.text.length - props.tail))
</script>

<template>
  <span class="flex min-w-0 overflow-hidden" :title="text">
    <span class="truncate">{{ text.slice(0, cut) }}</span>
    <span class="shrink-0 whitespace-pre">{{ text.slice(cut) }}</span>
  </span>
</template>
