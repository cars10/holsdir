<script setup lang="ts">
// Select-all checkbox for a card's title row, lined up with the package rows' checkboxes: those
// sit after the expand arrow, so a spacer as wide as the arrow comes first (as in PackageItem).
// The title row needs the rows' padding too: px-4 sm:px-5.
defineProps<{ all: boolean; some: boolean; label: string }>()
const emit = defineEmits<{ change: [on: boolean] }>()
</script>

<template>
  <div class="flex shrink-0 items-center gap-2">
    <span class="w-3.5" aria-hidden="true" />
    <input
      type="checkbox"
      class="accent-accent"
      :checked="all"
      :indeterminate="some"
      :aria-label="label"
      @change="emit('change', ($event.target as HTMLInputElement).checked)"
    />
  </div>
</template>
