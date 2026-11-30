<script setup lang="ts">
const on = defineModel<boolean>({ required: true })
defineProps<{ label: string }>()
</script>

<template>
  <button type="button" role="switch" :aria-checked="on" class="flex items-center gap-3 font-medium" @click="on = !on">
    <span class="relative h-5 w-9 shrink-0 rounded-full transition-colors duration-100" :class="on ? 'bg-accent' : 'bg-line'">
      <span class="absolute top-0.5 left-0.5 size-4 rounded-full bg-white shadow transition-transform duration-100" :class="on && 'translate-x-4'" />
    </span>
    {{ label }}
  </button>
</template>
