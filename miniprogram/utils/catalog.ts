/**
 * 商品目录与选规格纯逻辑（MP-B1）：
 * - 分类树拆分为一级横条 + 二级侧栏；
 * - 商品列表价格文案、价格排序（不造假销量，销量类字段后端未提供）；
 * - 商品详情规格/单位选择、起订量与 99 上限、小计（整数分运算，禁止浮点换元）。
 *
 * 只做纯计算，不发请求、不触碰 wx；字段口径以 `contracts/openapi.yaml` 为准。
 */

import type { Category, ProductDetail, ProductSku, ProductSummary, ProductUnit } from './api'
import { fenToYuan } from './money'

export interface CategoryTree {
  parents: Category[]
  childrenByParent: Record<string, Category[]>
  all: Category[]
}

/** 拆分两级分类树：没有父级的为一级分类，其余按 parent_id 归入对应二级数组。 */
export function buildCategoryTree(categories: Category[]): CategoryTree {
  const all = [...categories].sort((a, b) => a.sort_no - b.sort_no || a.id - b.id)
  const parents = all.filter((item) => item.parent_id === null)
  const childrenByParent: Record<string, Category[]> = {}
  for (const item of all) {
    if (item.parent_id === null) continue
    const key = String(item.parent_id)
    if (childrenByParent[key] === undefined) childrenByParent[key] = []
    childrenByParent[key].push(item)
  }
  return { parents, childrenByParent, all }
}

/** 一级/二级分类对应的商品查询分类 id 集合：父级「全部」展开为子级逐个查询。 */
export function categoryQueryIds(tree: CategoryTree, parentId: number, childId: number): number[] {
  // parentId=0 表示「全部商品」，不按分类过滤；childId=0 表示父级下「全部」。
  if (parentId <= 0) return childId <= 0 ? [] : [childId]
  const parent = tree.parents.find((item) => item.id === parentId)
  if (parent === undefined) return []
  const children = tree.childrenByParent[String(parent.id)] ?? []
  if (children.length === 0) return [parent.id]
  if (childId <= 0) return children.map((child) => child.id)
  return [childId]
}

/** 商品列表价格文案：未获准看价时不返回 price_range_cent。 */
export function productSummaryPriceText(item: ProductSummary): string {
  const range = item.price_range_cent
  if (range === undefined || range === null) return '登录查看'
  if (range.min === range.max) return `¥${fenToYuan(range.min)}`
  return `¥${fenToYuan(range.min)}~${fenToYuan(range.max)}`
}

export type CategorySort = 'default' | 'price_asc' | 'price_desc'

/** 价格排序：按 price_range_cent 的下限比较；无价格商品沉底，保持原相对顺序。 */
export function sortProductSummaries(items: ProductSummary[], sort: CategorySort): ProductSummary[] {
  if (sort === 'default') return [...items]
  const direction = sort === 'price_asc' ? 1 : -1
  return items
    .map((item, index) => ({ item, index }))
    .sort((a, b) => {
      const pa = a.item.price_range_cent
      const pb = b.item.price_range_cent
      if (pa === undefined || pa === null) {
        if (pb === undefined || pb === null) return a.index - b.index
        return 1
      }
      if (pb === undefined || pb === null) return -1
      if (pa.min !== pb.min) return (pa.min - pb.min) * direction
      return a.index - b.index
    })
    .map((entry) => entry.item)
}

export interface SkuUnitChoice {
  sku: ProductSku
  unit: ProductUnit
}

/** 按 sku_unit_id 在商品详情里定位规格与销售单位。 */
export function findSkuUnit(detail: ProductDetail, skuUnitId: number): SkuUnitChoice | null {
  for (const sku of detail.skus) {
    for (const unit of sku.units) {
      if (unit.sku_unit_id === skuUnitId) return { sku, unit }
    }
  }
  return null
}

/** 默认可选单位：优先首个可加购且非零库存单位，否则首个单位。 */
export function defaultSkuUnitId(detail: ProductDetail): number | null {
  let first: number | null = null
  for (const sku of detail.skus) {
    for (const unit of sku.units) {
      if (first === null) first = unit.sku_unit_id
      if (unitAvailable(unit)) return unit.sku_unit_id
    }
  }
  return first
}

export const SKU_QTY_MAX = 99

/** 单位是否可选：可加购且未零库存（库存字段缺失=后端未下发按可购买处理）。 */
export function unitAvailable(unit: ProductUnit): boolean {
  if (!unit.can_add_to_cart) return false
  if (unit.stock_available === 0) return false
  return true
}

