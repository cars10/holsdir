<script setup lang="ts">
import Logo from './Logo.vue'

defineProps<{ title: string; subtitle: string }>()
</script>

<template>
  <main class="grid min-h-dvh place-items-center px-4 py-10">
    <div class="w-full max-w-md">
      <Logo class="mb-8 justify-center" />
      <div class="card border-line-2 p-8">
        <h1 class="text-xl font-semibold">{{ title }}</h1>
        <p class="mt-2 text-muted">{{ subtitle }}</p>
        <div class="mt-8"><slot /></div>
      </div>
    </div>
  </main>
</template>
