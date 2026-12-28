/**
 * 单据编号规则静态常量表（S5 只读页唯一数据源）。
 *
 * 口径来源：`migrations/0001_init.sql` 的 `document_sequence` /
 * `next_document_no(prefix, business_date, min_width DEFAULT 4)`（C23），
 * 以及 `crates/workflows/src/*.rs` 中各单据实际取号前缀。
 * 本表只读展示，规则变更需改代码与迁移；页面不提供保存入口。
 * 按设计评审口径不直出代码路径，因此不保留 `source` 字段。
 */

export const DOCUMENT_NUMBER_DEFAULT_DIGITS = 4
export const DOCUMENT_NUMBER_TIMING = '单据创建同事务'
export const DOCUMENT_NUMBER_READONLY_NOTICE = '本页只读，规则变更需改代码与迁移'
export const DOCUMENT_NUMBER_RECYCLE_NOTE = '取号失败不回收复用'
export const DOCUMENT_NUMBER_EXAMPLE_DATE = '20261215'

export interface DocumentNumberRule {
  /** 两位大写前缀（库层 CHECK `^[A-Z]{2}$`）。 */
  prefix: string
  /** 前缀中文说明（便于业务识别两位字母含义）。 */
  prefixMeaning: string
  /** 单据名称。 */
  document: string
  /** 示例单号（按 2026-12-15 第 1 笔生成）。 */
  example: string
  /** 流水位数（默认 4 位，超过 9999 自然扩位）。 */
  digits: number
  /** 取号时机。 */
  timing: string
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

function rule(prefix: string, prefixMeaning: string, document: string): DocumentNumberRule {
  return {
    prefix,
    prefixMeaning,
    document,
    example: documentNumberExample(prefix),
    digits: DOCUMENT_NUMBER_DEFAULT_DIGITS,
    timing: DOCUMENT_NUMBER_TIMING,
  }
}

/**
 * 全部单据编号规则（按后端 `next_document_no` 实际取号前缀维护，页面不直出代码路径）。
 * `RT` 为退货/拒收/少货三类入库单共用前缀，分列展示便于业务核对。
 */
export const DOCUMENT_NUMBER_RULES: DocumentNumberRule[] = [
  rule('XS', '销售', '销售订单'),
  rule('ZF', '支付', '支付单'),
  rule('AS', '售后', '售后单'),
  rule('SH', '送货', '送货单'),
  rule('CK', '出库', '出库单'),
  rule('PS', '配送', '配送任务单'),
  rule('QX', '取消', '取消单'),
  rule('RT', '退货入库', '退货入库单（取消随单）'),
  rule('RT', '退货入库', '拒收退回单'),
  rule('RT', '退货入库', '少货退货入库单'),
  rule('TK', '退款', '退款单'),
  rule('PD', '盘点', '盘点单'),
  rule('DB', '调拨', '调拨单'),
  rule('BS', '报损', '报损/其他出库单'),
  rule('CG', '采购', '采购单'),
  rule('RK', '入库', '采购入库单'),
  rule('TH', '退货', '采购退货单'),
  rule('FK', '付款', '供应商付款单'),
  rule('JF', '结算付款', '结算付款单'),
  rule('JS', '提成结算', '提成结算单'),
  rule('JZ', '配送费结算', '配送费结算单'),
  rule('FP', '发票', '发票'),
  rule('AR', '归档', '归档批次'),
  rule('FF', '发券', '定向发券批次'),
  rule('EX', '导出', '导出任务'),
  rule('IM', '期初导入', '期初导入批次'),
]

/** 页面展示的前缀集合（去重排序，供单测与代码常量表对照）。 */
export function documentNumberPrefixes(
  rules: readonly DocumentNumberRule[] = DOCUMENT_NUMBER_RULES,
): string[] {
  return [...new Set(rules.map((item) => item.prefix))].sort()
}
