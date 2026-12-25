/**
 * 商品管理 / 商品分类页的纯逻辑（筛选展示、表单校验、old → new 变更清单）。
 *
 * 金额一律经 `utils/money.ts`（分 ↔ 元），不在这里手写浮点除法。
 */

import type {
  AdminCategory,
  AdminProduct,
  AdminProductUnit,
  LevelPriceInput,
  ProductSkuInput,
  ProductStatus,
  ProductUpdatePayload,
} from '@/api/products'
import type { ChangeItem } from '@/utils/changes'
import { truncateText } from '@/utils/changes'
import { humanizeReason } from '@/utils/errors'
import { formatCent, yuanToFen } from '@/utils/money'

export const MAX_BATCH_STATUS_ITEMS = 200

export const PRODUCT_STATUS_LABELS: Record<ProductStatus, string> = {
  draft: '草稿',
  on: '已上架',
  off: '已下架',
}

export function productStatusLabel(status: string): string {
  return PRODUCT_STATUS_LABELS[status as ProductStatus] ?? status
}

export function productStatusTagType(status: string): 'success' | 'info' | 'warning' {
  if (status === 'on') return 'success'
  if (status === 'draft') return 'warning'
  return 'info'
}

/** 分 → 表单输入元字符串（去掉千分位逗号，避免 yuanToFen 拒绝）。 */
export function centToInput(cent: number | null | undefined): string {
  if (cent === null || cent === undefined) return ''
  return formatCent(cent).replace(/,/g, '')
}

export interface CategoryNode extends AdminCategory {
  children: CategoryNode[]
}

/** 按 `parent_id` 组装两级树；排序取 `sort_no` 再 `id`。 */
export function buildCategoryTree(items: AdminCategory[]): CategoryNode[] {
  const nodes = new Map<number, CategoryNode>()
  for (const item of items) nodes.set(item.category_id, { ...item, children: [] })
  const roots: CategoryNode[] = []
  for (const node of nodes.values()) {
    if (node.parent_id !== null && nodes.has(node.parent_id)) {
      nodes.get(node.parent_id)!.children.push(node)
    } else {
      roots.push(node)
    }
  }
  const sortNodes = (list: CategoryNode[]): void => {
    list.sort((a, b) => a.sort_no - b.sort_no || a.category_id - b.category_id)
    for (const node of list) sortNodes(node.children)
  }
  sortNodes(roots)
  return roots
}

/** 商品分类下拉选项：一级在前，二级以「父 / 子」展示。 */
export function categoryOptions(items: AdminCategory[]): { id: number; label: string }[] {
  const tree = buildCategoryTree(items)
  const options: { id: number; label: string }[] = []
  for (const root of tree) {
    options.push({ id: root.category_id, label: root.name })
    for (const child of root.children) {
      options.push({ id: child.category_id, label: `${root.name} / ${child.name}` })
    }
  }
  return options
}

export function categoryLabel(categories: AdminCategory[], categoryId: number | null): string {
  if (categoryId === null) return '—'
  return categoryOptions(categories).find((item) => item.id === categoryId)?.label ?? `#${categoryId}`
}

/** 商品价格摘要（取所有单位基础价的最小~最大；金额走 money.ts）。 */
export function productPriceSummary(product: AdminProduct): string {
  const prices = product.skus
    .flatMap((sku) => sku.units.map((unit) => unit.base_price_cent))
    .filter((price) => Number.isFinite(price) && price > 0)
  if (prices.length === 0) return '—'
  const min = Math.min(...prices)
  const max = Math.max(...prices)
  if (min === max) return `${formatCent(min)} 元`
  return `${formatCent(min)} ~ ${formatCent(max)} 元`
}

export function skuUnitSummary(product: AdminProduct): string {
  const skuCount = product.skus.length
  const unitCount = product.skus.reduce((sum, sku) => sum + sku.units.length, 0)
  return `${skuCount} 规格 / ${unitCount} 单位`
}

export interface CategoryForm {
  name: string
  parentId: number | null
  iconKey: string
  sortNo: string
  hidden: boolean
}

export interface CategoryFormErrors {
  name?: string
  sort_no?: string
}

export function validateCategoryForm(form: CategoryForm): CategoryFormErrors {
  const errors: CategoryFormErrors = {}
  if (!form.name.trim()) errors.name = '分类名称不能为空'
  if (!/^-?\d+$/.test(form.sortNo.trim())) errors.sort_no = '排序号必须为整数'
  return errors
}

