import { QueryClient } from '@tanstack/react-query'
import { ApiError } from './client'

export function createQueryClient(): QueryClient {
  return new QueryClient({
    defaultOptions: {
      queries: {
        networkMode: 'always',
        // A refusal will be the same next time. An outage may not be.
        retry: (failures, error) => failures < 2 && !(error instanceof ApiError && error.status < 500),
      },
      // Never sent later by itself: the customer hears that it failed instead,
      // and decides again.
      mutations: { networkMode: 'always' },
    },
  })
}
