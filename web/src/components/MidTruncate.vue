<script setup lang="ts">
// Cuts long names in the middle ("American.Horror…SAUERKRAUT.part03.rar"): the end is what tells
// release files and paths apart. The tail never shrinks; the head takes the ellipsis.
// A tap shows it whole: phones have no hover title. A mouse has the title, and wrapping the
// name on a click would only jump the row.
import { computed, ref } from 'vue'

const props = withDefaults(defineProps<{ text: string; tail?: number }>(), { tail: 20 })
const cut = computed(() => Math.max(0, props.text.length - props.tail))
const whole = ref(false)
const coarse = matchMedia('(pointer: coarse)').matches
</script>

<template>
  <span v-if="whole" class="block min-w-0 break-all" @click="whole = false">{{ text }}</span>
  <span v-else class="flex min-w-0 overflow-hidden" :title="text" @click="whole = coarse">
    <span class="truncate">{{ text.slice(0, cut) }}</span>
    <span class="shrink-0 whitespace-pre">{{ text.slice(cut) }}</span>
  </span>
</template>
