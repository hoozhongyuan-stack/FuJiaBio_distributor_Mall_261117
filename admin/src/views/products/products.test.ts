import { describe, expect, it } from 'vitest'

import type { AdminCategory, AdminProduct } from '@/api/products'
import { truncateText } from '@/utils/changes'
import {
  MAX_BATCH_STATUS_ITEMS,
  batchSelectionError,
  batchStatusChanges,
  buildCategoryTree,
  buildProductUpdatePayload,
  categoryChanges,
  categoryOptions,
  centToInput,
  productChanges,
  productPriceSummary,
  productToDraft,
  validateCategoryForm,
} from './products'
import type { CategoryForm } from './products'

function category(overrides: Partial<AdminCategory> = {}): AdminCategory {
  return {
    id: 1,
    category_id: 1,
    name: '饮料',
    parent_id: null,
    icon_key: null,
    icon_url: null,
    sort_no: 1,
    hidden: false,
    product_count: 2,
    ...overrides,
  }
}

function product(overrides: Partial<AdminProduct> = {}): AdminProduct {
  return {
    product_id: 11,
    code: 'P000011',
    name: '矿泉水',
    category_id: 2,
    category_name: '饮料 / 水',
    status: 'on',
    detail_html: '<p>详情</p>',
    image_keys: ['/api/v1/files/9'],
    skus: [
      {
        sku_id: 21,
        code: 'SKU-1',
        spec_text: '550ml',
        base_unit: '瓶',
        weight_kg_milli: 550,
        on_sale: true,
        units: [
          {
            sku_unit_id: 31,
            unit_name: '瓶',
            factor_to_base: 1,
            base_price_cent: 200,
            min_order_qty: 1,
            sellable: true,
            on_sale: true,
            level_prices: [{ level_id: 1, amount_cent: 180, coupon_allowed: true }],
          },
          {
            sku_unit_id: 32,
            unit_name: '箱',
            factor_to_base: 24,
            base_price_cent: 4800,
            min_order_qty: 1,
            sellable: true,
            on_sale: true,
            level_prices: [{ level_id: 1, amount_cent: null, coupon_allowed: false }],
          },
        ],
      },
    ],
    ...overrides,
  }
}

