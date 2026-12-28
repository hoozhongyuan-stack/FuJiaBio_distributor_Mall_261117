import { describe, expect, it } from 'vitest'

import { syncElementRgbTokens, toRgbTriplet } from './element-rgb'

describe('Element Plus rgb token 推导', () => {
  it('解析 6 位 / 3 位十六进制与 rgb()', () => {
    expect(toRgbTriplet('#2463EB')).toBe('36, 99, 235')
    expect(toRgbTriplet(' #fff ')).toBe('255, 255, 255')
    expect(toRgbTriplet('rgb(26, 41, 64)')).toBe('26, 41, 64')
    expect(toRgbTriplet('not-a-color')).toBeNull()
  })

  it('从 root 上的 --color-* token 推导 --el-color-*-rgb（不硬编码）', () => {
    const root = document.createElement('div')
    root.style.setProperty('--color-brand-500', '#2463EB')
    root.style.setProperty('--color-pc-success-500', '#008662')
    root.style.setProperty('--color-pc-warning-500', '#AD5C06')
    root.style.setProperty('--color-pc-danger-500', '#C0324A')
    root.style.setProperty('--color-pc-neutral-500', '#67738C')
    document.body.appendChild(root)

    syncElementRgbTokens(root)

    expect(root.style.getPropertyValue('--el-color-primary-rgb')).toBe('36, 99, 235')
    expect(root.style.getPropertyValue('--el-color-success-rgb')).toBe('0, 134, 98')
    expect(root.style.getPropertyValue('--el-color-warning-rgb')).toBe('173, 92, 6')
    expect(root.style.getPropertyValue('--el-color-danger-rgb')).toBe('192, 50, 74')
    expect(root.style.getPropertyValue('--el-color-error-rgb')).toBe('192, 50, 74')
    expect(root.style.getPropertyValue('--el-color-info-rgb')).toBe('103, 115, 140')
    root.remove()
  })
})
