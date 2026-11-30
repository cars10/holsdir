import { createRouter, createWebHistory } from 'vue-router'
import { useAuth } from './stores/auth'

export const router = createRouter({
  history: createWebHistory(),
  routes: [
    {
      path: '/',
      component: () => import('./components/AppShell.vue'),
      children: [
        { path: '', name: 'dashboard', meta: { title: 'Dashboard', hint: 'Queue, problems and storage at a glance.' }, component: () => import('./views/DashboardView.vue') },
        { path: 'downloads', name: 'downloads', meta: { title: 'Downloads', hint: 'Every package, in queue order.' }, component: () => import('./views/DownloadsView.vue') },
        { path: 'add', name: 'add links', meta: { title: 'Add links', hint: 'Paste links or drop a .dlc. They are checked and staged for review.' }, component: () => import('./views/AddView.vue') },
        { path: 'settings/:section?', name: 'settings', meta: { title: 'Settings', hint: 'Accounts, downloads, extraction, media library, hooks, API access, logs and system info.' }, component: () => import('./views/SettingsView.vue') },
      ],
    },
    { path: '/login', name: 'login', component: () => import('./views/LoginView.vue'), meta: { public: true } },
    { path: '/setup', name: 'setup', component: () => import('./views/SetupView.vue'), meta: { public: true } },
    { path: '/setup/:step', name: 'wizard', component: () => import('./views/WizardView.vue') },
  ],
})

router.beforeEach(async (to) => {
  const auth = useAuth()
  const status = auth.status ?? (await auth.refresh())
  if (!status) return true
  if (status.setup_required) return to.name === 'setup' ? true : { name: 'setup' }
  if (to.name === 'setup') return { name: 'dashboard' }
  if (status.authenticated && to.name === 'login') return { name: 'dashboard' }
  if (!status.authenticated && !to.meta.public) return { name: 'login', query: { next: to.fullPath } }
  // Until the setup wizard is finished or skipped, it's the only page; it resumes at the saved step.
  const step = status.onboarding
  if (step && to.name !== 'wizard') return { name: 'wizard', params: { step } }
  if (!step && to.name === 'wizard') return { name: 'dashboard' }
  return true
})
