import { describe, expect, it } from 'vitest'

import {
  TAB_GAP_PX,
  computeVisibleTabCount,
  moreTriggerText,
} from './tabOverflow'

describe('ModuleTabs 溢出收纳纯计算', () => {
  it('宽度不足时保留前 N 个并给出「更多 +M」', () => {
    // 4 个 100px 页签：总宽 400 + 3*24 = 472 > 320
    // 预算 320 - 88(更多) - 8(间距) = 224；2 个页签 200 + 24 = 224，刚好放下
    const visible = computeVisibleTabCount([100, 100, 100, 100], 320, 88)
    expect(visible).toBe(2)
    expect(moreTriggerText(4 - visible)).toBe('更多 +2')
  })

  it('全部放得下时不做收纳；末项不计 24px 右间距', () => {
    // 2 个 200px：200+24+200 = 424，恰好等于可用宽度（若末项误加 24 会误判溢出）
    expect(computeVisibleTabCount([200, 200], 424, 88)).toBe(2)
    expect(computeVisibleTabCount([200, 200], 424 + TAB_GAP_PX, 88)).toBe(2)
    // 无宽度信息（测试/首帧）时全部展示
    expect(computeVisibleTabCount([100, 100, 100], 0, 88)).toBe(3)
  })
})
