<script setup lang="ts">
import { onMounted, onUnmounted } from 'vue'
import { useRouter } from 'vue-router'
import Icon from './Icon.vue'
import Logo from './Logo.vue'
import DownloadBar from './DownloadBar.vue'
import { useAuth } from '../stores/auth'
import { useLive } from '../stores/live'
import { theme, toggleTheme } from '../theme'
import { dragging, listenGlobally } from '../intake'

// Entries without a route arrive in later milestones; they're shown so the layout is final.
const nav = [
  { label: 'Dashboard', icon: 'dashboard', to: '/' },
  { label: 'Downloads', icon: 'downloads', to: '/downloads' },
  { label: 'Add links', icon: 'add', to: '/add' },
  { label: 'Accounts', icon: 'accounts', to: '/accounts' },
  { label: 'History', icon: 'history' },
  { label: 'Logs', icon: 'logs', to: '/logs' },
  { label: 'Settings', icon: 'settings', to: '/settings' },
] as const

const auth = useAuth()
const live = useLive()
const router = useRouter()

onMounted(live.connect)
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
  <div class="grid min-h-dvh md:grid-cols-[232px_1fr]">
    <aside class="sticky top-0 hidden h-dvh flex-col gap-1 border-r border-line bg-panel px-3 pt-[18px] pb-6 md:flex">
      <Logo class="px-2 pt-1 pb-[18px]" />
      <nav class="flex flex-col gap-1">
        <template v-for="item in nav" :key="item.label">
          <RouterLink
            v-if="'to' in item"
            :to="item.to"
            class="flex items-center gap-2.5 rounded-md border-l-2 border-transparent px-2.5 py-2 font-medium text-muted transition-colors hover:bg-panel-2 hover:text-text"
            exact-active-class="border-accent! bg-accent/10 text-accent!"
          >
            <Icon :name="item.icon" />{{ item.label }}
          </RouterLink>
          <span v-else class="flex cursor-default items-center gap-2.5 rounded-md border-l-2 border-transparent px-2.5 py-2 font-medium text-faint" title="Coming soon">
            <Icon :name="item.icon" />{{ item.label }}
          </span>
        </template>
      </nav>
      <div v-if="auth.status?.auth_enabled" class="mt-auto">
        <button class="flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 font-medium text-muted hover:text-text" @click="logout">
          <Icon name="logout" />Log out
        </button>
      </div>
    </aside>

    <!-- Bottom padding clears the fixed download bar (and the mobile nav below it). -->
    <div class="flex min-w-0 flex-col pb-[180px] md:pb-[110px]">
      <header class="sticky top-0 z-10 flex h-[60px] items-center gap-3 border-b border-line bg-panel/85 px-4 backdrop-blur-md md:px-6">
        <Logo class="md:hidden" />
        <h1 class="pixel hidden text-base uppercase md:block"><span class="text-accent">&gt;</span> {{ String($route.name ?? '') }}<span class="animate-pulse text-accent">_</span></h1>
        <div class="flex-1" />
        <span v-if="!live.connected" class="caps text-amber!">offline</span>
        <button
          class="btn size-[34px] px-0"
          :aria-label="theme === 'dark' ? 'Switch to light theme' : 'Switch to dark theme'"
          @click="toggleTheme"
        >
          <Icon :name="theme === 'dark' ? 'moon' : 'sun'" :size="15" />
        </button>
      </header>
      <main class="flex flex-col gap-4 p-4 md:p-6">
        <RouterView />
      </main>
    </div>

    <DownloadBar />

    <div v-if="dragging" class="pointer-events-none fixed inset-0 z-50 grid place-items-center bg-bg/70 backdrop-blur-sm">
      <div class="rounded-2xl border-2 border-dashed border-accent bg-panel px-8 py-6 text-center">
        <div class="font-semibold">Drop to add</div>
        <div class="text-xs text-muted">a .dlc container or links</div>
      </div>
    </div>

    <nav class="fixed inset-x-0 bottom-0 z-20 grid h-[72px] grid-cols-5 border-t border-line bg-panel pb-3 md:hidden">
      <template v-for="item in nav.filter((n) => ['Dashboard', 'Downloads', 'Add links', 'Accounts', 'Settings'].includes(n.label))" :key="item.label">
        <RouterLink v-if="'to' in item" :to="item.to" class="flex flex-col items-center justify-center gap-1 text-[10.5px] font-medium text-faint" exact-active-class="!text-accent">
          <Icon :name="item.icon" :size="22" />{{ item.label }}
        </RouterLink>
        <span v-else class="flex flex-col items-center justify-center gap-1 text-[10.5px] font-medium text-faint opacity-50">
          <Icon :name="item.icon" :size="22" />{{ item.label }}
        </span>
      </template>
    </nav>
  </div>
</template>
