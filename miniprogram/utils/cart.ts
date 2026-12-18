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

/** 报价/下单用的行（只取可结算行）。 */
export function cartQuoteLines(cart: Cart): QuoteLineInput[] {
  return cart.items
    .filter((item) => item.invalid_reason === null && item.min_order_met)
    .map((item) => ({ sku_unit_id: item.sku_unit_id, qty: item.qty }))
}
