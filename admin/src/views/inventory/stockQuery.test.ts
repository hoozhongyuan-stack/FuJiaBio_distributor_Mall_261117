import { describe, expect, it } from 'vitest'

import type { InventoryStockReport } from '@/api/types'
import {
  filterStockBalances,
  filterStockMovements,
  movementKindLabel,
  movementRefTypeLabel,
  movementSourceText,
  signedQtyText,
  summarizeStock,
  warehouseDisplayName,
} from './stockQuery'

function report(overrides: Partial<InventoryStockReport> = {}): InventoryStockReport {
  return {
    sku_code: 'SKU-001',
    on_hand_total: 30,
    cost_value_cent_total: 9000,
    sales_order_count: 0,
    balances: [
      { warehouse_id: 1, warehouse_name: '总仓', on_hand: 10, reserved: 2, cost_value_cent: 3000 },
      { warehouse_id: 2, warehouse_name: '分仓', on_hand: 20, reserved: 5, cost_value_cent: 6000 },
    ],
    movements: [
      {
        movement_id: 1,
        warehouse_id: 1,
        kind: 'opening',
        qty_delta: 10,
        amount_cent: 3000,
        ref_type: null,
        ref_no: null,
      },
      {
        movement_id: 2,
        warehouse_id: 2,
        kind: 'outbound',
        qty_delta: -3,
        amount_cent: 900,
        ref_type: 'order',
        ref_no: 'XS001',
      },
    ],
    ...overrides,
  }
}

describe('库存查询纯逻辑', () => {
  it('全部仓库汇总使用后端总额，可用量 = 现存 − 预占', () => {
    const summary = summarizeStock(report(), null)
    expect(summary).toEqual({
      onHand: 30,
      reserved: 7,
      available: 23,
      costValueCent: 9000,
      salesOrderCount: 0,
    })
  })

  it('切换仓库后余额/流水/汇总按仓库重算', () => {
    const data = report()
    expect(filterStockBalances(data, 2).map((row) => row.warehouse_id)).toEqual([2])
    expect(filterStockMovements(data, 2).map((row) => row.movement_id)).toEqual([2])
    expect(summarizeStock(data, 2)).toEqual({
      onHand: 20,
      reserved: 5,
      available: 15,
      costValueCent: 6000,
      salesOrderCount: 0,
    })
  })

  it('成本字段为 null 时汇总返回 null；缺失仓库名回退 #id', () => {
    const hidden = report({
      cost_value_cent_total: null,
      balances: [
        { warehouse_id: 1, warehouse_name: '总仓', on_hand: 10, reserved: 2, cost_value_cent: null },
      ],
    })
    expect(summarizeStock(hidden, null).costValueCent).toBeNull()
    expect(warehouseDisplayName(hidden, 1)).toBe('总仓（#1）')
    expect(warehouseDisplayName(hidden, 9)).toBe('#9')
    expect(warehouseDisplayName(hidden, undefined)).toBe('—')
    expect(signedQtyText(5)).toBe('+5')
    expect(signedQtyText(-3)).toBe('-3')
  })

  it('库存流水类型与来源单据中文映射，未知值用 — 兜底', () => {
    expect(movementKindLabel('opening')).toBe('期初导入')
    expect(movementKindLabel('sale_out')).toBe('销售出库')
    expect(movementKindLabel('unknown_kind')).toBe('—')
    expect(movementKindLabel(null)).toBe('—')
    expect(movementRefTypeLabel('order')).toBe('销售订单')
    expect(movementRefTypeLabel('unknown_ref')).toBe('—')
    expect(movementRefTypeLabel(undefined)).toBe('—')
    const data = report()
    expect(movementSourceText(data.movements[0]!)).toBe('—')
    expect(movementSourceText(data.movements[1]!)).toBe('销售订单 / XS001')
    expect(movementSourceText({ ...data.movements[1]!, ref_type: 'unknown_ref' })).toBe(
      '— / XS001',
    )
  })

  it('历史订单数按所选仓库过滤', () => {
    const data = report({
      sales_order_count: 5,
      sales_order_counts: [
        { warehouse_id: 1, count: 4 },
        { warehouse_id: 2, count: 1 },
      ],
    })
    expect(summarizeStock(data, null).salesOrderCount).toBe(5)
    expect(summarizeStock(data, 1).salesOrderCount).toBe(4)
    expect(summarizeStock(data, 2).salesOrderCount).toBe(1)
    expect(summarizeStock(data, 9).salesOrderCount).toBe(0)
  })
})
