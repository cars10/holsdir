import createClient from 'openapi-fetch'
import type { components, paths } from './schema'

export type Schemas = components['schemas']

export const api = createClient<paths>({ baseUrl: '' })

// The backend requires this header on cookie-authenticated writes (CSRF protection).
api.use({
  onRequest({ request }) {
    request.headers.set('x-holsdir-csrf', '1')
    return request
  },
})

/** Turns an API error body into a message for the UI. */
export function errorMessage(error: unknown): string {
  if (error && typeof error === 'object' && 'error' in error && typeof error.error === 'string') {
    return error.error
  }
  return 'Request failed'
}
