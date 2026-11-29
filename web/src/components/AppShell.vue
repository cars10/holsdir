<script setup lang="ts">
import { onMounted, onUnmounted, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import Icon from './Icon.vue'
import Logo from './Logo.vue'
import DownloadBar from './DownloadBar.vue'
import { useAuth } from '../stores/auth'
import { useLive } from '../stores/live'
import { useDefaults } from '../stores/defaults'
import { theme, toggleTheme } from '../theme'
import { dragging, listenGlobally } from '../intake'

const nav = [
  { label: 'Dashboard', icon: 'dashboard', to: '/' },
  { label: 'Downloads', icon: 'downloads', to: '/downloads' },
  { label: 'Add links', icon: 'add', to: '/add' },
  { label: 'Settings', icon: 'settings', to: '/settings' },
] as const

// '/' only on the dashboard itself; the others also cover their sub-pages (/settings/accounts).
const route = useRoute()
const isActive = (to: string) => (to === '/' ? route.path === '/' : route.path.startsWith(to))

const auth = useAuth()
const live = useLive()
const router = useRouter()

onMounted(live.connect)
const defaults = useDefaults()
watch(() => route.name, defaults.load, { immediate: true })
onUnmounted(live.disconnect)
const stopIntake = listenGlobally(router)
onUnmounted(stopIntake)

async function logout() {
  live.disconnect()
  await auth.logout()
  router.push({ name: 'login' })
}
</script>

<template>
  <div class="min-h-dvh pb-[160px] lg:pb-[88px]">
    <header class="sticky top-0 z-30 border-b border-line bg-bg/85 backdrop-blur-md">
      <div class="mx-auto flex h-14 max-w-[1400px] items-center gap-10 px-4 md:px-10">
        <RouterLink :to="{ name: 'dashboard' }" class="rounded-md" aria-label="Dashboard"><Logo /></RouterLink>
        <nav class="hidden h-full items-stretch lg:flex" aria-label="Main">
          <RouterLink
            v-for="item in nav"
            :key="item.label"
            :to="item.to"
            class="focus-inset relative flex items-center px-3.5 font-medium text-muted transition-colors duration-100 after:absolute after:inset-x-3.5 after:bottom-[-1px] after:h-0.5 after:bg-transparent hover:text-text"
            :class="{ 'text-text! after:bg-accent!': isActive(item.to) }"
          >
            {{ item.label }}
            <span v-if="item.to === '/add' && live.staged.length" class="num ml-1.5 inline-flex h-[18px] min-w-[18px] items-center justify-center rounded-xs bg-accent/15 px-1 text-[11px] font-semibold text-accent" :title="`${live.staged.length} staged`">{{ live.staged.length }}</span>
          </RouterLink>
        </nav>
        <div class="flex-1" />
        <span class="caps flex items-center gap-2" :class="live.connected ? 'text-muted' : 'text-amber!'" :title="live.connected ? 'Connected to the server' : 'Connection lost, reconnecting'">
          <span class="size-1.5 rounded-xs" :class="live.connected ? 'bg-green' : 'animate-pulse bg-amber'" />{{ live.connected ? 'live' : 'offline' }}
        </span>
        <div class="flex items-center gap-1">
          <button
            class="grid size-9 place-items-center rounded-md text-muted hover:bg-panel-2 hover:text-text"
            :aria-label="theme === 'dark' ? 'Switch to light theme' : 'Switch to dark theme'"
            :title="theme === 'dark' ? 'Light theme' : 'Dark theme'"
            @click="toggleTheme"
          >
            <Icon :name="theme === 'dark' ? 'moon' : 'sun'" />
          </button>
          <button class="grid size-9 place-items-center rounded-md text-muted hover:bg-panel-2 hover:text-text" aria-label="Log out" title="Log out" @click="logout">
            <Icon name="logout" />
          </button>
        </div>
      </div>
    </header>

    <main class="mx-auto flex max-w-[1400px] flex-col gap-6 px-4 pt-6 pb-10 md:gap-8 md:px-10 md:pt-12">
      <div v-if="$route.meta.title">
        <h1 class="text-[28px] leading-tight font-semibold tracking-tight">{{ $route.meta.title }}</h1>
        <p class="mt-2 text-[15px] text-muted">{{ $route.meta.hint }}</p>
      </div>
      <RouterView />
    </main>

    <DownloadBar />

    <div v-if="dragging" class="pointer-events-none fixed inset-0 z-50 grid place-items-center bg-bg/70 backdrop-blur-sm">
      <div class="rounded-2xl border-2 border-dashed border-accent bg-panel px-8 py-6 text-center">
        <div class="font-semibold">Drop to add</div>
        <div class="text-xs text-muted">a .dlc container or links</div>
      </div>
    </div>

    <nav class="fixed inset-x-0 bottom-0 z-20 grid h-[72px] grid-cols-4 border-t border-line bg-panel pb-3 lg:hidden">
      <RouterLink
        v-for="item in nav"
        :key="item.label"
        :to="item.to"
        class="flex flex-col items-center justify-center gap-1 text-[10.5px] font-medium text-faint"
        :class="{ '!text-accent': isActive(item.to) }"
      >
        <span class="relative">
          <Icon :name="item.icon" :size="22" />
          <span v-if="item.to === '/add' && live.staged.length" class="num absolute -top-1 -right-2.5 inline-flex h-[15px] min-w-[15px] items-center justify-center rounded-xs bg-accent-fill px-0.5 text-[10px] font-semibold text-accent-ink">{{ live.staged.length }}</span>
        </span>
        {{ item.label }}
      </RouterLink>
    </nav>
  </div>
</template>
