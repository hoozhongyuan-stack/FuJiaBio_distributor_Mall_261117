/**
 * 财务轻量轴接口（M3-13）：代收交款、纸质回单核对。
 */

import { request } from './http'
import type {
  BatchActionResult,
  CashCollectionListResponse,
  CashCollectionQuery,
  MetaPaged,
  PaperReceiptDetail,
  PaperReceiptQuery,
  PaperReceiptSummary,
} from './types'

/** 代收交款列表（含筛选范围内待上交合计）。 */
export function fetchCashCollections(
  query: CashCollectionQuery,
): Promise<CashCollectionListResponse> {
  return request<CashCollectionListResponse>('GET', '/admin/cash-collections', {
    query: { ...query },
  })
}

/** 登记交款（金额累加且不得超过应收；幂等键必填）。 */
export function confirmCollection(
  taskNo: string,
  amountCent: number,
  voucherFileId: number | null,
  idempotencyKey: string,
): Promise<Record<string, unknown>> {
  return request<Record<string, unknown>>(
    'POST',
    `/cash-collections/${encodeURIComponent(taskNo)}/confirm`,
    {
      body: { amount_cent: amountCent, voucher_file_id: voucherFileId },
      idempotencyKey,
    },
  )
}

/** 纸质回单聚合列表（按送货单一行）。 */
export function fetchPaperReceipts(
  query: PaperReceiptQuery,
): Promise<MetaPaged<PaperReceiptSummary>> {
  return request<MetaPaged<PaperReceiptSummary>>('GET', '/admin/paper-receipts', {
    query: { ...query },
  })
}

/** 某送货单的回单逐页明细。 */
export function fetchPaperReceiptDetail(noteNo: string): Promise<PaperReceiptDetail> {
  return request<PaperReceiptDetail>('GET', `/paper-receipts/${encodeURIComponent(noteNo)}`)
}

/** 登记某一联某页交回（幂等键必填）。 */
export function receivePaperReceipt(
  receiptId: number,
  body: { archived_location?: string | null; remark?: string | null },
  idempotencyKey: string,
): Promise<PaperReceiptSummary> {
  return request<PaperReceiptSummary>('POST', `/paper-receipts/${receiptId}/receive`, {
    body,
    idempotencyKey,
  })
}

/**
 * 批量核对回单（`POST /paper-receipts/batch-confirm`，S15/P1-1）。
 * 入参为逐页行 `receipt_ids[]`（前端由各行 `receipt_ids` 展平去重得到）；
 * 单次上限 200（后端 422，前端先拦截）；逐条独立事务，单条失败进 `failed[]`
 * 不整批回滚；命中 5xx/锁超时由 `request` 抛 ApiError（整批中止，非业务失败）。
 */
export function batchConfirmReceipts(
  receiptIds: number[],
  idempotencyKey: string,
): Promise<BatchActionResult> {
  return request<BatchActionResult>('POST', '/paper-receipts/batch-confirm', {
    body: { receipt_ids: receiptIds },
    idempotencyKey,
  })
}
