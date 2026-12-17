import { describe, expect, it } from 'vitest'

import { formatCent } from './money'

describe('formatCent', () => {
  it('按分格式化并补齐两位小数', () => {
    expect(formatCent(325)).toBe('3.25')
    expect(formatCent(5)).toBe('0.05')
    expect(formatCent(0)).toBe('0.00')
  })

  it('整数元加千分位', () => {
    expect(formatCent(780000)).toBe('7,800.00')
    expect(formatCent(123456789)).toBe('1,234,567.89')
  })

  it('支持负数（红冲、退款场景）', () => {
    expect(formatCent(-9600)).toBe('-96.00')
  })

  it('兼容后端以字符串返回的分值', () => {
    expect(formatCent('780000')).toBe('7,800.00')
  })

  it('非法输入直接抛错，不静默产出 NaN', () => {
    expect(() => formatCent('abc')).toThrowError(/非法的金额分值/)
  })
})
