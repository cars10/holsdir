<script setup lang="ts">
import type { Schemas } from '../api/client'
import DiskUsage from './DiskUsage.vue'
import Icon from './Icon.vue'

// `detailed` (setup summary) also lists the checks that passed, not only the problems.
defineProps<{ disk: Schemas['Disk']; detailed?: boolean }>()
</script>

<template>
  <div class="mt-1 flex flex-col gap-1">
    <DiskUsage :disk="disk" />
    <ul v-if="detailed" class="flex flex-wrap gap-x-4 gap-y-1 text-[13px]">
      <li class="flex items-center gap-1.5" :class="disk.writable ? 'text-muted' : 'text-red'">
        <Icon :name="disk.writable ? 'check' : 'x'" :size="14" :class="disk.writable && 'text-green'" />{{ disk.writable ? 'Writable' : 'Not writable' }}
      </li>
      <li v-if="disk.mounted !== null && disk.mounted !== undefined" class="flex items-center gap-1.5" :class="disk.mounted ? 'text-muted' : 'text-amber'">
        <Icon :name="disk.mounted ? 'check' : 'alert'" :size="14" :class="disk.mounted && 'text-green'" />{{ disk.mounted ? 'Volume mounted' : 'No volume mounted' }}
      </li>
    </ul>
    <p v-if="!disk.writable" class="text-[13px] text-red" role="alert">holsdir can't write to this folder. Check its owner and permissions.</p>
    <div v-else-if="disk.mounted === false" class="rounded-md border border-amber/40 bg-amber/10 p-3 text-[13px]" role="status">
      <p class="text-amber">No volume mounted here: files are lost when the container is recreated.</p>
      <code class="num mt-1 block text-text select-all">- /path/on/your/host:{{ disk.path }}</code>
    </div>
  </div>
</template>
