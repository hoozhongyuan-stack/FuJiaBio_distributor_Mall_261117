/**
 * 把设计 token（--color-*）推导为 Element Plus 需要的 `--el-color-*-rgb` 三元组。
 *
 * 约定：主题色只改 tokens.css 的 --color-*，这里不写死任何颜色值；
 * 运行时读取已解析的 token 计算 rgb，避免与 token 漂移。
 */

const RGB_TOKEN_MAP: ReadonlyArray<{ token: string; target: string }> = [
  { token: '--color-brand-500', target: '--el-color-primary-rgb' },
  { token: '--color-pc-success-500', target: '--el-color-success-rgb' },
  { token: '--color-pc-warning-500', target: '--el-color-warning-rgb' },
  { token: '--color-pc-danger-500', target: '--el-color-danger-rgb' },
  { token: '--color-pc-danger-500', target: '--el-color-error-rgb' },
  { token: '--color-pc-neutral-500', target: '--el-color-info-rgb' },
]

/** 将 #RGB / #RRGGBB / rgb()/rgba() 转成 Element 需要的 `r, g, b` 字符串；无法解析返回 null。 */
export function toRgbTriplet(value: string): string | null {
  const raw = value.trim()
  const shortHex = /^#([0-9a-f])([0-9a-f])([0-9a-f])$/i.exec(raw)
  if (shortHex) {
    const [r, g, b] = [shortHex[1], shortHex[2], shortHex[3]].map((part) =>
      parseInt(part + part, 16),
    )
    return `${r}, ${g}, ${b}`
  }
  const hex = /^#([0-9a-f]{6})$/i.exec(raw)
  if (hex) {
    const n = parseInt(hex[1], 16)
    return `${(n >> 16) & 255}, ${(n >> 8) & 255}, ${n & 255}`
  }
  const rgb = /^rgba?\(\s*(\d{1,3})[\s,]+(\d{1,3})[\s,]+(\d{1,3})/i.exec(raw)
  if (rgb) {
    return `${Number(rgb[1])}, ${Number(rgb[2])}, ${Number(rgb[3])}`
  }
  return null
}

/** 从 tokens.css 的 :root 变量推导并写入 Element Plus 的 rgb 三元组变量。 */
export function syncElementRgbTokens(root: HTMLElement = document.documentElement): void {
  const computed = getComputedStyle(root)
  for (const entry of RGB_TOKEN_MAP) {
    const raw = computed.getPropertyValue(entry.token).trim()
    const triplet = toRgbTriplet(raw)
    if (triplet !== null) {
      root.style.setProperty(entry.target, triplet)
    }
  }
}
