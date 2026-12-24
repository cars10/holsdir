<script setup lang="ts">
import { onMounted, onUnmounted, watch } from 'vue'
import { api } from '../api/client'
import { useRoute, useRouter } from 'vue-router'
import Icon from './Icon.vue'
import Logo from './Logo.vue'
import DownloadBar from './DownloadBar.vue'
import { useAuth } from '../stores/auth'
import { useLive } from '../stores/live'
import { useDefaults } from '../stores/defaults'
import { theme, toggleTheme } from '../theme'
import { dragging, editable, listenGlobally } from '../intake'

const nav = [
  { label: 'Dashboard', icon: 'dashboard', to: '/' },
  { label: 'Add links', icon: 'add', to: '/add' },
  { label: 'Downloads', icon: 'downloads', to: '/downloads' },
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
// Links added anywhere show up for review on Add links, unless the user is typing somewhere.
watch(
  () => live.newStagedIntake,
  () => {
    if (route.path !== '/add' && !editable(document.activeElement)) router.push('/add')
  },
)

// The session can end while a page is open: logged out everywhere, password changed, expired. The
// server then closes the live connection and refuses every request.
async function checkSession() {
  if (!(await auth.ended()) || route.meta.public) return
  live.disconnect()
  router.push({ name: 'login', query: { next: route.fullPath } })
}
watch(() => live.lost, checkSession)
const on401 = {
  onResponse({ response }: { response: Response }) {
    if (response.status === 401) void checkSession()
  },
}
api.use(on401)
onUnmounted(() => api.eject(on401))

async function logout() {
  live.disconnect()
  await auth.logout()
  router.push({ name: 'login' })
}
</script>

<template>
  <!-- Phones: the page never scrolls, only the middle does. A scrolling page makes Chrome slide
       its URL bar away, and a fixed bottom bar jumps by its height while it does. -->
  <div class="flex h-dvh flex-col lg:block lg:h-auto lg:min-h-svh lg:pb-[88px]">
    <header class="sticky top-0 z-30 shrink-0 border-b border-line bg-bg/85 backdrop-blur-md">
      <div class="mx-auto flex h-14 max-w-[1400px] items-center gap-2 px-4 md:px-10 lg:gap-10">
        <RouterLink :to="{ name: 'dashboard' }" class="rounded-md" aria-label="Dashboard"><Logo /></RouterLink>
        <!-- Phones: icons only, on the right; the logo is the way to the dashboard. -->
        <nav class="ml-auto flex h-full items-stretch lg:ml-0" aria-label="Main">
          <RouterLink
            v-for="item in nav"
            :key="item.label"
            :to="item.to"
            class="focus-inset relative flex items-center gap-2 px-2.5 font-medium text-muted transition-colors duration-100 after:absolute after:inset-x-2.5 after:bottom-[-1px] after:h-0.5 after:bg-transparent hover:text-text lg:px-3.5 lg:after:inset-x-3.5"
            :class="{ 'text-text! after:bg-accent!': isActive(item.to), 'hidden lg:flex': item.to === '/' }"
            :aria-label="item.label"
            :title="item.label"
          >
            <Icon :name="item.icon" :size="18" />
            <span class="hidden lg:inline">{{ item.label }}</span>
            <span v-if="item.to === '/add' && live.staged.length" class="num ml-1.5 inline-flex h-[18px] min-w-[18px] items-center justify-center rounded-xs bg-accent/15 px-1 text-[11px] font-semibold text-accent" :title="`${live.staged.length} staged`">{{ live.staged.length }}</span>
          </RouterLink>
        </nav>
        <div class="hidden flex-1 lg:block" />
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

    <div class="min-h-0 flex-1 overflow-x-hidden overflow-y-auto lg:overflow-visible">
      <main class="mx-auto flex max-w-[1400px] overflow-x-clip flex-col gap-6 px-4 pt-4 pb-10 md:gap-8 md:px-10 md:pt-8">
        <RouterView />
      </main>
    </div>

    <div v-if="dragging" class="pointer-events-none fixed inset-0 z-50 grid place-items-center bg-bg/70 backdrop-blur-sm">
      <div class="rounded-2xl border-2 border-dashed border-accent bg-panel px-8 py-6 text-center">
        <div class="font-semibold">Drop to add</div>
        <div class="text-xs text-muted">a .dlc container or links</div>
      </div>
    </div>

    <!-- In the flow on phones (see the top), fixed on desktop. -->
    <DownloadBar class="z-20 shrink-0 lg:fixed lg:inset-x-0 lg:bottom-0" />
  </div>
</template>
