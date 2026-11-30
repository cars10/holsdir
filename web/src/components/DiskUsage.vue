<script setup lang="ts">
import { computed } from 'vue'
import type { Schemas } from '../api/client'
import { bytes } from '../format'
import { barClass } from '../packageState'

const props = defineProps<{ disk: Schemas['Disk']; label?: string }>()

// Red under 5 % free, amber under 15 %.
const tone = computed(() => {
  const free = props.disk.total ? props.disk.free / props.disk.total : 1
  return free < 0.05 ? 'red' : free < 0.15 ? 'amber' : 'green'
})
</script>

<template>
  <p v-if="!label" class="text-xs text-faint" :title="disk.path">
    <span :class="{ red: 'text-red', amber: 'text-amber', green: 'text-muted' }[tone]">{{ bytes(disk.free) }} free</span> of {{ bytes(disk.total) }}
  </p>
  <div v-else :title="`${disk.path} · ${bytes(disk.total - disk.free)} of ${bytes(disk.total)} used`">
    <div class="flex items-baseline gap-2">
      <span class="min-w-0 flex-1 truncate text-xs text-muted">{{ label }}</span>
      <span class="num shrink-0 text-xs" :class="{ red: 'text-red', amber: 'text-amber', green: 'text-text' }[tone]">{{ bytes(disk.free) }} free</span>
    </div>
    <div class="mt-1 h-1 overflow-hidden rounded-xs bg-line">
      <div class="h-full rounded-xs" :class="tone === 'green' ? 'bg-faint' : barClass[tone]" :style="{ width: `${disk.total ? ((disk.total - disk.free) / disk.total) * 100 : 0}%` }" />
    </div>
  </div>
</template>