export function categoryPayload(form: CategoryForm): {
  name: string
  parent_id: number | null
  icon_key: string | null
  sort_no: number
  hidden: boolean
} {
  return {
    name: form.name.trim(),
    parent_id: form.parentId,
    icon_key: form.iconKey.trim() || null,
    sort_no: Number(form.sortNo.trim()),
    hidden: form.hidden,
  }
}

export function categoryChanges(
  before: AdminCategory | null,
  form: CategoryForm,
): ChangeItem[] {
  const next = {
    name: form.name.trim(),
    parent: form.parentId === null ? '一级分类' : `#${form.parentId}`,
    icon: form.iconKey.trim() || '—',
    sort: form.sortNo.trim(),
    hidden: form.hidden ? '隐藏' : '显示',
  }
  if (!before) {
    return [
      { label: '分类名称', oldValue: '—', newValue: next.name },
      { label: '层级', oldValue: '—', newValue: next.parent },
      { label: '图标键', oldValue: '—', newValue: next.icon },
      { label: '排序号', oldValue: '—', newValue: next.sort },
      { label: '展示状态', oldValue: '—', newValue: next.hidden },
    ]
  }
  const old = {
    name: before.name,
    parent: before.parent_id === null ? '一级分类' : `#${before.parent_id}`,
    icon: before.icon_key ?? '—',
    sort: String(before.sort_no),
    hidden: before.hidden ? '隐藏' : '显示',
  }
  const changes: ChangeItem[] = []
  const push = (label: string, oldValue: string, newValue: string): void => {
    if (oldValue !== newValue) changes.push({ label, oldValue, newValue })
  }
  push('分类名称', old.name, next.name)
  push('层级', old.parent, next.parent)
  push('图标键', old.icon, next.icon)
  push('排序号', old.sort, next.sort)
  push('展示状态', old.hidden, next.hidden)
  return changes
}

// ---------------------------------------------------------------- 商品编辑草稿

export interface LevelPriceDraft {
  level_id: number
  level_name: string
  amountYuan: string
  coupon_allowed: boolean
}

export interface UnitDraft {
  sku_unit_id?: number
  unit_name: string
  factor_to_base: string
  priceYuan: string
  min_order_qty: string
  sellable: boolean
  level_prices: LevelPriceDraft[]
}

export interface SkuDraft {
  sku_id?: number
  code: string
  spec_text: string
  base_unit: string
  weightKg: string
  units: UnitDraft[]
}

export interface ProductDraft {
  code: string
  name: string
  category_id: number | null
  status: ProductStatus
  detail_html: string
  image_keys_text: string
  skus: SkuDraft[]
}

export interface LevelOption {
  level_id: number
  name: string
}

function levelOptionsOf(
  unit: AdminProductUnit,
  levels: LevelOption[],
): LevelPriceDraft[] {
  const source: { level_id: number; level_name: string; amount_cent: number | null; coupon_allowed: boolean }[] =
    levels.length > 0
      ? levels.map((level) => {
          const existing = unit.level_prices.find((price) => price.level_id === level.level_id)
          return {
            level_id: level.level_id,
            level_name: level.name,
            amount_cent: existing ? existing.amount_cent : null,
            coupon_allowed: existing ? existing.coupon_allowed : true,
          }
        })
      : unit.level_prices.map((price) => ({
          level_id: price.level_id,
          level_name: `等级 #${price.level_id}`,
          amount_cent: price.amount_cent,
          coupon_allowed: price.coupon_allowed,
        }))
  return source.map((level) => ({
    level_id: level.level_id,
    level_name: level.level_name,
    amountYuan: centToInput(level.amount_cent),
    coupon_allowed: level.coupon_allowed,
  }))
}

export function productToDraft(product: AdminProduct, levels: LevelOption[]): ProductDraft {
  return {
    code: product.code,
    name: product.name,
    category_id: product.category_id,
    status: product.status,
    detail_html: product.detail_html,
    image_keys_text: product.image_keys.join('\n'),
    skus: product.skus.map((sku) => ({
      sku_id: sku.sku_id,
      code: sku.code,
      spec_text: sku.spec_text,
      base_unit: sku.base_unit,
      weightKg: sku.weight_kg_milli === null ? '' : String(sku.weight_kg_milli / 1000),
      units: sku.units.map((unit) => ({
        sku_unit_id: unit.sku_unit_id,
        unit_name: unit.unit_name,
        factor_to_base: String(unit.factor_to_base),
        priceYuan: centToInput(unit.base_price_cent),
        min_order_qty: String(unit.min_order_qty),
        sellable: unit.sellable,
        level_prices: levelOptionsOf(unit, levels),
      })),
    })),
  }
}

