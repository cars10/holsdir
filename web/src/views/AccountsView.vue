<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { api, errorMessage, type Schemas } from '../api/client'
import Icon from '../components/Icon.vue'
import { useBusy } from '../busy'
import { bytes } from '../format'
import { useLive } from '../stores/live'

type Account = Schemas['Account']

// Accounts come live from the WebSocket; logins are checked in the background and their
// result arrives as an account event, so no request here waits on a hoster.
const live = useLive()
const { busy, run } = useBusy()
const services = ref<Schemas['ServiceInfo'][]>([])
const service = ref('')
const login = ref('')
const secret = ref('')
const error = ref<string | null>(null)
// Inline edit: one account at a time. An empty secret keeps the stored one.
const editing = ref<string | null>(null)
const edit = ref({ login: '', secret: '' })
const editError = ref<string | null>(null)

const selected = computed(() => services.value.find((s) => s.id === service.value))
const nameOf = (id: string) => services.value.find((s) => s.id === id)?.name ?? id

onMounted(async () => {
  services.value = (await api.GET('/api/v1/services')).data ?? []
  if (!service.value && services.value[0]) service.value = services.value[0].id
})

const add = () =>
  run('add', async () => {
    error.value = null
    const { error: err } = await api.POST('/api/v1/accounts', {
      body: { service: service.value, login: login.value, secret: secret.value },
    })
    if (err) return (error.value = errorMessage(err))
    login.value = ''
    secret.value = ''
  })

function startEdit(a: Account) {
  editing.value = a.id
  edit.value = { login: a.login, secret: '' }
  editError.value = null
}

const save = (a: Account) =>
  run(`save-${a.id}`, async () => {
    editError.value = null
    const login = edit.value.login.trim()
    const { error: err } = await api.PATCH('/api/v1/accounts/{id}', {
      params: { path: { id: a.id } },
      body: { login: login !== a.login ? login : null, secret: edit.value.secret || null },
    })
    if (err) editError.value = errorMessage(err)
    else editing.value = null
  })

const check = (id: string) => run(`check-${id}`, () => api.POST('/api/v1/accounts/{id}/check', { params: { path: { id } } }))
const toggle = (a: Account) => run(`toggle-${a.id}`, () => api.PATCH('/api/v1/accounts/{id}', { params: { path: { id: a.id } }, body: { enabled: !a.enabled } }))
const remove = (id: string) => run(`remove-${id}`, () => api.DELETE('/api/v1/accounts/{id}', { params: { path: { id } } }))
const checking = (id: string) => live.accountChecking.has(id) || busy(`check-${id}`)

