/**
 * 商品与商品分类接口（B2/S2 后端端点，B4 前端接线）。
 *
 * 路径与字段以 `contracts/openapi.yaml` 为准：
 * - `GET/POST /admin/categories`、`PUT/DELETE /admin/categories/{id}`
 * - `GET /admin/products`、`GET/PUT /admin/products/{id}`、`POST /admin/products/batch-status`
 */

import { request } from './http'
import type { MetaPaged } from './types'

export type ProductStatus = 'draft' | 'on' | 'off'

export interface AdminCategory {
  id: number
  category_id: number
  name: string
  parent_id: number | null
  icon_key: string | null
  icon_url: string | null
  sort_no: number
  hidden: boolean
  product_count: number
}

export interface AdminLevelPrice {
  level_id: number
  amount_cent: number | null
  coupon_allowed: boolean
}

export interface AdminProductUnit {
  sku_unit_id: number
  unit_name: string
  factor_to_base: number
  base_price_cent: number
  min_order_qty: number
  sellable: boolean
  on_sale: boolean
  level_prices: AdminLevelPrice[]
}

export interface AdminProductSku {
  sku_id: number
  code: string
  spec_text: string
  base_unit: string
  weight_kg_milli: number | null
  on_sale: boolean
  units: AdminProductUnit[]
}

export interface AdminProduct {
  product_id: number
  code: string
  name: string
  category_id: number
  category_name: string
  status: ProductStatus
  detail_html: string
  image_keys: string[]
  skus: AdminProductSku[]
}

export interface AdminProductQuery {
  category_id?: number
  keyword?: string
  status?: ProductStatus
  only_on_sale?: boolean
  page?: number
  page_size?: number
}

export interface CategoryPayload {
  name: string
  parent_id?: number | null
  icon_key?: string | null
  sort_no?: number
  hidden?: boolean
}

export interface LevelPriceInput {
  level_id: number
  amount_cent: number | null
  coupon_allowed?: boolean
}

export interface ProductUnitInput {
  sku_unit_id?: number
  unit_name: string
  factor_to_base: number
  base_price_cent: number
  min_order_qty?: number
  sellable?: boolean
  level_prices?: LevelPriceInput[]
}

export interface ProductSkuInput {
  sku_id?: number
  code?: string
  spec_text?: string
  base_unit: string
  weight_kg?: number | null
  units: ProductUnitInput[]
}

export interface ProductUpdatePayload {
  code?: string
  name: string
  category_id: number
  status?: ProductStatus
  detail_html?: string
  image_keys?: string[]
  skus?: ProductSkuInput[]
}

export interface BatchProductStatusItem {
  product_id: number
  status: string
}

export interface BatchProductStatusResult {
  total: number
  succeeded: { product_id: number; status: ProductStatus }[]
  failed: { product_id: number; code: string; reason: string }[]
}

/** 分类列表（两级分类，含隐藏/排序/商品数）。 */
export function fetchAdminCategories(): Promise<{ items: AdminCategory[] }> {
  return request<{ items: AdminCategory[] }>('GET', '/admin/categories')
}

/** 新建分类（仅两级）。 */
export function createAdminCategory(
  body: CategoryPayload,
  idempotencyKey: string,
): Promise<AdminCategory> {
  return request<AdminCategory>('POST', '/admin/categories', { body, idempotencyKey })
}

/** 编辑分类（改名/排序/图标/显隐/父级）。 */
export function updateAdminCategory(
  categoryId: number,
  body: CategoryPayload,
  idempotencyKey: string,
): Promise<AdminCategory> {
  return request<AdminCategory>('PUT', `/admin/categories/${categoryId}`, {
    body,
    idempotencyKey,
  })
}

/** 删除分类（被商品引用或仍有子分类时 409）。 */
export function deleteAdminCategory(
  categoryId: number,
  idempotencyKey: string,
): Promise<{ deleted: boolean; category_id: number }> {
  return request<{ deleted: boolean; category_id: number }>(
    'DELETE',
    `/admin/categories/${categoryId}`,
    { idempotencyKey },
  )
}

/** 后台商品列表（筛选 + 分页）。 */
export function fetchAdminProducts(query: AdminProductQuery): Promise<MetaPaged<AdminProduct>> {
  return request<MetaPaged<AdminProduct>>('GET', '/admin/products', { query: { ...query } })
}

/** 商品详情（含 SKU/单位/等级价/图片键）。 */
export function fetchAdminProduct(productId: number): Promise<AdminProduct> {
  return request<AdminProduct>('GET', `/admin/products/${productId}`)
}

/** 编辑商品（编号仅允许改一次；价格变更另需 price.edit）。 */
export function updateAdminProduct(
  productId: number,
  body: ProductUpdatePayload,
  idempotencyKey: string,
): Promise<AdminProduct> {
  return request<AdminProduct>('PUT', `/admin/products/${productId}`, {
    body,
    idempotencyKey,
  })
}

/** 批量上下架（逐条部分成功、上限 200、幂等键必填）。 */
export function batchProductStatus(
  items: BatchProductStatusItem[],
  idempotencyKey: string,
): Promise<BatchProductStatusResult> {
  return request<BatchProductStatusResult>('POST', '/admin/products/batch-status', {
    body: { items },
    idempotencyKey,
  })
}
