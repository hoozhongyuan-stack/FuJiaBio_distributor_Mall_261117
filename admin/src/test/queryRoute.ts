import { reactive } from 'vue'
import { routeLocationKey } from 'vue-router'

/**
 * 测试用最小路由：`query.tab` 可响应式修改，供 `useQueryTab` 以 URL 为单一来源读取。
 * 用法：mount(..., { global: { provide: { [routeLocationKey as symbol]: route.route } } })
 */
export function createQueryRoute(initial: Record<string, string> = {}) {
  const query = reactive<Record<string, string>>({ ...initial })
  return {
    route: { query },
    query,
    provide: { [routeLocationKey as symbol]: { query } },
  }
}