export function parseImageKeys(text: string): string[] {
  return text
    .split(/[\n,，]/)
    .map((item) => item.trim())
    .filter((item) => item.length > 0)
}

export interface DraftValidationResult {
  errors: Record<string, string>
  payload?: ProductUpdatePayload
}

/** 校验商品编辑草稿并组装 PUT 载荷（金额经 yuanToFen）。 */
export function buildProductUpdatePayload(draft: ProductDraft): DraftValidationResult {
  const errors: Record<string, string> = {}
  const name = draft.name.trim()
  if (!name) errors.name = '商品名称不能为空'
  if (draft.category_id === null || !Number.isInteger(draft.category_id) || draft.category_id <= 0) {
    errors.category_id = '请选择商品分类'
  }
  if (draft.skus.length === 0) errors.skus = '至少保留一个规格'
  const skus: ProductSkuInput[] = []
  draft.skus.forEach((sku, skuIndex) => {
    const baseUnit = sku.base_unit.trim()
    if (!baseUnit) errors[`skus.${skuIndex}.base_unit`] = '基础单位不能为空'
    if (sku.units.length === 0) errors[`skus.${skuIndex}.units`] = '每个规格至少保留一个销售单位'
    let weight: number | null = null
    if (sku.weightKg.trim()) {
      const parsed = Number(sku.weightKg.trim())
      if (!Number.isFinite(parsed) || parsed < 0) {
        errors[`skus.${skuIndex}.weight_kg`] = '估重必须为非负数字'
      } else {
        weight = parsed
      }
    }
    const units = sku.units.map((unit, unitIndex) => {
      const prefix = `skus.${skuIndex}.units.${unitIndex}`
      if (!unit.unit_name.trim()) errors[`${prefix}.unit_name`] = '单位名称不能为空'
      const factor = Number(unit.factor_to_base.trim())
      if (!Number.isInteger(factor) || factor < 1) {
        errors[`${prefix}.factor_to_base`] = '换算倍数必须为正整数'
      }
      let priceCent = 0
      try {
        priceCent = yuanToFen(unit.priceYuan)
        if (priceCent <= 0) throw new Error('must be positive')
      } catch {
        errors[`${prefix}.base_price_cent`] = '基础价必须大于 0，最多两位小数'
      }
      const minQty = Number(unit.min_order_qty.trim())
      if (!Number.isInteger(minQty) || minQty < 1) {
        errors[`${prefix}.min_order_qty`] = '起订量必须为正整数'
      }
      const levelPrices: LevelPriceInput[] = unit.level_prices.flatMap(
        (level, levelIndex): LevelPriceInput[] => {
        const levelPrefix = `${prefix}.level_prices.${levelIndex}`
        if (!level.amountYuan.trim()) {
          return [
            {
              level_id: level.level_id,
              amount_cent: null,
              coupon_allowed: level.coupon_allowed,
            },
          ]
        }
        try {
          const amount = yuanToFen(level.amountYuan)
          if (amount <= 0) throw new Error('must be positive')
          return [
            {
              level_id: level.level_id,
              amount_cent: amount,
              coupon_allowed: level.coupon_allowed,
            },
          ]
        } catch {
          errors[`${levelPrefix}.amount_cent`] = '等级价必须大于 0，最多两位小数（留空按等级折扣）'
          return []
        }
        },
      )
      return {
        ...(unit.sku_unit_id !== undefined ? { sku_unit_id: unit.sku_unit_id } : {}),
        unit_name: unit.unit_name.trim(),
        factor_to_base: factor,
        base_price_cent: priceCent,
        min_order_qty: minQty,
        sellable: unit.sellable,
        level_prices: levelPrices,
      }
    })
    skus.push({
      ...(sku.sku_id !== undefined ? { sku_id: sku.sku_id } : {}),
      ...(sku.code.trim() ? { code: sku.code.trim() } : {}),
      spec_text: sku.spec_text.trim(),
      base_unit: baseUnit,
      weight_kg: weight,
      units,
    })
  })
  if (Object.keys(errors).length > 0) return { errors }
  const payload: ProductUpdatePayload = {
    name,
    category_id: draft.category_id as number,
    status: draft.status,
    detail_html: draft.detail_html,
    image_keys: parseImageKeys(draft.image_keys_text),
    skus,
  }
  if (draft.code.trim()) payload.code = draft.code.trim()
  return { errors, payload }
}

