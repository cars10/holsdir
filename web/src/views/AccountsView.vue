<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { api, errorMessage, type Schemas } from '../api/client'
import Icon from '../components/Icon.vue'
import { bytes } from '../format'

type Account = Schemas['Account']

const services = ref<Schemas['ServiceInfo'][]>([])
const accounts = ref<Account[]>([])
const service = ref('')
const login = ref('')
const secret = ref('')
const error = ref<string | null>(null)
const busy = ref(false)
const checking = ref<string | null>(null)

const selected = computed(() => services.value.find((s) => s.id === service.value))
const nameOf = (id: string) => services.value.find((s) => s.id === id)?.name ?? id

async function load() {
  const [s, a] = await Promise.all([api.GET('/api/v1/services'), api.GET('/api/v1/accounts')])
  services.value = s.data ?? []
  accounts.value = a.data ?? []
  if (!service.value && services.value[0]) service.value = services.value[0].id
}

async function add() {
  busy.value = true
  error.value = null
  const { data, error: err } = await api.POST('/api/v1/accounts', {
    body: { service: service.value, login: login.value, secret: secret.value },
  })
  busy.value = false
  if (err) {
    error.value = errorMessage(err)
    return
  }
  login.value = ''
  secret.value = ''
  if (data.status === 'invalid') error.value = `Added, but the login failed: ${data.status_message ?? ''}`
  await load()
}

async function check(id: string) {
  checking.value = id
  await api.POST('/api/v1/accounts/{id}/check', { params: { path: { id } } })
  checking.value = null
  await load()
}

async function toggle(a: Account) {
  await api.PATCH('/api/v1/accounts/{id}', { params: { path: { id: a.id } }, body: { enabled: !a.enabled } })
  await load()
}

async function remove(id: string) {
  await api.DELETE('/api/v1/accounts/{id}', { params: { path: { id } } })
  await load()
}

const statusTone: Record<Schemas['AccountStatus'], string> = {
  ok: 'text-accent bg-accent/12',
  unchecked: 'text-muted bg-panel-2 ring-1 ring-line ring-inset',
  invalid: 'text-red bg-red/12',
  expired: 'text-red bg-red/12',
  unavailable: 'text-amber bg-amber/12',
}

function detail(a: Account) {
  const parts: string[] = []
  if (a.expires_at) {
    const days = Math.round((a.expires_at * 1000 - Date.now()) / 86_400_000)
    parts.push(days >= 0 ? `expires in ${days} day${days === 1 ? '' : 's'}` : 'expired')
  }
  parts.push(a.traffic_left != null ? `${bytes(a.traffic_left)} left` : 'traffic unlimited / not reported')
  if (a.status_message) parts.push(a.status_message)
  return parts.join(' · ')
}

onMounted(load)
</script>

<template>
  <form class="card max-w-3xl" @submit.prevent="add">
    <div class="px-4 pt-4 font-semibold">Add account</div>
    <p class="px-4 pt-1 text-muted">Premium accounts are tried first, then debrid services, then free mode where it works without a captcha.</p>
    <div class="grid gap-4 p-4 sm:grid-cols-3">
      <div>
        <label class="label" for="svc">Service</label>
        <select id="svc" v-model="service" class="input">
          <option v-for="s in services" :key="s.id" :value="s.id">{{ s.name }}{{ s.kind === 'debrid' ? ' (debrid)' : '' }}</option>
        </select>
      </div>
      <div v-if="selected?.login_label">
        <label class="label" for="login">{{ selected.login_label }}</label>
        <input id="login" v-model="login" class="input" autocomplete="off" />
      </div>
      <div :class="selected?.login_label ? '' : 'sm:col-span-2'">
        <label class="label" for="secret">{{ selected?.secret_label ?? 'Secret' }}</label>
        <input id="secret" v-model="secret" type="password" class="input num" autocomplete="new-password" />
      </div>
    </div>
    <p v-if="selected?.secret_help" class="-mt-2 px-4 pb-3 text-xs text-faint">{{ selected.secret_help }}</p>
    <div class="flex items-center gap-3 px-4 pb-4">
      <button class="btn btn-primary" :disabled="busy || !secret">{{ busy ? 'Checking…' : 'Add account' }}</button>
      <span v-if="error" class="text-red" role="alert">{{ error }}</span>
    </div>
  </form>

  <div class="card max-w-3xl">
    <div class="px-4 pt-4 pb-3 font-semibold">Accounts</div>
    <div v-for="a in accounts" :key="a.id" class="flex items-center gap-3 border-t border-line px-4 py-3" :class="a.enabled ? '' : 'opacity-50'">
      <div class="min-w-0 flex-1">
        <div class="flex items-center gap-2">
          <span class="font-semibold">{{ nameOf(a.service) }}</span>
          <span class="truncate text-muted">{{ a.login }}</span>
          <span class="inline-flex h-[20px] items-center rounded-full px-2 text-[11px] font-semibold" :class="statusTone[a.status]">{{ a.status }}</span>
        </div>
        <div class="truncate text-xs text-muted">{{ detail(a) }}</div>
      </div>
      <button class="btn h-[30px] px-2.5" :disabled="checking === a.id" @click="check(a.id)">{{ checking === a.id ? '…' : 'Check' }}</button>
      <button class="btn h-[30px] px-2.5" @click="toggle(a)">{{ a.enabled ? 'Disable' : 'Enable' }}</button>
      <button class="btn h-[30px] px-2 text-muted" :aria-label="`Remove ${a.login}`" @click="remove(a.id)"><Icon name="trash" :size="14" /></button>
    </div>
    <div v-if="!accounts.length" class="border-t border-line px-4 py-8 text-center text-muted">No accounts yet.</div>
  </div>
</template>
