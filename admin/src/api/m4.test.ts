/**
 * M4 接口拼装的契约核对：路径、方法、`Idempotency-Key` 与请求体。
 *
 * 页面单测里 `@/api/m4` 整体被替换成 mock，因此这里用真实实现 + 假 fetch 守住
 * 「写操作必须带幂等键、附件上传必须是原始字节、导出/下载走二进制响应」。
 */
import { readdirSync, readFileSync } from 'node:fs'
import { join } from 'node:path'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import {
  closeTransferVariance,
  createAfterSale,
  createPurchaseOrder,
  createSupplierSettlement,
  downloadAttachment,
  initiateRefund,
  paySettlement,
  receiveAfterSale,
  recordStockCount,
  refundAndCloseOrder,
  retryRefund,
  uploadAttachment,
} from './m4'

interface Call {
  url: string
  init: RequestInit
}

let calls: Call[] = []

function jsonResponse(body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status: 200,
    headers: { 'content-type': 'application/json' },
  })
}

function headersOf(init: RequestInit): Record<string, string> {
  return (init.headers ?? {}) as Record<string, string>
}

beforeEach(() => {
  calls = []
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string, init: RequestInit = {}) => {
      calls.push({ url, init })
      return jsonResponse({ ok: true })
    }),
  )
})

afterEach(() => {
  vi.unstubAllGlobals()
})

describe('M4 接口拼装', () => {
  it('代客发起售后：订单路径 + X-Acting-Customer-Id + Idempotency-Key + 契约请求体', async () => {
    await createAfterSale(
      'XS202612210001',
      {
        kind: 'return_refund',
        reason: '破损',
        description: '已拍照',
        is_complaint: true,
        proof_file_ids: [31, 32],
        items: [{ order_item_id: 11, qty: 1, refund_cent: 9_600 }],
      },
      5,
      'after-sale-create-1',
    )

    expect(calls).toHaveLength(1)
    expect(calls[0].url).toBe('/api/v1/orders/XS202612210001/after-sales')
    expect(calls[0].init.method).toBe('POST')
    const headers = headersOf(calls[0].init)
    expect(headers['Idempotency-Key']).toBe('after-sale-create-1')
    expect(headers['X-Acting-Customer-Id']).toBe('5')
    expect(JSON.parse(String(calls[0].init.body))).toEqual({
      kind: 'return_refund',
      reason: '破损',
      description: '已拍照',
      is_complaint: true,
      proof_file_ids: [31, 32],
      items: [{ order_item_id: 11, qty: 1, refund_cent: 9_600 }],
    })
  })

  it('新建采购单：POST + Idempotency-Key + 契约请求体', async () => {
    await createPurchaseOrder(
      {
        supplier_id: 7,
        warehouse_id: 3,
        remark: '',
        items: [{ sku_code: 'SKU-001', unit_name: '箱', qty_ordered: 2, unit_price_cent: 12_000 }],
      },
      'po-create-1',
    )

    expect(calls).toHaveLength(1)
    expect(calls[0].url).toBe('/api/v1/admin/purchase-orders')
    expect(calls[0].init.method).toBe('POST')
    expect(headersOf(calls[0].init)['Idempotency-Key']).toBe('po-create-1')
    expect(JSON.parse(String(calls[0].init.body))).toEqual({
      supplier_id: 7,
      warehouse_id: 3,
      remark: '',
      items: [{ sku_code: 'SKU-001', unit_name: '箱', qty_ordered: 2, unit_price_cent: 12_000 }],
    })
  })

  it('登记结算付款：付款方式闭集随请求体一起提交', async () => {
    await paySettlement(
      'delivery-fee',
      'JZ202612210001',
      {
        amount_cent: 40_000,
        method: 'wechat',
        account: 'wx-1',
        voucher_file_id: 42,
        note: '首期',
      },
      'settlement-pay-1',
    )

    expect(calls[0].url).toBe('/api/v1/admin/delivery-fee/settlements/JZ202612210001/pay')
    expect(headersOf(calls[0].init)['Idempotency-Key']).toBe('settlement-pay-1')
    expect(JSON.parse(String(calls[0].init.body))).toEqual({
      amount_cent: 40_000,
      method: 'wechat',
      account: 'wx-1',
      voucher_file_id: 42,
      note: '首期',
    })
  })

  it('退款并关单：订单维度路径 + 三要素 + 幂等键', async () => {
    await refundAndCloseOrder(
      'XS202612210001',
      { refund_person: '张三', payee: '客户', voucher_file_id: 42, remark: '' },
      'refund-close-1',
    )

    expect(calls[0].url).toBe('/api/v1/orders/XS202612210001/refund-and-close')
    expect(headersOf(calls[0].init)['Idempotency-Key']).toBe('refund-close-1')
  })

  it('售后收货 / 发起退款 / 退款重试都带幂等键', async () => {
    await receiveAfterSale(
      'AS202612210001',
      {
        warehouse_id: 3,
        items: [{ order_item_id: 11, received_qty: 2, restock_qty: 2, damage_qty: 0 }],
      },
      'as-receive-1',
    )
    await initiateRefund('AS202612210001', { channel: 'offline' }, 'refund-create-1')
    await retryRefund('TK202612210001', 'refund-retry-1')

    expect(calls.map((call) => call.url)).toEqual([
      '/api/v1/after-sales/AS202612210001/receive',
      '/api/v1/after-sales/AS202612210001/refund',
      '/api/v1/refunds/TK202612210001/retry',
    ])
    expect(calls.map((call) => headersOf(call.init)['Idempotency-Key'])).toEqual([
      'as-receive-1',
      'refund-create-1',
      'refund-retry-1',
    ])
  })

  it('录入实盘与差异核销：明细数组随请求体提交', async () => {
    await recordStockCount(
      'PD202612210001',
      [{ sku_id: 5, counted_qty: 22, reason: '', disposition: 'shortage_ticket' }],
      'count-record-1',
    )
    await closeTransferVariance(
      'DB202612210001',
      { kind: 'loss', reason: '运输破损', items: [{ sku_id: 5, qty: 2 }] },
      'transfer-variance-1',
    )

    expect(calls[0].url).toBe('/api/v1/admin/stock-counts/PD202612210001/count')
    expect(JSON.parse(String(calls[0].init.body))).toEqual({
      items: [{ sku_id: 5, counted_qty: 22, reason: '', disposition: 'shortage_ticket' }],
    })
    expect(calls[1].url).toBe('/api/v1/admin/transfers/DB202612210001/variances')
    expect(JSON.parse(String(calls[1].init.body))).toEqual({
      kind: 'loss',
      reason: '运输破损',
      items: [{ sku_id: 5, qty: 2 }],
    })
  })

  it('生成供应商对账单带幂等键', async () => {
    await createSupplierSettlement(
      { supplier_id: 7, period_start: '2026-12-01', period_end: '2026-12-15' },
      'ss-create-1',
    )

    expect(calls[0].url).toBe('/api/v1/admin/supplier-settlements')
    expect(headersOf(calls[0].init)['Idempotency-Key']).toBe('ss-create-1')
  })

  it('附件上传：原始字节 + Content-Type，幂等键可选', async () => {
    const file = new Blob(['pdf-bytes'], { type: 'application/pdf' })
    await uploadAttachment(file, 'application/pdf')
    await uploadAttachment(file, 'image/png', 'file-upload-1')

    expect(calls[0].url).toBe('/api/v1/files')
    expect(calls[0].init.method).toBe('POST')
    expect(headersOf(calls[0].init)['Content-Type']).toBe('application/pdf')
    expect(headersOf(calls[0].init)['Idempotency-Key']).toBeUndefined()
    expect(calls[0].init.body).toBe(file)
    expect(headersOf(calls[1].init)['Idempotency-Key']).toBe('file-upload-1')
  })

  it('附件下载：二进制响应 + 文件名', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async (url: string, init: RequestInit = {}) => {
        calls.push({ url, init })
        return new Response('a,b\n1,2\n', {
          status: 200,
          headers: {
            'content-type': 'text/csv; charset=utf-8',
            'content-disposition': 'attachment; filename="commission-settlements.csv"',
          },
        })
      }),
    )

    const file = await downloadAttachment(9)
    expect(calls[0].url).toBe('/api/v1/files/9')
    expect(file.fileName).toBe('commission-settlements.csv')
    expect(file.contentType).toContain('text/csv')
    // B5 第二批：同步导出（提成/客户对账）已删，统一走 /admin/export-jobs 异步任务，
    // 此处不再断言同步 CSV 端点调用。
  })
})

