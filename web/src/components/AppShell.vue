<script setup lang="ts">
import { onMounted, onUnmounted } from 'vue'
import { useRouter } from 'vue-router'
import Icon from './Icon.vue'
import Logo from './Logo.vue'
import { api } from '../api/client'
import { speed } from '../format'
import { useAuth } from '../stores/auth'
import { useLive } from '../stores/live'
import { theme, toggleTheme } from '../theme'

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

async function logout() {
  live.disconnect()
  await auth.logout()
  router.push({ name: 'login' })
}

async function togglePause() {
  await api.PATCH('/api/v1/settings', { body: { paused: !live.paused } })
}
</script>

<template>
  <div class="grid min-h-dvh md:grid-cols-[232px_1fr]">
    <aside class="hidden flex-col gap-1 border-r border-line bg-panel px-3.5 pt-[18px] pb-6 md:flex">
      <Logo class="px-2 pt-1 pb-[18px]" />
      <nav class="flex flex-col gap-1">
        <template v-for="item in nav" :key="item.label">
          <RouterLink
            v-if="'to' in item"
            :to="item.to"
            class="flex items-center gap-2.5 rounded-lg px-2.5 py-2 font-medium text-muted hover:text-text"
            exact-active-class="bg-panel-2 !text-text ring-1 ring-line ring-inset"
          >
            <Icon :name="item.icon" />{{ item.label }}
          </RouterLink>
          <span v-else class="flex cursor-default items-center gap-2.5 rounded-lg px-2.5 py-2 font-medium text-faint" title="Coming soon">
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

    <div class="flex min-w-0 flex-col pb-20 md:pb-0">
      <header class="flex h-[60px] items-center gap-3 border-b border-line bg-panel px-4 md:px-6">
        <Logo class="md:hidden" />
        <h1 class="hidden text-base font-semibold tracking-tight md:block">{{ String($route.name ?? '').replace(/^./, (c) => c.toUpperCase()) }}</h1>
        <div class="flex-1" />
        <span class="num hidden font-semibold sm:inline" :class="live.connected ? '' : 'text-faint'">{{ speed(live.totalSpeed) }}</span>
        <span v-if="!live.connected" class="text-xs text-amber">offline</span>
        <button class="btn" :class="live.paused ? 'border-amber text-amber' : ''" @click="togglePause">
          {{ live.paused ? 'Resume all' : 'Pause all' }}
        </button>
        <button
          class="grid size-[34px] place-items-center rounded-[9px] border border-line bg-panel-2"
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

    <nav class="fixed inset-x-0 bottom-0 grid h-[72px] grid-cols-5 border-t border-line bg-panel pb-3 md:hidden">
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
