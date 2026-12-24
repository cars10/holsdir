// The settings a package falls back on when it has no choice of its own, and where it is saved.
// Reloaded on every page change (see AppShell), so a change on Settings shows up on the next page.

import { defineStore } from 'pinia'
import { ref } from 'vue'
import { api } from '../api/client'

export const useDefaults = defineStore('defaults', () => {
  const organize = ref(false)
  const extract = ref(false)
  const autostart = ref(false)
  const downloadDir = ref('')

  async function load() {
    const [s, sys] = await Promise.all([api.GET('/api/v1/settings'), api.GET('/api/v1/system')])
    if (s.data) {
      organize.value = s.data.organize
      extract.value = s.data.extract
      autostart.value = s.data.auto_confirm
    }
    if (sys.data) downloadDir.value = sys.data.download_dir
  }

  return { organize, extract, autostart, downloadDir, load }
})
