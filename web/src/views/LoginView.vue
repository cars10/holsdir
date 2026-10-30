<script setup lang="ts">
import { ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import AuthLayout from '../components/AuthLayout.vue'
import { useAuth } from '../stores/auth'

const auth = useAuth()
const route = useRoute()
const router = useRouter()
const password = ref('')
const error = ref<string | null>(null)
const busy = ref(false)

async function submit() {
  busy.value = true
  error.value = await auth.login(password.value)
  busy.value = false
  if (!error.value) {
    const next = typeof route.query.next === 'string' && route.query.next.startsWith('/') ? route.query.next : '/'
    router.push(next)
  }
}
</script>

<template>
  <AuthLayout title="Log in" subtitle="Enter the admin password.">
    <form class="flex flex-col gap-4" @submit.prevent="submit">
      <div>
        <label class="label" for="pw">Password</label>
        <input id="pw" v-model="password" type="password" class="input" autocomplete="current-password" autofocus required />
      </div>
      <p v-if="error" class="text-red" role="alert">{{ error }}</p>
      <button class="btn btn-primary" :disabled="busy">Log in</button>
    </form>
  </AuthLayout>
</template>
