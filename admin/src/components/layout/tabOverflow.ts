/**
 * 模块页签栏溢出收纳的纯计算：按页签实测宽度与「更多」按钮真实宽度，算出可完整展示的页签数。
 *
 * 口径：页签宽度取内容+内边距（不含外边距）；相邻页签间距 24px（最后一项无右间距），
 * 「更多」按钮与末签间距 8px；全部放得下时不做收纳。
 */

export const TAB_GAP_PX = 24
export const MORE_GAP_PX = 8
export const DEFAULT_MORE_WIDTH_PX = 88

export function computeVisibleTabCount(
  tabWidths: number[],
  availableWidth: number,
  moreWidth: number = DEFAULT_MORE_WIDTH_PX,
): number {
  const count = tabWidths.length
  if (count === 0) return 0
  if (!Number.isFinite(availableWidth) || availableWidth <= 0) return count
  const widthSum = (limit: number): number =>
    tabWidths.slice(0, limit).reduce((sum, width) => sum + width, 0)
  const totalAll = widthSum(count) + TAB_GAP_PX * Math.max(0, count - 1)
  if (totalAll <= availableWidth) return count

  const budget = availableWidth - Math.max(0, moreWidth) - MORE_GAP_PX
  if (budget <= 0) return 1
  for (let visible = count - 1; visible >= 1; visible -= 1) {
    const cost = widthSum(visible) + TAB_GAP_PX * (visible - 1)
    if (cost <= budget) return visible
  }
  return 1
}

/** 触发器固定中性文案：始终保留「更多 +N」，不被当前页名替代。 */
export function moreTriggerText(overflowCount: number): string {
  return `更多 +${overflowCount}`
}
