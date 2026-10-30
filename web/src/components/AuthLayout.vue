<script setup lang="ts">
import Logo from './Logo.vue'

defineProps<{ title: string; subtitle: string }>()
</script>

<template>
  <main class="grid min-h-dvh place-items-center px-4">
    <div class="w-full max-w-sm">
      <Logo class="mb-8 justify-center" />
      <div class="rounded-2xl border border-line bg-panel p-6 shadow-sm">
        <h1 class="text-lg font-semibold tracking-tight">{{ title }}</h1>
        <p class="mt-1 text-muted">{{ subtitle }}</p>
        <div class="mt-6"><slot /></div>
      </div>
    </div>
  </main>
</template>
