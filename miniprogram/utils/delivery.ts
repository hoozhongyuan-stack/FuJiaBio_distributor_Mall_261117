/**
 * 配送列表前端筛选 / 排序纯逻辑（不触碰 wx，不发请求）。
 *
 * 契约 `GET /delivery-tasks` 为服务端分页 `{items, meta}`，无筛选/排序参数；
 * 抢单大厅与我的配送在已加载分页数据上做仓库筛选、4 种排序与关键词搜索。
 */

export type PoolSortKey = 'default' | 'distance' | 'fee' | 'slot'

export interface PoolSortOption {
  key: PoolSortKey
  label: string
}

export const POOL_SORT_OPTIONS: PoolSortOption[] = [
  { key: 'default', label: '综合' },
  { key: 'distance', label: '距离近' },
  { key: 'fee', label: '配送费高' },
  { key: 'slot', label: '送达早' },
]

export interface SearchableItem {
  search_text: string
}

export interface SortablePoolItem {
  distance_km: number | null
  eta_minutes: number | null
  courier_fee_cent: number | null
  expected_slot: string | null
}

export interface WarehouseItem {
  warehouse_name: string
}

/** 关键词搜索：不区分大小写，匹配任务号/订单号/门店/联系人/地址/仓库。 */
export function filterByKeyword<T extends SearchableItem>(items: T[], keyword: string): T[] {
  const key = keyword.trim().toLowerCase()
  if (key === '') return items.slice()
  return items.filter((item) => item.search_text.toLowerCase().includes(key))
}

/** 仓库筛选：空字符串表示全部仓库。 */
export function filterByWarehouse<T extends WarehouseItem>(items: T[], warehouse: string): T[] {
  if (warehouse === '') return items.slice()
  return items.filter((item) => item.warehouse_name === warehouse)
}

function slotRank(slot: string | null): number {
  if (slot === 'am') return 0
  if (slot === 'pm') return 1
  return 2
}

/** 4 种排序：综合（原顺序）/ 距离近 / 配送费高 / 送达早；空值排最后，同值保持原顺序。 */
export function sortPoolItems<T extends SortablePoolItem>(items: T[], sort: PoolSortKey): T[] {
  if (sort === 'default') return items.slice()
  const indexed = items.map((item, index) => ({ item, index }))
  indexed.sort((a, b) => {
    if (sort === 'distance') {
      const left = a.item.distance_km
      const right = b.item.distance_km
      if (left === null && right !== null) return 1
      if (left !== null && right === null) return -1
      if (left !== null && right !== null && left !== right) return left - right
      return a.index - b.index
    }
    if (sort === 'fee') {
      const left = a.item.courier_fee_cent
      const right = b.item.courier_fee_cent
      if (left === null && right !== null) return 1
      if (left !== null && right === null) return -1
      if (left !== null && right !== null && left !== right) return right - left
      return a.index - b.index
    }
    const rankDiff = slotRank(a.item.expected_slot) - slotRank(b.item.expected_slot)
    if (rankDiff !== 0) return rankDiff
    const etaLeft = a.item.eta_minutes
    const etaRight = b.item.eta_minutes
    if (etaLeft === null && etaRight !== null) return 1
    if (etaLeft !== null && etaRight === null) return -1
    if (etaLeft !== null && etaRight !== null && etaLeft !== etaRight) return etaLeft - etaRight
    return a.index - b.index
  })
  return indexed.map((entry) => entry.item)
}

/** 仓库选项：首项固定「全部仓库」，其余按出现顺序去重。 */
export function warehouseOptionsOf(items: WarehouseItem[]): string[] {
  const names: string[] = []
  items.forEach((item) => {
    if (item.warehouse_name !== '' && names.indexOf(item.warehouse_name) < 0) {
      names.push(item.warehouse_name)
    }
  })
  return ['全部仓库'].concat(names)
}
