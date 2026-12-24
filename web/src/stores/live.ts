// Live state from the WebSocket: packages, files and per-file progress.
// The server sends a full snapshot on connect, then deltas.

import { defineStore } from 'pinia'
import { computed, ref, shallowRef, triggerRef } from 'vue'
import type { Schemas } from '../api/client'

type Package = Schemas['PackageView']
type FileProgress = Schemas['FileProgress']
type Event = Schemas['Event']
type Account = Schemas['Account']

/** How an intake ended, for the Add links page (kept until dismissed). */
export interface IntakeNotice {
  id: string
  rejected: Schemas['Rejected'][]
  error: string | null
}

export const useLive = defineStore('live', () => {
  // shallowRef + triggerRef: one reactive update per event instead of deep proxies over every file.
  const packages = shallowRef(new Map<string, Package>())
  const progress = shallowRef(new Map<string, FileProgress>())
  // Extraction progress per archive set id, 0-100.
  const archiveProgress = shallowRef(new Map<string, number>())
  // Files whose link check runs; each leaves with its next file event.
  const checking = shallowRef(new Set<string>())
  // Accounts, and the ones whose login is being checked (each leaves with its next account event).
  const accounts = shallowRef(new Map<string, Account>())
  const accountChecking = shallowRef(new Set<string>())
  // Links still being collected (folders listed, names checked, containers decrypted).
  const intakes = shallowRef(new Map<string, Schemas['IntakeView']>())
  const intakeNotices = ref<IntakeNotice[]>([])
  // The latest intake started while connected whose links go to review, from any client
  // (another tab, Click'n'Load, the API). Open tabs follow it to Add links.
  const newStagedIntake = ref<string | null>(null)
  const totalSpeed = ref(0)
  const paused = ref(false)
  const connected = ref(false)
  // Counts closed connections: the session may have ended with them (see AppShell).
  const lost = ref(0)

  let socket: WebSocket | null = null
  let retry = 0
  let timer: ReturnType<typeof setTimeout> | undefined
  let wanted = false

  function apply(ev: Event) {
    switch (ev.type) {
      case 'snapshot':
        packages.value = new Map(ev.packages.map((p) => [p.id, p]))
        progress.value = new Map()
        checking.value = new Set()
        paused.value = ev.paused
        accounts.value = new Map(ev.accounts.map((a) => [a.id, a]))
        accountChecking.value = new Set()
        intakes.value = new Map(ev.intakes.map((i) => [i.id, i]))
        archiveProgress.value = new Map(Object.entries(ev.archive_progress))
        break
      case 'intake':
        if (ev.intake.staged && !intakes.value.has(ev.intake.id)) newStagedIntake.value = ev.intake.id
        intakes.value.set(ev.intake.id, ev.intake)
        triggerRef(intakes)
        break
      case 'intake_done':
        intakes.value.delete(ev.id)
        triggerRef(intakes)
        if (ev.error || ev.rejected.length) intakeNotices.value.push({ id: ev.id, rejected: ev.rejected, error: ev.error ?? null })
        break
      case 'account':
        accounts.value.set(ev.account.id, ev.account)
        triggerRef(accounts)
        if (accountChecking.value.delete(ev.account.id)) triggerRef(accountChecking)
        break
      case 'account_removed':
        accounts.value.delete(ev.id)
        triggerRef(accounts)
        break
      case 'account_checking':
        accountChecking.value.add(ev.id)
        triggerRef(accountChecking)
        break
      case 'package':
        packages.value.set(ev.package.id, ev.package)
        triggerRef(packages)
        break
      case 'package_removed':
        packages.value.delete(ev.id)
        triggerRef(packages)
        break
      case 'file': {
        const p = packages.value.get(ev.file.package_id)
        if (!p) break
        const files = p.files.map((f) => (f.id === ev.file.id ? ev.file : f))
        packages.value.set(p.id, { ...p, files })
        if (ev.file.status !== 'downloading') progress.value.delete(ev.file.id)
        if (checking.value.delete(ev.file.id)) triggerRef(checking)
        // The server goes quiet when nothing runs, so the last total would otherwise stick.
        if (!progress.value.size) totalSpeed.value = 0
        triggerRef(packages)
        break
      }
      case 'links_checking':
        for (const id of ev.ids) checking.value.add(id)
        triggerRef(checking)
        break
      case 'progress':
        progress.value = new Map(ev.files.map((f) => [f.id, f]))
        totalSpeed.value = ev.total_speed
        break
      case 'archive': {
        const p = packages.value.get(ev.archive.package_id)
        if (!p) break
        const others = p.archives.filter((a) => a.id !== ev.archive.id)
        const archives = p.archives.some((a) => a.id === ev.archive.id)
          ? p.archives.map((a) => (a.id === ev.archive.id ? ev.archive : a))
          : [...others, ev.archive]
        packages.value.set(p.id, { ...p, archives })
        if (ev.archive.status !== 'extracting') archiveProgress.value.delete(ev.archive.id)
        triggerRef(packages)
        triggerRef(archiveProgress)
        break
      }
      case 'archive_progress':
        archiveProgress.value.set(ev.id, ev.percent)
        triggerRef(archiveProgress)
        break
      case 'queue_paused':
        paused.value = ev.paused
        if (ev.paused) {
          progress.value = new Map()
          totalSpeed.value = 0
        }
        break
    }
  }

  function connect() {
    wanted = true
    if (socket) return
    const proto = location.protocol === 'https:' ? 'wss' : 'ws'
    socket = new WebSocket(`${proto}://${location.host}/api/v1/ws`)
    socket.onopen = () => {
      connected.value = true
      retry = 0
    }
    socket.onmessage = (m) => apply(JSON.parse(m.data) as Event)
    socket.onclose = () => {
      socket = null
      connected.value = false
      totalSpeed.value = 0
      if (wanted) {
        lost.value++
        // Back off up to 10s; the snapshot on reconnect restores everything.
        timer = setTimeout(connect, Math.min(10_000, 500 * 2 ** retry++))
      }
    }
  }

  function disconnect() {
    wanted = false
    clearTimeout(timer)
    socket?.close()
  }

  // Same order as GET /accounts: by service, then priority.
  const accountList = computed(() => [...accounts.value.values()].sort((a, b) => a.service.localeCompare(b.service) || b.priority - a.priority))
  const list = computed(() => [...packages.value.values()].sort((a, b) => b.priority - a.priority))
  // Waiting for review (Add links, dashboard).
  const staged = computed(() => list.value.filter((p) => p.staged))

  /** Everything still "downloading" among these files is in fact downloaded and being checked. */
  function verifying(files: Schemas['FileView'][]) {
    const running = files.filter((f) => f.status === 'downloading')
    return running.length > 0 && running.every((f) => progress.value.get(f.id)?.verifying)
  }

  /** Bytes done for a file: live progress while running, else the stored value. */
  function fileDone(f: Schemas['FileView']) {
    return progress.value.get(f.id)?.bytes_done ?? f.bytes_done
  }

  return {
    packages,
    progress,
    archiveProgress,
    checking,
    accounts,
    accountList,
    accountChecking,
    intakes,
    intakeNotices,
    newStagedIntake,
    totalSpeed,
    paused,
    connected,
    lost,
    list,
    staged,
    connect,
    disconnect,
    fileDone,
    verifying,
  }
})