describe('B6 下线收口（前端残留断言）', () => {
  const srcRoot = join(process.cwd(), 'src')

  function sourceFiles(dir: string): string[] {
    return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
      const full = join(dir, entry.name)
      if (entry.isDirectory()) return sourceFiles(full)
      if (!/\.(ts|vue)$/.test(entry.name) || /\.test\.ts$/.test(entry.name)) return []
      return [full]
    })
  }

  it('三个已下线同步导出路径与对应下载函数在源码中无残留引用', () => {
    const forbidden = [
      '/admin/orders/export',
      '/admin/reconciliations/customers/export',
      '/admin/reconciliations/suppliers/export',
      'exportCustomerReconciliation',
      'exportSupplierReconciliation',
      'exportOrders',
    ]
    const hits: string[] = []
    for (const file of sourceFiles(srcRoot)) {
      const text = readFileSync(file, 'utf8')
      for (const needle of forbidden) {
        if (text.includes(needle)) hits.push(`${file}: ${needle}`)
      }
    }
    expect(hits).toEqual([])
  })

  it('P1-1 保留的提成/配送费同步导出函数与 saveBlob 仍在', () => {
    const api = readFileSync(join(srcRoot, 'api/m4.ts'), 'utf8')
    expect(api).toContain('export function exportCommissionSettlements')
    expect(api).toContain('export function exportDeliveryFeeSettlements')
    const download = readFileSync(join(srcRoot, 'utils/download.ts'), 'utf8')
    expect(download).toContain('export function saveBlob')
  })
})