function skuStructureSignatureFromDraft(draft: ProductDraft): string {
  const built = buildProductUpdatePayload(draft)
  if (!built.payload) return ''
  return JSON.stringify(
    (built.payload.skus ?? []).map((sku) => ({
      sku_id: sku.sku_id ?? null,
      code: sku.code ?? '',
      spec_text: sku.spec_text ?? '',
      base_unit: sku.base_unit,
      weight_kg: sku.weight_kg ?? null,
      units: sku.units.map((unit) => ({
        sku_unit_id: unit.sku_unit_id ?? null,
        unit_name: unit.unit_name,
        factor_to_base: unit.factor_to_base,
        min_order_qty: unit.min_order_qty ?? 1,
        sellable: unit.sellable ?? true,
        level_prices: (unit.level_prices ?? []).map((price) => ({
          level_id: price.level_id,
          coupon_allowed: price.coupon_allowed ?? true,
        })),
      })),
    })),
  )
}

/**
 * 商品编辑 old → new 变更清单（基本字段 + 规格/单位/等级价摘要）。
 * `beforeDraft` 与 `draft` 用同一套 level 列表生成，避免等级价默认空值造成假差异。
 */
function parseYuanSafe(text: string): number | null {
  if (!text.trim()) return null
  try {
    return yuanToFen(text)
  } catch {
    return null
  }
}

/** 规格/单位/等级价发生实际变化时，逐项给出 old → new（价格走 formatCent）。 */
function unitValueChanges(beforeDraft: ProductDraft, draft: ProductDraft): ChangeItem[] {
  const changes: ChangeItem[] = []
  draft.skus.forEach((sku, skuIndex) => {
    const beforeSku =
      (sku.sku_id !== undefined
        ? beforeDraft.skus.find((item) => item.sku_id === sku.sku_id)
        : undefined) ?? beforeDraft.skus[skuIndex]
    if (!beforeSku) return
    const skuLabel = sku.spec_text.trim() || sku.code.trim() || `规格 ${skuIndex + 1}`
    sku.units.forEach((unit, unitIndex) => {
      const beforeUnit =
        (unit.sku_unit_id !== undefined
          ? beforeSku.units.find((item) => item.sku_unit_id === unit.sku_unit_id)
          : undefined) ?? beforeSku.units[unitIndex]
      if (!beforeUnit) return
      const unitLabel = unit.unit_name.trim() || `单位 ${unitIndex + 1}`
      const oldPrice = parseYuanSafe(beforeUnit.priceYuan)
      const newPrice = parseYuanSafe(unit.priceYuan)
      if (oldPrice !== null && newPrice !== null && oldPrice !== newPrice) {
        changes.push({
          label: `基础价（${skuLabel} / ${unitLabel}）`,
          oldValue: `${formatCent(oldPrice)} 元`,
          newValue: `${formatCent(newPrice)} 元`,
        })
      }
      for (const level of unit.level_prices) {
        const beforeLevel = beforeUnit.level_prices.find((item) => item.level_id === level.level_id)
        if (!beforeLevel) continue
        const oldAmount = parseYuanSafe(beforeLevel.amountYuan)
        const newAmount = parseYuanSafe(level.amountYuan)
        if (oldAmount === newAmount) continue
        changes.push({
          label: `等级价（${level.level_name} · ${unitLabel}）`,
          oldValue: oldAmount === null ? '按等级折扣' : `${formatCent(oldAmount)} 元`,
          newValue: newAmount === null ? '按等级折扣' : `${formatCent(newAmount)} 元`,
        })
      }
    })
  })
  return changes
}

/**
 * 商品编辑 old → new 变更清单（基本字段 + 规格/单位/等级价逐项差异）。
 * `beforeDraft` 与 `draft` 用同一套 level 列表生成，避免等级价默认空值造成假差异。
 */