const statusTone: Record<Schemas['AccountStatus'], string> = {
  ok: 'text-green bg-green/12',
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

</script>

<template>
  <!-- Same card layout as the other settings; the setup wizard puts its buttons in `actions`. -->
  <div class="card">
    <div class="px-5 pt-5 font-semibold">Accounts</div>
    <p class="px-5 pt-1 pb-5 text-muted">Optional. Premium accounts are used before free mode.</p>
    <template v-for="a in live.accountList" :key="a.id">
      <div class="flex flex-wrap items-center gap-x-3 gap-y-2 border-t border-line px-5 py-3" :class="a.enabled ? '' : 'opacity-70'">
        <div class="min-w-0 flex-1 basis-full sm:basis-0">
          <div class="flex items-center gap-2">
            <span class="shrink-0 font-semibold">{{ nameOf(a.service) }}</span>
            <span class="truncate text-muted" :title="a.login">{{ a.login }}</span>
            <span v-if="checking(a.id)" class="inline-flex h-[20px] items-center gap-1 rounded-xs px-2 text-[11px] font-semibold text-muted ring-1 ring-line ring-inset"><Icon name="refresh" :size="11" class="motion-safe:animate-spin" />checking</span>
            <span v-else class="inline-flex h-[20px] items-center rounded-xs px-2 text-[11px] font-semibold" :class="statusTone[a.status]">{{ a.status }}</span>
          </div>
          <div class="truncate text-xs text-muted" :title="detail(a)">{{ detail(a) }}</div>
        </div>
        <button class="btn h-[30px] px-2.5" :disabled="checking(a.id)" @click="check(a.id)">{{ checking(a.id) ? 'Checking…' : 'Check' }}</button>
        <button class="btn h-[30px] px-2.5" :aria-expanded="editing === a.id" @click="editing === a.id ? (editing = null) : startEdit(a)">Edit</button>
        <button class="btn h-[30px] px-2.5" :disabled="busy(`toggle-${a.id}`)" @click="toggle(a)">{{ a.enabled ? 'Disable' : 'Enable' }}</button>
        <button class="btn h-[30px] px-2 text-muted" :disabled="busy(`remove-${a.id}`)" :aria-label="`Remove ${a.login}`" @click="remove(a.id)"><Icon name="trash" :size="14" /></button>
      </div>
      <form v-if="editing === a.id" class="border-t border-line bg-panel-2 px-5 py-3" @submit.prevent="save(a)">
        <div class="grid gap-3 sm:grid-cols-2">
          <div v-if="services.find((s) => s.id === a.service)?.login_label">
            <label class="label" :for="`login-${a.id}`">{{ services.find((s) => s.id === a.service)?.login_label }}</label>
            <input :id="`login-${a.id}`" v-model="edit.login" class="input" autocomplete="off" />
          </div>
          <div>
            <label class="label" :for="`secret-${a.id}`">New {{ (services.find((s) => s.id === a.service)?.secret_label ?? 'secret').toLowerCase() }}</label>
            <input :id="`secret-${a.id}`" v-model="edit.secret" type="password" class="input num" autocomplete="new-password" placeholder="leave empty to keep" />
          </div>
        </div>
        <div class="mt-3 flex flex-wrap items-center gap-2">
          <button class="btn btn-primary h-[30px]" :disabled="busy(`save-${a.id}`) || (!edit.secret && edit.login.trim() === a.login)">{{ busy(`save-${a.id}`) ? 'Saving…' : 'Save' }}</button>
          <button type="button" class="btn h-[30px]" @click="editing = null">Cancel</button>
          <span v-if="editError" class="text-xs text-red" role="alert">{{ editError }}</span>
        </div>
      </form>
    </template>

    <form class="border-t border-line p-5" @submit.prevent="add">
      <div class="font-medium">Add account</div>
      <div class="mt-4 grid gap-5 sm:grid-cols-3">
        <div>
          <label class="label" for="svc">Service</label>
          <select id="svc" v-model="service" class="input">
            <option v-for="s in services" :key="s.id" :value="s.id">{{ s.name }}</option>
          </select>
        </div>
        <div v-if="selected?.login_label">
          <label class="label" for="login">{{ selected.login_label }}</label>
          <input id="login" v-model="login" class="input" autocomplete="off" />
        </div>
        <div :class="selected?.login_label ? '' : 'sm:col-span-2'">
          <label class="label" for="secret">{{ selected?.secret_label ?? 'Secret' }}</label>
          <input id="secret" v-model="secret" type="password" class="input num" autocomplete="new-password" />
          <p v-if="selected?.secret_help" class="hint break-all">{{ selected.secret_help }}</p>
        </div>
      </div>
      <div class="mt-5 flex flex-wrap items-center gap-3">
        <button class="btn btn-primary" :disabled="busy('add') || !secret">{{ busy('add') ? 'Adding…' : 'Add account' }}</button>
        <span v-if="error" class="text-red" role="alert">{{ error }}</span>
      </div>
    </form>

    <div v-if="$slots.actions" class="flex flex-wrap items-center gap-3 border-t border-line p-5">
      <slot name="actions" />
    </div>
  </div>
</template>
