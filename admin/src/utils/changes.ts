/**
 * 二次确认「变更项 old → new」的统一数据结构与小工具。
 *
 * 所有写动作先在前端算出变更清单，弹窗逐项展示后才允许提交；
 * 文案只做展示，不在这里推断业务状态。
 */

export interface ChangeItem {
  label: string
  oldValue: string
  newValue: string
}

/** 长文本（如 HTML 正文）只在确认弹窗里展示摘要，避免撑爆弹窗。 */
export function truncateText(text: string, max = 80): string {
  const normalized = text.replace(/\s+/g, ' ').trim()
  if (normalized.length <= max) return normalized
  return `${normalized.slice(0, max)}…`
}

/**
 * 按标签表对比前后快照，返回发生变化的项（old → new）。
 * 只比较 `labels` 里出现的字段；展示格式化由 `display` 负责。
 */
export function collectFieldChanges<T extends object>(
  before: T,
  after: T,
  labels: Partial<Record<keyof T & string, string>>,
  display: (key: keyof T & string, value: unknown) => string,
): ChangeItem[] {
  const changes: ChangeItem[] = []
  for (const key of Object.keys(labels) as (keyof T & string)[]) {
    const oldValue = (before as Record<string, unknown>)[key]
    const newValue = (after as Record<string, unknown>)[key]
    if (oldValue === newValue) continue
    changes.push({
      label: labels[key] ?? key,
      oldValue: display(key, oldValue),
      newValue: display(key, newValue),
    })
  }
  return changes
}

/** 布尔值统一显示为「是 / 否」，空值显示「—」。 */
export function displayText(value: unknown): string {
  if (value === null || value === undefined || value === '') return '—'
  if (typeof value === 'boolean') return value ? '是' : '否'
  return String(value)
}
