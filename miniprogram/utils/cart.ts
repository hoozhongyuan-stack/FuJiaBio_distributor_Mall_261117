/**
 * 购物车的纯逻辑：把接口原始结构收敛成页面直接可渲染的行，并给出「能否结算」的判定。
 *
 * 主包购物车页与代客购物车页共用这里的计算，避免两处各写一套口径。
 */

import { Cart, QuoteLineInput } from './api'
import { priceSourceText } from './format'
import { fenTextOrDash } from './money'

export interface CartRowView {
  item_id: number
  sku_unit_id: number
  product_name: string
  spec_text: string
  unit_name: string
  /** 商品封面公开 file_id 字符串（后端 B-13 下发；无图 null）。 */
  cover_key: string | null
  /** 换链后的本地临时路径；空串表示无图，由页面渲染无文字占位。 */
  cover_url: string
  qty: number
  unit_price_text: string
  line_amount_text: string
  price_source_text: string
  /** 空字符串表示该行可正常结算。 */
  invalid_reason: string
  min_order_met: boolean
  /** 可结算：有失效原因或未达起订量的行灰显且不参与提交。 */
  settleable: boolean
}

export interface CartSummary {
  rows: CartRowView[]
  goods_amount_text: string
  item_count: number
  settleable_count: number
  /** 存在不可结算行时不允许结算，避免「悄悄少下单」。 */
  blocked: boolean
  block_reason: string
  can_checkout: boolean
  price_visible: boolean
}

function toRow(item: Cart['items'][number]): CartRowView {
  const invalidReason = item.invalid_reason === null ? '' : item.invalid_reason
  const settleable = invalidReason === '' && item.min_order_met
  return {
    item_id: item.item_id,
    sku_unit_id: item.sku_unit_id,
    product_name: item.product_name,
    spec_text: item.spec_text,
    unit_name: item.unit_name,
    cover_key: item.cover_key ?? null,
    cover_url: '',
    qty: item.qty,
    unit_price_text: fenTextOrDash(item.unit_price_cent),
    line_amount_text: fenTextOrDash(item.line_amount_cent),
    price_source_text: item.price_source === null ? '' : priceSourceText(item.price_source),
    invalid_reason: invalidReason === '' && !item.min_order_met ? '未达起订量' : invalidReason,
    min_order_met: item.min_order_met,
    settleable,
  }
}

/** 汇总购物车：行视图、合计文案、是否可结算。 */
export function summarizeCart(cart: Cart | null): CartSummary {
  if (cart === null) {
    return {
      rows: [],
      goods_amount_text: '—',
      item_count: 0,
      settleable_count: 0,
      blocked: false,
      block_reason: '',
      can_checkout: false,
      price_visible: false,
    }
  }

  const rows = cart.items.map(toRow)
  const settleableRows = rows.filter((row) => row.settleable)
  const blockedRow = rows.find((row) => !row.settleable)
  const blocked = blockedRow !== undefined
  return {
    rows,
    goods_amount_text: fenTextOrDash(cart.goods_amount_cent),
    item_count: rows.length,
    settleable_count: settleableRows.length,
    blocked,
    block_reason: blockedRow === undefined ? '' : `${blockedRow.product_name}：${blockedRow.invalid_reason}`,
    // 价格不可见时后端不返回金额，无法试算，直接拦住。
    can_checkout: !blocked && settleableRows.length > 0 && cart.price_visible,
    price_visible: cart.price_visible,
  }
}

/** 报价/下单用的行（只取可结算行；传 selectedIds 时只取勾选行，保持购物车可见顺序）。 */
export function cartQuoteLines(cart: Cart, selectedIds?: number[]): QuoteLineInput[] {
  const selected = selectedIds === undefined ? null : new Set(selectedIds)
  return cart.items
    .filter((item) => item.invalid_reason === null && item.min_order_met)
    .filter((item) => selected === null || selected.has(item.item_id))
    .map((item) => ({ sku_unit_id: item.sku_unit_id, qty: item.qty }))
}

export interface CartSelectionRow extends CartRowView {
  selected: boolean
  selectable: boolean
}

export interface CartSelectionSummary {
  rows: CartSelectionRow[]
  /** 当前勾选的 item_id（仅含可结算行）。 */
  selected_ids: number[]
  selected_count: number
  all_selected: boolean
  /** 勾选行合计（分）；有勾选行金额缺失（价格不可见）时为 null。 */
  selected_amount_cent: number | null
  selected_amount_text: string
  can_checkout: boolean
  blocked: boolean
  block_reason: string
  price_visible: boolean
  item_count: number
  goods_amount_text: string
}

/**
 * 勾选态汇总（W-04）：失效/未达起订量的行不可勾选；只有勾选行参与合计与结算。
 * 「全选」只针对可结算行；选中合计直接累加后端 `line_amount_cent` 整数分，不做前端乘除。
 */
export function summarizeCartSelection(cart: Cart | null, selectedIds: number[]): CartSelectionSummary {
  if (cart === null) {
    return {
      rows: [],
      selected_ids: [],
      selected_count: 0,
      all_selected: false,
      selected_amount_cent: null,
      selected_amount_text: '—',
      can_checkout: false,
      blocked: false,
      block_reason: '',
      price_visible: false,
      item_count: 0,
      goods_amount_text: '—',
    }
  }
  const selectedSet = new Set(selectedIds)
  const settleableIds = cart.items
    .filter((item) => item.invalid_reason === null && item.min_order_met)
    .map((item) => item.item_id)
  const rows: CartSelectionRow[] = cart.items.map((item) => {
    const row = toRow(item)
    const selectable = row.settleable
    return { ...row, selectable, selected: selectable && selectedSet.has(item.item_id) }
  })
  const selectedRows = rows.filter((row) => row.selected)
  const selectedIdsFinal = selectedRows.map((row) => row.item_id)
  const amountItems = cart.items.filter((item) => selectedIdsFinal.indexOf(item.item_id) >= 0)
  let sum: number | null = 0
  for (const item of amountItems) {
    if (item.line_amount_cent === null || item.line_amount_cent === undefined) {
      sum = null
      break
    }
    sum += item.line_amount_cent
  }
  const selectedAmountCent = selectedRows.length === 0 ? null : sum
  return {
    rows,
    selected_ids: selectedIdsFinal,
    selected_count: selectedRows.length,
    all_selected: settleableIds.length > 0 && selectedRows.length === settleableIds.length,
    selected_amount_cent: selectedAmountCent,
    selected_amount_text: selectedAmountCent === null ? '—' : fenTextOrDash(selectedAmountCent),
    can_checkout: selectedRows.length > 0 && cart.price_visible,
    blocked: false,
    block_reason: '',
    price_visible: cart.price_visible,
    item_count: rows.length,
    goods_amount_text: fenTextOrDash(cart.goods_amount_cent),
  }
}