export function productChanges(
  before: AdminProduct,
  beforeDraft: ProductDraft,
  draft: ProductDraft,
  categories: AdminCategory[],
): ChangeItem[] {
  const changes: ChangeItem[] = []
  const push = (label: string, oldValue: string, newValue: string): void => {
    if (oldValue !== newValue) changes.push({ label, oldValue, newValue })
  }
  push('商品名称', before.name, draft.name.trim())
  push('商品编号', before.code, draft.code.trim() || before.code)
  // 分类只在真正改挂时列出变更；旧值优先按分类树展示，避免「膨化 → 零食 / 膨化」假差异
  if (draft.category_id !== before.category_id) {
    const oldCategory =
      categoryOptions(categories).find((item) => item.id === before.category_id)?.label ??
      before.category_name
    push('商品分类', oldCategory, categoryLabel(categories, draft.category_id))
  }
  push('状态', productStatusLabel(before.status), productStatusLabel(draft.status))
  push(
    '主图键',
    before.image_keys.join(', ') || '—',
    parseImageKeys(draft.image_keys_text).join(', ') || '—',
  )
  // 比较用原始值，截断只用于展示：避免差异落在 80 字之后被漏报（载荷仍会提交该变更）
  if (before.detail_html !== draft.detail_html) {
    changes.push({
      label: '商品详情',
      oldValue: truncateText(before.detail_html) || '—',
      newValue: truncateText(draft.detail_html) || '—',
    })
  }
  changes.push(...unitValueChanges(beforeDraft, draft))
  if (skuStructureSignatureFromDraft(beforeDraft) !== skuStructureSignatureFromDraft(draft)) {
    const draftUnits = draft.skus.reduce((sum, sku) => sum + sku.units.length, 0)
    changes.push({
      label: '规格 / 单位 / 等级价结构',
      oldValue: `${before.skus.length} 规格 / ${before.skus.reduce((sum, sku) => sum + sku.units.length, 0)} 单位`,
      newValue: `${draft.skus.length} 规格 / ${draftUnits} 单位（已调整）`,
    })
  }
  return changes
}

/**
 * 编辑是否实际变更了价格（基础价或等级价），用于 403 时精确提示缺 `price.edit`。
 * 与后端「价格旁路收回」口径对齐：新增单位/等级价金额也算价格变更。
 */
export function draftPriceChanged(beforeDraft: ProductDraft, draft: ProductDraft): boolean {
  const beforeBuilt = buildProductUpdatePayload(beforeDraft)
  const afterBuilt = buildProductUpdatePayload(draft)
  if (!beforeBuilt.payload || !afterBuilt.payload) return false
  const signature = (skus: ProductSkuInput[] | undefined): string =>
    JSON.stringify(
      (skus ?? []).map((sku) => ({
        sku_id: sku.sku_id ?? null,
        units: sku.units.map((unit) => ({
          sku_unit_id: unit.sku_unit_id ?? null,
          base_price_cent: unit.base_price_cent,
          level_prices: (unit.level_prices ?? []).map((price) => ({
            level_id: price.level_id,
            amount_cent: price.amount_cent,
          })),
        })),
      })),
    )
  return signature(beforeBuilt.payload.skus) !== signature(afterBuilt.payload.skus)
}

/** 批量上下架单条失败原因中文化（不展示原始错误码）。 */
export function batchFailureText(code: string, reason: string): string {
  const humanized = humanizeReason(reason)
  if (code === 'NOT_FOUND') return humanized || '商品不存在或已被删除'
  if (code === 'VALIDATION_FAILED') return humanized || '状态值不合法'
  return humanized || '处理失败，请稍后重试'
}

/** 批量上下架确认清单（逐条 old → new）。 */
export function batchStatusChanges(
  products: AdminProduct[],
  nextStatus: ProductStatus,
): ChangeItem[] {
  return products.map((product) => ({
    label: `${product.code} ${product.name}`,
    oldValue: productStatusLabel(product.status),
    newValue: productStatusLabel(nextStatus),
  }))
}

export function batchSelectionError(count: number): string | null {
  if (count === 0) return '请先选择商品'
  if (count > MAX_BATCH_STATUS_ITEMS) {
    return `单次最多 ${MAX_BATCH_STATUS_ITEMS} 条，当前已选 ${count} 条`
  }
  return null
}

/** 批量结果摘要（整体 200 + 逐条部分成功）。 */
export function batchResultText(result: {
  total: number
  succeeded: unknown[]
  failed: unknown[]
}): string {
  return `共 ${result.total} 条：成功 ${result.succeeded.length} 条，失败 ${result.failed.length} 条`
}
