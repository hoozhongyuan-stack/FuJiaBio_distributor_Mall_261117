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
  let salesOrderCount = report.sales_order_count
  if (warehouseId !== null && report.sales_order_counts) {
    salesOrderCount =
      report.sales_order_counts.find((row) => row.warehouse_id === warehouseId)?.count ?? 0
  }
  return {
    onHand,
    reserved,
    available: onHand - reserved,
    costValueCent,
    salesOrderCount,
  }
}

const MOVEMENT_KIND_LABELS: Record<string, string> = {
  opening: '期初导入',
  opening_import_row: '期初导入',
  purchase_in: '采购入库',
  purchase_return_out: '采购退货出库',
  sale_out: '销售出库',
  outbound: '销售出库',
  order_out: '销售出库',
  return_in: '退货入库',
  return_inbound: '退货入库',
  after_sale_return_in: '售后退货入库',
  delivery_rejected_in: '拒收退回入库',
  cancel_return_in: '取消退回入库',
  shortage_return_in: '少货回补入库',
  loss_out: '报损出库',
  adjust_in: '盘盈调整',
  adjust_out: '盘亏调整',
  count_gain: '盘盈入库',
  count_loss: '盘亏出库',
  transfer_in: '调拨入库',
  transfer_out: '调拨出库',
  reserve: '预占',
  release: '释放预占',
  consume: '预占消耗',
}

const MOVEMENT_REF_TYPE_LABELS: Record<string, string> = {
  opening_import_row: '期初导入行',
  order: '销售订单',
  outbound: '出库单',
  outbound_item: '出库单明细',
  return_inbound: '退货入库单',
  after_sale_item: '售后单明细',
  purchase_receipt_item: '采购入库单明细',
  purchase_return_item: '采购退货单明细',
  stock_count_item: '盘点单明细',
  transfer_item: '调拨单明细',
}

/** 库存流水类型中文映射；未知值用「—」兜底。 */
export function movementKindLabel(kind: string | null | undefined): string {
  if (!kind) return '—'
  return MOVEMENT_KIND_LABELS[kind.trim()] ?? '—'
}

/** 来源单据类型中文映射；未知值用「—」兜底。 */
export function movementRefTypeLabel(refType: string | null | undefined): string {
  if (!refType) return '—'
  return MOVEMENT_REF_TYPE_LABELS[refType.trim()] ?? '—'
}

/** 来源单据展示：类型中文 / 单号；两者都缺省时「—」。 */
export function movementSourceText(movement: InventoryStockMovement): string {
  const refType = movement.ref_type?.trim()
  const refNo = movement.ref_no?.trim()
  if (!refType && !refNo) return '—'
  return `${movementRefTypeLabel(refType)} / ${refNo || '—'}`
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
