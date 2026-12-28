/**
 * 金额展示工具。
 *
 * 后端一律返回 `bigint` 分（`*_cent`），前端不得引入浮点运算；
 * 这里只做「分 → 元」的字符串格式化，用于展示。
 */

/** 把分格式化为带千分位的元，例如 780000 → "7,800.00"。 */
export function formatCent(cent: number | string): string {
  const value = typeof cent === 'string' ? Number(cent) : cent
  if (!Number.isFinite(value)) {
    throw new Error(`非法的金额分值：${String(cent)}`)
  }

  const sign = value < 0 ? '-' : ''
  const abs = Math.abs(Math.trunc(value))
  const yuan = Math.floor(abs / 100)
  const fen = abs % 100
  const grouped = yuan.toString().replace(/\B(?=(\d{3})+(?!\d))/g, ',')

  return `${sign}${grouped}.${fen.toString().padStart(2, '0')}`
}

/**
 * 与 [`formatCent`] 同义：契约与设计文档里把「分 → 元」写作 `fenToYuan`，
 * 两端保持同名，避免前后端对同一口径出现两种叫法。
 */
export const fenToYuan = formatCent

/**
 * 表单输入「元」→ 整数分（只做字符串拆分，不走浮点乘法）。
 * 非法输入直接抛错，由表单校验拦住，不静默按 0 处理。
 */
export function yuanToFen(text: string): number {
  const trimmed = text.trim()
  if (!/^\d+(\.\d{0,2})?$/.test(trimmed)) {
    throw new Error(`非法的金额输入：${text}`)
  }
  const [yuan, fraction = ''] = trimmed.split('.')
  return Number(yuan) * 100 + Number(fraction.padEnd(2, '0') || '0')
}
