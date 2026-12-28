/**
 * 金额工具：后端一律整数分（`*_cent`），前端禁止浮点参与金额运算（AGENTS.md R8）。
 *
 * `fenToYuan` 与 admin 的 `formatCent` 同口径：两位小数、千分位、负数带 `-`，
 * 除法只用于「取整元 + 取余分」，不产生浮点误差。
 */

/** 把分格式化为带千分位的元，例如 780000 → "7,800.00"。 */
export function fenToYuan(cent: number | string): string {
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
 * 把用户输入的「元」解析成整数分，例如 "12.3" → 1230、"1,200" → 120000。
 *
 * 只做字符串拆分，不用浮点乘法（`12.3 * 100` 会得到 1229.999...）；
 * 超过两位小数、含非数字字符、空串一律抛错，由页面提示用户重新输入。
 */
export function yuanToFen(text: string): number {
  const raw = text.trim().replace(/,/g, '')
  if (raw === '') {
    throw new Error('金额不能为空')
  }

  const negative = raw.startsWith('-')
  const body = negative ? raw.slice(1) : raw
  const parts = body.split('.')
  if (parts.length > 2) {
    throw new Error(`非法金额：${text}`)
  }

  const intPart = parts[0] ?? ''
  const fracPart = parts.length === 2 ? (parts[1] ?? '') : ''
  if (intPart === '' && fracPart === '') {
    throw new Error(`非法金额：${text}`)
  }
  if (!/^\d*$/.test(intPart) || !/^\d*$/.test(fracPart)) {
    throw new Error(`非法金额：${text}`)
  }
  if (fracPart.length > 2) {
    throw new Error('金额最多两位小数')
  }

  // 拼成纯数字字符串再解析，避免任何浮点运算。
  const digits = `${intPart === '' ? '0' : intPart}${fracPart.padEnd(2, '0')}`
  if (digits.length > 15) {
    throw new Error('金额超出可解析范围')
  }
  const value = Number(digits)
  if (!Number.isSafeInteger(value)) {
    throw new Error('金额超出可解析范围')
  }
  return negative ? -value : value
}

/** 展示用：分 → 元；空值（如价格不可见）显示为 `—`，不冒充 0。 */
export function fenTextOrDash(cent: number | string | null | undefined): string {
  if (cent === null || cent === undefined) return '—'
  return fenToYuan(cent)
}
