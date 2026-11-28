import { reactive } from 'vue'

/**
 * Requests in flight, by key: their buttons stay disabled until the server answers, so a slow
 * reply never invites a second click. Fast local actions only need this; work that waits on a
 * hoster or another third party reports through the WebSocket instead (see stores/live.ts).
 */
export function useBusy() {
  const keys = reactive(new Set<string>())
  const busy = (key: string) => keys.has(key)
  async function run<T>(key: string, fn: () => Promise<T>): Promise<T | undefined> {
    if (keys.has(key)) return
    keys.add(key)
    try {
      return await fn()
    } finally {
      keys.delete(key)
    }
  }
  return { busy, run, any: () => keys.size > 0 }
}
