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
