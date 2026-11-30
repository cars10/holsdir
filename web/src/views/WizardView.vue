<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch, type Component } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { api, errorMessage } from '../api/client'
import { useBusy } from '../busy'
import { useAuth } from '../stores/auth'
import { useLive } from '../stores/live'
import AccountsView from './AccountsView.vue'
import ExtractionCard from '../components/ExtractionCard.vue'
import LimitsCard from '../components/LimitsCard.vue'
import Logo from '../components/Logo.vue'
import OrganizeCard from '../components/OrganizeCard.vue'
import SystemOverview from '../components/SystemOverview.vue'

// Same order as ONBOARDING_STEPS on the server. The password step is done once we're here.
const steps = [
  { key: 'accounts', label: 'Accounts' },
  { key: 'downloads', label: 'Downloads' },
  { key: 'extraction', label: 'Extraction' },
  { key: 'organize', label: 'Organize' },
  { key: 'summary', label: 'Summary' },
] as const
type Step = (typeof steps)[number]['key']

const auth = useAuth()
const live = useLive()
const route = useRoute()
const router = useRouter()
const { busy, run } = useBusy()
const error = ref<string | null>(null)

const index = computed(() => steps.findIndex((s) => s.key === route.params.step))
const step = computed(() => steps[index.value])
// A save whose folder has no volume mounted keeps the user on the step until they move on.
const warned = ref(false)

onMounted(live.connect)
onUnmounted(live.disconnect)

// The visited step is saved, so a reload or a restart (say, after adding a volume) resumes here.
watch(
  () => route.params.step,
  async (s) => {
    warned.value = false
    error.value = null
    // An unknown saved step (renamed since) starts over instead of redirecting in a loop.
    const saved = steps.find((x) => x.key === auth.status?.onboarding)?.key ?? 'accounts'
    if (index.value < 0) return router.replace({ name: 'wizard', params: { step: saved } })
    if (auth.status && auth.status.onboarding !== s) {
      const { error: err } = await api.PUT('/api/v1/settings/onboarding', { body: { step: s as Step } })
      if (err) error.value = errorMessage(err)
      else auth.status.onboarding = s as Step
    }
  },
  { immediate: true },
)

const go = (i: number) => router.push({ name: 'wizard', params: { step: steps[Math.max(0, Math.min(i, steps.length - 1))]!.key } })
const next = () => go(index.value + 1)
const back = () => go(index.value - 1)
const onSaved = (warn: boolean) => (warn ? (warned.value = true) : next())

// Ends the wizard for good (finished or skipped), then opens `to`.
const finish = (to: string) =>
  run('finish', async () => {
    const { error: err } = await api.PUT('/api/v1/settings/onboarding', { body: { step: null } })
    if (err) return (error.value = errorMessage(err))
    if (auth.status) auth.status.onboarding = null
    router.push(to)
  })

const cards: Partial<Record<Step, Component>> = {
  downloads: LimitsCard,
  extraction: ExtractionCard,
  organize: OrganizeCard,
}
const card = computed(() => step.value && cards[step.value.key])
</script>

<template>
  <div class="min-h-dvh">
    <header class="sticky top-0 z-30 border-b border-line bg-bg/85 backdrop-blur-md">
      <div class="mx-auto flex h-14 max-w-5xl items-center gap-4 px-4 md:px-10">
        <Logo />
        <div class="flex-1" />
        <button v-if="step?.key !== 'summary'" class="btn" :disabled="busy('finish')" @click="finish('/')">Skip setup</button>
      </div>
    </header>

    <main class="mx-auto flex max-w-5xl flex-col gap-6 px-4 py-6 md:px-10">
      <nav aria-label="Setup steps">
        <ol class="no-scrollbar -mx-4 flex gap-1 overflow-x-auto px-4 md:mx-0 md:px-0">
          <li v-for="(s, i) in steps" :key="s.key" class="flex-1">
            <RouterLink
              :to="{ name: 'wizard', params: { step: s.key } }"
              class="focus-inset flex h-9 items-center justify-center gap-2 rounded-md px-3 font-medium whitespace-nowrap transition-colors duration-100"
              :class="i === index ? 'bg-panel-2 text-text shadow-[inset_0_-2px_0_var(--accent)]' : 'text-muted hover:bg-panel-2 hover:text-text'"
              :aria-current="i === index ? 'step' : undefined"
            >
              <span class="num text-xs text-faint">{{ i + 1 }}</span>{{ s.label }}
            </RouterLink>
          </li>
        </ol>
      </nav>

      <p v-if="error" class="text-red" role="alert">{{ error }}</p>

      <AccountsView v-if="step?.key === 'accounts'">
        <template #actions>
          <button class="btn btn-primary" @click="next">{{ live.accountList.length ? 'Continue' : 'Continue without accounts' }}</button>
        </template>
      </AccountsView>

      <component :is="card" v-else-if="card" :key="step!.key" @saved="onSaved">
        <template #actions="{ busy: saving }">
          <button type="button" class="btn" @click="back">Back</button>
          <button class="btn btn-primary" :disabled="saving">{{ saving ? 'Saving…' : 'Save & continue' }}</button>
          <button v-if="warned" type="button" class="btn" @click="next">Continue anyway</button>
          <button v-else type="button" class="btn" @click="next">Skip step</button>
        </template>
      </component>

      <template v-if="step?.key === 'summary'">
        <h1 class="text-xl font-semibold">Summary</h1>
        <SystemOverview />

        <div class="card p-5">
          <div class="font-semibold">Click'n'Load</div>
          <p class="mt-1 text-muted">
            Link sites with a Click'n'Load button send their links to <span class="num">127.0.0.1:9666</span>, where JDownloader would listen. holsdir
            listens there too and puts the links on the Add links page for review.
          </p>
          <ul class="mt-3 flex list-disc flex-col gap-1 pl-5 text-muted">
            <li>Same machine as your browser: publish the port (<span class="num">-p 9666:9666</span>) and it just works.</li>
            <li>
              holsdir on another machine: install the browser extension from <span class="num">extension/</span> (load unpacked in
              <span class="num">chrome://extensions</span>) and point it at <span class="num">http://&lt;server&gt;:9666</span>.
            </li>
            <li>The protocol has no login: anyone who can reach port 9666 can add links, so keep it inside your network.</li>
          </ul>
        </div>

        <div class="flex flex-wrap items-center gap-3">
          <button class="btn" @click="back">Back</button>
          <button class="btn btn-primary" :disabled="busy('finish')" @click="finish('/')">Go to dashboard</button>
        </div>
      </template>
    </main>
  </div>
</template>
