/**
 * 单据编号规则静态常量表（S5 只读页唯一数据源）。
 *
 * 口径来源：`migrations/0001_init.sql` 的 `document_sequence` /
 * `next_document_no(prefix, business_date, min_width DEFAULT 4)`（C23），
 * 以及 `crates/workflows/src/*.rs` 中各单据实际取号前缀。
 * 本表只读展示，规则变更需改代码与迁移；页面不提供保存入口。
 */

export const DOCUMENT_NUMBER_DEFAULT_DIGITS = 4
export const DOCUMENT_NUMBER_TIMING = '单据创建同事务'
export const DOCUMENT_NUMBER_READONLY_NOTICE = '本页只读，规则变更需改代码与迁移'
export const DOCUMENT_NUMBER_RECYCLE_NOTE = '取号失败不回收复用'
export const DOCUMENT_NUMBER_EXAMPLE_DATE = '20261215'

export interface DocumentNumberRule {
  /** 两位大写前缀（库层 CHECK `^[A-Z]{2}$`）。 */
  prefix: string
  /** 单据名称。 */
  document: string
  /** 示例单号（按 2026-12-15 第 1 笔生成）。 */
  example: string
  /** 流水位数（默认 4 位，超过 9999 自然扩位）。 */
  digits: number
  /** 取号时机。 */
  timing: string
  /** 代码中取号位置，便于核对。 */
  source: string
}

/** 生成示例单号：前缀 + YYYYMMDD + 补零流水。 */
export function documentNumberExample(
  prefix: string,
  businessDate: string = DOCUMENT_NUMBER_EXAMPLE_DATE,
  serial = 1,
  digits: number = DOCUMENT_NUMBER_DEFAULT_DIGITS,
): string {
  return `${prefix}${businessDate}${String(serial).padStart(digits, '0')}`
}

function rule(prefix: string, document: string, source: string): DocumentNumberRule {
  return {
    prefix,
    document,
    example: documentNumberExample(prefix),
    digits: DOCUMENT_NUMBER_DEFAULT_DIGITS,
    timing: DOCUMENT_NUMBER_TIMING,
    source,
  }
}

/**
 * 全部单据编号规则（与后端 `next_document_no` 调用点逐条对照）。
 * `RT` 为退货/拒收/少货三类入库单共用前缀，分列展示便于业务核对。
 */
export const DOCUMENT_NUMBER_RULES: DocumentNumberRule[] = [
  rule('XS', '销售订单', 'crates/workflows/src/submit_order.rs'),
  rule('ZF', '支付单', 'crates/workflows/src/payment.rs'),
  rule('AS', '售后单', 'crates/workflows/src/after_sale.rs'),
  rule('SH', '送货单', 'crates/workflows/src/delivery_note.rs'),
  rule('CK', '出库单', 'crates/workflows/src/confirm_outbound.rs'),
  rule('PS', '配送任务单', 'crates/workflows/src/confirm_outbound.rs'),
  rule('QX', '取消单', 'crates/workflows/src/cancellation.rs'),
  rule('RT', '退货入库单（取消随单）', 'crates/workflows/src/cancellation.rs'),
  rule('RT', '拒收退回单', 'crates/workflows/src/delivery_reject.rs'),
  rule('RT', '少货退货入库单', 'crates/workflows/src/sign.rs'),
  rule('TK', '退款单', 'crates/workflows/src/return_accept.rs'),
  rule('PD', '盘点单', 'crates/workflows/src/stock_ops.rs'),
  rule('DB', '调拨单', 'crates/workflows/src/stock_ops.rs'),
  rule('BS', '报损/其他出库单', 'crates/workflows/src/stock_ops.rs'),
  rule('CG', '采购单', 'crates/workflows/src/purchase.rs'),
  rule('RK', '采购入库单', 'crates/workflows/src/purchase.rs'),
  rule('TH', '采购退货单', 'crates/workflows/src/purchase.rs'),
  rule('FK', '供应商付款单', 'crates/workflows/src/purchase.rs'),
  rule('JF', '结算付款单', 'crates/workflows/src/funds.rs'),
  rule('JS', '提成结算单', 'crates/workflows/src/settlement.rs'),
  rule('JZ', '配送费结算单', 'crates/workflows/src/settlement.rs'),
  rule('FP', '发票', 'crates/workflows/src/invoice.rs'),
  rule('AR', '归档批次', 'crates/workflows/src/archive_center.rs'),
  rule('FF', '定向发券批次', 'crates/workflows/src/marketing.rs'),
  rule('EX', '导出任务', 'crates/workflows/src/reports.rs'),
  rule('IM', '期初导入批次', 'crates/workflows/src/opening_import.rs'),
]

/** 页面展示的前缀集合（去重排序，供单测与代码常量表对照）。 */
export function documentNumberPrefixes(
  rules: readonly DocumentNumberRule[] = DOCUMENT_NUMBER_RULES,
): string[] {
  return [...new Set(rules.map((item) => item.prefix))].sort()
}
