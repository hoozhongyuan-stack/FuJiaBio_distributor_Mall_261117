/**
 * 履约单据与打印轴接口（M3-13）：送货单、打印任务、打印设置。
 * 路径与字段以 `contracts/openapi.yaml` 为准。
 */

import { request } from './http'
import type {
  AdminPrintJobQuery,
  MetaPaged,
  PrintJob,
  PrintJobBatchResult,
  PrintSettings,
  PrintView,
} from './types'

/** 打印任务队列（`GET /admin/print-jobs`）。 */
export function fetchPrintJobs(query: AdminPrintJobQuery): Promise<MetaPaged<PrintJob>> {
  return request<MetaPaged<PrintJob>>('GET', '/admin/print-jobs', { query: { ...query } })
}

/** 建打印任务（首次或补打；补打必填原因）。 */
export function createPrintJob(
  noteNo: string,
  body: { pages?: number; is_reprint?: boolean; reprint_reason?: string | null },
  idempotencyKey: string,
): Promise<PrintJob> {
  return request<PrintJob>('POST', `/delivery-notes/${encodeURIComponent(noteNo)}/print-jobs`, {
    body,
    idempotencyKey,
  })
}

/** 人工确认出纸（打印轴唯一成功事件）。 */
export function confirmPrintJob(jobId: number, idempotencyKey: string): Promise<PrintJob> {
  return request<PrintJob>('POST', `/print-jobs/${jobId}/confirm`, { idempotencyKey })
}

/** 登记打印失败/卡纸（订单停留待打印）。 */
export function failPrintJob(
  jobId: number,
  reason: string,
  idempotencyKey: string,
): Promise<PrintJob> {
  return request<PrintJob>('POST', `/print-jobs/${jobId}/fail`, {
    body: { reason },
    idempotencyKey,
  })
}

/** 批量打印（逐单返回 job_id/skipped/error）。 */
export function batchPrintJobs(
  orderNos: string[],
  skipPrinted: boolean,
  idempotencyKey: string,
): Promise<PrintJobBatchResult> {
  return request<PrintJobBatchResult>('POST', '/print-jobs/batch', {
    body: { order_nos: orderNos, skip_printed: skipPrinted },
    idempotencyKey,
  })
}

/** 获取送货单打印视图（三联数据，按页）。 */
export function fetchPrintView(orderNo: string, page = 1): Promise<PrintView> {
  return request<PrintView>('GET', `/orders/${encodeURIComponent(orderNo)}/delivery-note`, {
    query: { page },
  })
}

/** 创建或取当前有效版本（幂等）。 */
export function ensureDeliveryNote(orderNo: string, idempotencyKey: string): Promise<PrintView> {
  return request<PrintView>('POST', `/orders/${encodeURIComponent(orderNo)}/delivery-note`, {
    idempotencyKey,
  })
}

/** 读取打印设置。 */
export function fetchPrintSettings(): Promise<PrintSettings> {
  return request<PrintSettings>('GET', '/admin/print-settings')
}

/** 保存打印设置（下一次打印生效，不影响已打印版本）。 */
export function updatePrintSettings(body: PrintSettings): Promise<PrintSettings> {
  return request<PrintSettings>('PUT', '/admin/print-settings', { body })
}

/** 生成版式校准样张（不绑定订单，不落打印任务）。 */
export function testPrintSettings(): Promise<PrintView> {
  return request<PrintView>('POST', '/admin/print-settings/test')
}