/** 步进上限：min(99, stock_available)；库存未下发时按 99。 */
export function skuMaxQty(unit: ProductUnit): number {
  if (unit.stock_available === undefined || unit.stock_available === null) return SKU_QTY_MAX
  const stock = Math.trunc(unit.stock_available)
  if (!Number.isFinite(stock) || stock <= 0) return 0
  return Math.min(SKU_QTY_MAX, stock)
}

/** 数量收敛：不低于起订量（至少 1），不高于 min(99, 可售库存)。 */
export function clampSkuQty(qty: number, minOrderQty: number, stockAvailable?: number | null): number {
  const min = Math.max(1, Math.trunc(minOrderQty > 0 ? minOrderQty : 1))
  const upper =
    stockAvailable === undefined || stockAvailable === null
      ? SKU_QTY_MAX
      : Math.max(0, Math.min(SKU_QTY_MAX, Math.trunc(stockAvailable)))
  if (upper < min) return upper
  const value = Number.isFinite(qty) ? Math.trunc(qty) : min
  if (value < min) return min
  if (value > upper) return upper
  return value
}

/** 字符串/数字是否为公开文件 id（商品 image_keys、分类 icon_key 均为公开 file_id 字符串）。 */
export function publicFileId(value: string | number | null | undefined): number | null {
  if (typeof value === 'number') {
    return Number.isSafeInteger(value) && value > 0 ? value : null
  }
  if (typeof value !== 'string') return null
  const trimmed = value.trim()
  if (!/^\d+$/.test(trimmed)) return null
  const id = Number(trimmed)
  return Number.isSafeInteger(id) && id > 0 ? id : null
}

/**
 * 公开 file_id → `GET /files/{id}` 本地路径；失败返回空串由页面显示占位。
 * 注意：`GET /files/{id}` 挂 `AuthedSession`，`visibility=public` 只表示任意已认证主体可读；
 * 无登录态（`authenticated=false`）直接返回空串、不发请求，由页面走设计内占位。
 */
export async function resolvePublicFileImage(
  value: string | number | null | undefined,
  loader: (fileId: number) => Promise<string>,
  authenticated = true,
): Promise<string> {
  if (!authenticated) return ''
  const id = publicFileId(value)
  if (id === null) return ''
  try {
    return await loader(id)
  } catch {
    return ''
  }
}

/** 并发受限映射：按输入顺序返回结果，最大并发 `limit`（建议 5–8）。 */
export async function mapWithConcurrency<T, R>(
  items: T[],
  limit: number,
  worker: (item: T, index: number) => Promise<R>,
): Promise<R[]> {
  const max = Math.max(1, Math.trunc(limit))
  const results: R[] = new Array<R>(items.length)
  let cursor = 0
  async function run(): Promise<void> {
    for (;;) {
      const index = cursor
      cursor += 1
      if (index >= items.length) return
      results[index] = await worker(items[index], index)
    }
  }
  const workers: Array<Promise<void>> = []
  for (let i = 0; i < Math.min(max, items.length); i += 1) workers.push(run())
  await Promise.all(workers)
  return results
}

/** 小计（整数分）：价格不可见返回 null；只做整数乘法，不出现浮点换元。 */
export function skuSubtotalCent(unit: ProductUnit, qty: number): number | null {
  if (unit.price_cent === null || unit.price_cent === undefined) return null
  return unit.price_cent * qty
}

export function skuPriceText(unit: ProductUnit): string {
  if (unit.price_cent === null || unit.price_cent === undefined) return '登录审核后查看'
  return `¥${fenToYuan(unit.price_cent)}`
}

/** 可售库存文案：后端未下发库存（价格不可见）时显示「登录后查看」。 */
export function skuStockText(unit: ProductUnit, baseUnit: string): string {
  if (unit.stock_available === null || unit.stock_available === undefined) return '登录后查看'
  return `${unit.stock_available} ${baseUnit}`.trim()
}

/** 规格说明：整箱/单瓶换算（仅用于提示，不参与金额计算）。 */
export function unitFactorText(unit: ProductUnit, baseUnit: string): string {
  if (unit.factor_to_base > 1) return `1 ${unit.unit_name} = ${unit.factor_to_base} ${baseUnit}`
  return ''
}

/** 每箱瓶数：取该商品各单位换算率的最大值（用于分类页每箱瓶数筛选，见 B1 登记）。 */
export function productPackSize(detail: ProductDetail): number | null {
  let max: number | null = null
  for (const sku of detail.skus) {
    for (const unit of sku.units) {
      if (unit.factor_to_base > 1 && (max === null || unit.factor_to_base > max)) {
        max = unit.factor_to_base
      }
    }
  }
  return max
}
