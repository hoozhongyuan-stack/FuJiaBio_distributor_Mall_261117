import { describe, expect, it } from 'vitest'

import {
  DOCUMENT_NUMBER_DEFAULT_DIGITS,
  DOCUMENT_NUMBER_READONLY_NOTICE,
  DOCUMENT_NUMBER_RECYCLE_NOTE,
  DOCUMENT_NUMBER_RULES,
  DOCUMENT_NUMBER_TIMING,
  documentNumberExample,
  documentNumberPrefixes,
} from './documentNumbers'

describe('单据编号规则常量表', () => {
  it('前缀集合与代码实际取号一致（24 个前缀）', () => {
    expect(documentNumberPrefixes()).toEqual([
      'AR',
      'AS',
      'BS',
      'CG',
      'CK',
      'DB',
      'EX',
      'FF',
      'FK',
      'FP',
      'IM',
      'JF',
      'JS',
      'JZ',
      'PD',
      'PS',
      'QX',
      'RK',
      'RT',
      'SH',
      'TH',
      'TK',
      'XS',
      'ZF',
    ])
    expect(DOCUMENT_NUMBER_RULES).toHaveLength(26)
  })

  it('每条规则：示例号与前缀一致、默认 4 位、创建同事务取号、含中文说明', () => {
    for (const rule of DOCUMENT_NUMBER_RULES) {
      expect(rule.prefix).toMatch(/^[A-Z]{2}$/)
      expect(rule.prefixMeaning.trim().length).toBeGreaterThan(0)
      expect(rule.digits).toBe(DOCUMENT_NUMBER_DEFAULT_DIGITS)
      expect(rule.timing).toBe(DOCUMENT_NUMBER_TIMING)
      expect(rule.example).toBe(documentNumberExample(rule.prefix))
      expect(rule.example).toMatch(/^[A-Z]{2}\d{12}$/)
      expect(rule.example.startsWith(rule.prefix)).toBe(true)
    }
  })

  it('示例号口径：XS202612150001；超过 9999 自然扩位', () => {
    expect(documentNumberExample('XS')).toBe('XS202612150001')
    expect(documentNumberExample('XS', '20261215', 10000)).toBe('XS2026121510000')
  })

  it('只读与回收口径声明齐备', () => {
    expect(DOCUMENT_NUMBER_READONLY_NOTICE).toBe('本页只读，规则变更需改代码与迁移')
    expect(DOCUMENT_NUMBER_RECYCLE_NOTE).toBe('取号失败不回收复用')
  })
})
