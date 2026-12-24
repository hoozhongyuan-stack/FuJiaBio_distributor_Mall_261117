/**
 * 库存查询页纯逻辑（第一批接线）：
 * 基于 `GET /admin/inventory/stock?sku_code=` 的仓库余额与最近 50 条流水做前端汇总/筛选；
 * 可用量 = 现存数量 − 预占数量；成本字段缺省（null）时显示「—」，不猜测。
 */

import type {
  InventoryStockBalance,
  InventoryStockMovement,
  InventoryStockReport,
} from '@/api/types'

export interface StockSummary {
  onHand: number
  reserved: number
  available: number
  costValueCent: number | null
  salesOrderCount: number
}

export function filterStockBalances(
  report: InventoryStockReport,
  warehouseId: number | null,
): InventoryStockBalance[] {
  if (warehouseId === null) return report.balances
  return report.balances.filter((row) => row.warehouse_id === warehouseId)
}

export function filterStockMovements(
  report: InventoryStockReport,
  warehouseId: number | null,
): InventoryStockMovement[] {
  if (warehouseId === null) return report.movements
  return report.movements.filter((row) => row.warehouse_id === warehouseId)
}

export function summarizeStock(
  report: InventoryStockReport,
  warehouseId: number | null,
): StockSummary {
  const balances = filterStockBalances(report, warehouseId)
  const onHand =
    warehouseId === null
      ? report.on_hand_total
      : balances.reduce((sum, row) => sum + row.on_hand, 0)
  const reserved = balances.reduce((sum, row) => sum + row.reserved, 0)
  let costValueCent: number | null
  if (warehouseId === null) {
    costValueCent = report.cost_value_cent_total
  } else if (balances.some((row) => row.cost_value_cent === null)) {
    costValueCent = null
  } else {
    costValueCent = balances.reduce((sum, row) => sum + (row.cost_value_cent ?? 0), 0)
  }
  return {
    onHand,
    reserved,
    available: onHand - reserved,
    costValueCent,
    salesOrderCount: report.sales_order_count,
  }
}

export function warehouseDisplayName(
  report: InventoryStockReport,
  warehouseId: number | undefined,
): string {
  if (warehouseId === undefined) return '—'
  const row = report.balances.find((item) => item.warehouse_id === warehouseId)
  return row ? `${row.warehouse_name}（#${row.warehouse_id}）` : `#${warehouseId}`
}

export function signedQtyText(delta: number): string {
  return delta > 0 ? `+${delta}` : String(delta)
}
