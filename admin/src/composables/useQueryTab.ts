import { computed } from 'vue'
import { useRoute } from 'vue-router'

/**
 * 页内页签以 `route.query.tab` 为单一来源：URL 决定内容，视图不再维护独立的本地页签状态。
 * 未带 query 或值非法时回落到默认页签。
 */
export function useQueryTab<T extends string>(tabs: readonly T[], fallback: T) {
  const route = useRoute()
  return computed<T>(() => {
    const raw = route?.query?.tab
    return typeof raw === 'string' && (tabs as readonly string[]).includes(raw) ? (raw as T) : fallback
  })
}
