import { api, type Schemas } from './api/client'

type Package = Schemas['PackageView']

/** Packages still to download or finish, in download order (live.list is sorted like the scheduler). */
export const queueOf = (list: Package[]) => list.filter((p) => !p.staged && !p.finished_at)

/**
 * Swaps two packages in the download queue. Priorities are renumbered n..1 over the whole
 * queue so the order is total; new packages arrive at 0, i.e. last.
 */
export async function swapInQueue(queue: Package[], a: string, b: string) {
  const order = [...queue]
  const i = order.findIndex((p) => p.id === a)
  const j = order.findIndex((p) => p.id === b)
  if (i < 0 || j < 0) return
  ;[order[i], order[j]] = [order[j]!, order[i]!]
  await Promise.all(
    order.map((q, k) => {
      const priority = order.length - k
      return q.priority === priority ? null : api.PATCH('/api/v1/packages/{id}', { params: { path: { id: q.id } }, body: { priority } })
    }),
  )
}