describe('商品管理纯逻辑', () => {
  it('分类树按 parent_id 组装两级并按 sort_no 排序', () => {
    const items = [
      category({ id: 2, category_id: 2, name: '水', parent_id: 1, sort_no: 2 }),
      category({ id: 1, category_id: 1, name: '饮料', parent_id: null, sort_no: 1 }),
      category({ id: 3, category_id: 3, name: '零食', parent_id: null, sort_no: 2 }),
      category({ id: 4, category_id: 4, name: '茶', parent_id: 1, sort_no: 1 }),
    ]
    const tree = buildCategoryTree(items)
    expect(tree.map((node) => node.name)).toEqual(['饮料', '零食'])
    expect(tree[0]!.children.map((node) => node.name)).toEqual(['茶', '水'])
    expect(categoryOptions(items).map((item) => item.label)).toEqual([
      '饮料',
      '饮料 / 茶',
      '饮料 / 水',
      '零食',
    ])
  })

  it('金额输入与价格摘要全部经 utils/money（不手写除法）', () => {
    expect(centToInput(123456)).toBe('1234.56')
    expect(centToInput(null)).toBe('')
    expect(productPriceSummary(product())).toBe('2.00 ~ 48.00 元')
  })

  it('批量上下架上限 200，逐条 old → new', () => {
    expect(batchSelectionError(0)).toBe('请先选择商品')
    expect(batchSelectionError(MAX_BATCH_STATUS_ITEMS)).toBeNull()
    expect(batchSelectionError(MAX_BATCH_STATUS_ITEMS + 1)).toContain('最多 200 条')
    const changes = batchStatusChanges([product(), product({ product_id: 12, code: 'P000012', name: '苏打水', status: 'off' })], 'on')
    expect(changes[0]).toEqual({ label: 'P000011 矿泉水', oldValue: '已上架', newValue: '已上架' })
    expect(changes[1]).toEqual({ label: 'P000012 苏打水', oldValue: '已下架', newValue: '已上架' })
  })

  it('商品编辑草稿校验与 PUT 载荷：元转分、等级价留空为 null', () => {
    const levels = [{ level_id: 1, name: '金牌' }]
    const draft = productToDraft(product(), levels)
    draft.name = '矿泉水（新）'
    draft.skus[0]!.units[0]!.priceYuan = '2.50'
    draft.skus[0]!.units[0]!.level_prices[0]!.amountYuan = ''
    const result = buildProductUpdatePayload(draft)
    expect(result.errors).toEqual({})
    expect(result.payload?.name).toBe('矿泉水（新）')
    expect(result.payload?.skus?.[0]?.units[0]?.base_price_cent).toBe(250)
    expect(result.payload?.skus?.[0]?.units[0]?.level_prices?.[0]?.amount_cent).toBeNull()
    expect(result.payload?.image_keys).toEqual(['/api/v1/files/9'])
  })

  it('商品编辑校验拦截空名称/非法金额/非法换算倍数', () => {
    const draft = productToDraft(product(), [])
    draft.name = '  '
    draft.skus[0]!.units[0]!.priceYuan = 'abc'
    draft.skus[0]!.units[0]!.factor_to_base = '0'
    const result = buildProductUpdatePayload(draft)
    expect(result.payload).toBeUndefined()
    expect(result.errors.name).toContain('名称')
    expect(result.errors['skus.0.units.0.base_price_cent']).toContain('基础价')
    expect(result.errors['skus.0.units.0.factor_to_base']).toContain('换算倍数')
  })

  it('商品编辑 old → new 清单只列出实际变化，等级价空值不产生假差异', () => {
    const levels = [{ level_id: 1, name: '金牌' }]
    const before = product()
    const beforeDraft = productToDraft(before, levels)
    const unchanged = productToDraft(before, levels)
    expect(
      productChanges(before, beforeDraft, unchanged, [
        category({ id: 1, category_id: 1, name: '饮料', parent_id: null }),
        category({ id: 2, category_id: 2, name: '水', parent_id: 1 }),
      ]),
    ).toEqual([])

    const changed = productToDraft(before, levels)
    changed.name = '矿泉水（新）'
    changed.status = 'off'
    const changes = productChanges(before, beforeDraft, changed, [
      category({ id: 1, category_id: 1, name: '饮料', parent_id: null }),
      category({ id: 2, category_id: 2, name: '水', parent_id: 1 }),
    ])
    expect(changes).toContainEqual({ label: '商品名称', oldValue: '矿泉水', newValue: '矿泉水（新）' })
    expect(changes).toContainEqual({ label: '状态', oldValue: '已上架', newValue: '已下架' })

    const priceChanged = productToDraft(before, levels)
    priceChanged.skus[0]!.units[0]!.priceYuan = '2.50'
    priceChanged.skus[0]!.units[0]!.level_prices[0]!.amountYuan = ''
    const priceChanges = productChanges(
      before,
      beforeDraft,
      priceChanged,
      [
        category({ id: 1, category_id: 1, name: '饮料', parent_id: null }),
        category({ id: 2, category_id: 2, name: '水', parent_id: 1 }),
      ],
    )
    expect(priceChanges).toContainEqual({
      label: '基础价（550ml / 瓶）',
      oldValue: '2.00 元',
      newValue: '2.50 元',
    })
    expect(priceChanges).toContainEqual({
      label: '等级价（金牌 · 瓶）',
      oldValue: '1.80 元',
      newValue: '按等级折扣',
    })
    expect(priceChanges.some((item) => item.label === '商品分类')).toBe(false)
    expect(priceChanges.some((item) => item.label.includes('结构'))).toBe(false)
  })

  it('长文本差异落在 80 字之后仍列入确认清单，且仅长文本变化可正常保存', () => {
    const prefix = '甲'.repeat(90)
    const oldHtml = `${prefix}旧尾`
    const newHtml = `${prefix}新尾`
    const before = product({ detail_html: oldHtml })
    const beforeDraft = productToDraft(before, [])
    const draft = productToDraft(before, [])
    draft.detail_html = newHtml

    const changes = productChanges(before, beforeDraft, draft, [])
    expect(changes).toEqual([
      {
        label: '商品详情',
        oldValue: truncateText(oldHtml),
        newValue: truncateText(newHtml),
      },
    ])
    const built = buildProductUpdatePayload(draft)
    expect(built.errors).toEqual({})
    expect(built.payload?.detail_html).toBe(newHtml)
  })

  it('分类表单校验与 old → new 清单', () => {
    const form: CategoryForm = {
      name: ' 水 ',
      parentId: 1,
      iconKey: ' /api/v1/files/3 ',
      sortNo: '2',
      hidden: false,
    }
    expect(validateCategoryForm(form)).toEqual({})
    expect(validateCategoryForm({ ...form, name: '', sortNo: 'x' })).toEqual({
      name: '分类名称不能为空',
      sort_no: '排序号必须为整数',
    })
    const before = category({ id: 2, category_id: 2, name: '水', parent_id: 1, sort_no: 1 })
    expect(categoryChanges(before, form)).toEqual([
      { label: '图标键', oldValue: '—', newValue: '/api/v1/files/3' },
      { label: '排序号', oldValue: '1', newValue: '2' },
    ])
  })
})
