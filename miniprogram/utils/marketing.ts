/**
 * 营销展示纯逻辑（M5-02）：首页布局/微页面组件 → 可渲染视图。
 *
 * 服务端已做 sanitize（config 白名单 + 纯文本 + 公开文件过滤）；客户端再做一次
 * 防御性清洗（去 HTML 标签、仅允许 http(s) 外链），保证小程序只用纯文本节点渲染。
 *
 * V2-B-06：`product_grid.ref_ids` 由页面经 `GET /products?ids=` 批量解析为商品卡
 * （`/pages/{slug}` 仍只返回装修配置，不含价格/库存字段）。
 */

import type { ProductSummary } from './api'
import { mapWithConcurrency, productSummaryPriceText, resolvePublicFileImage } from './catalog'

export interface MarketingSlot {
  id: number
  title: string
  image_file_id: number | null
  link_type: string
  link_ref: string
  sort_no: number
  status: string
}

export interface HomeLayout {
  banners: MarketingSlot[]
  nav_items: MarketingSlot[]
  popup_ads: MarketingSlot[]
  notices?: MarketingSlot[]
  pages: Array<{ slug: string; title: string }>
}

export interface PublishedComponent {
  component_type: string
  sort_no: number
  title: string
  config: Record<string, unknown>
  ref_ids: number[]
}

export interface PublishedPage {
  page_id: number
  slug: string
  title: string
  version_id: number
  version_no: number
  published_at: string | null
  components: PublishedComponent[]
}

export type MarketingLink =
  | { kind: 'none'; target: ''; path: ''; url: null }
  | { kind: 'page'; target: string; path: string; url: null }
  | { kind: 'url'; target: string; path: ''; url: string }
  | { kind: 'product' | 'category' | 'coupon'; target: string; path: ''; url: null }

export interface SlotView {
  id: number
  title: string
  image_file_id: number | null
  link: MarketingLink
  image_path?: string
}

export interface HomeView {
  banners: SlotView[]
  navItems: SlotView[]
  popupAds: SlotView[]
  notices: SlotView[]
  pages: Array<{ slug: string; title: string }>
}

export interface ProductGridCard {
  product_id: number
  name: string
  spec_text: string
  unit_name: string
  price_text: string
  /** 当前客户是否可见价格；不可见时加购按钮置灰（审核通过后可用）。 */
  price_visible: boolean
  /** `/products` 返回的公开封面 file_id 字符串（无图为 null）；页面换链后写入 `cover_path`。 */
  cover_url: string | null
  cover_path: string
  sku_unit_id: number | null
  min_order_qty: number
  can_add_to_cart: boolean
}

export interface RenderBlock {
  key: string
  component_type: string
  sort_no: number
  title: string
  text: string
  image_file_ids: number[]
  columns: number | null
  link: MarketingLink
  image_paths?: string[]
  /** `product_grid` 引用的商品 id（正整数、去重保序、最多 100）；其余组件为空数组。 */
  product_ids: number[]
  /** `product_grid` 解析后的商品卡（不存在/下架项已省略，不占位）；其余组件为空数组。 */
  products: ProductGridCard[]
}

/** 客户端防御性纯文本清洗：去 HTML 标签与控制字符，截断最大字符数。 */
export function plainText(value: unknown, maxChars = 2000): string {
  if (typeof value !== 'string') return ''
  let out = ''
  let inTag = false
  for (const ch of value) {
    if (ch === '<') {
      inTag = true
      continue
    }
    if (ch === '>') {
      if (inTag) inTag = false
      continue
    }
    if (inTag) continue
    if (ch === '\n' || ch === '\t') {
      out += ch
    } else if (ch >= ' ' && ch !== '\u007f') {
      out += ch
    }
    if (out.length >= maxChars) break
  }
  return out.slice(0, maxChars)
}

/** 解析运营位/组件链接：外链仅允许 http(s)，页面链接转小程序微页面路径。 */
export function resolveMarketingLink(linkType: string, linkRef: string): MarketingLink {
  const ref = typeof linkRef === 'string' ? linkRef.trim() : ''
  switch (linkType) {
    case 'page':
      if (ref === '') return { kind: 'none', target: '', path: '', url: null }
      return {
        kind: 'page',
        target: ref,
        path: `/pages/marketing/page/index?slug=${encodeURIComponent(ref)}`,
        url: null,
      }
    case 'url': {
      const lower = ref.toLowerCase()
      if (!lower.startsWith('http://') && !lower.startsWith('https://')) {
        return { kind: 'none', target: '', path: '', url: null }
      }
      return { kind: 'url', target: ref, path: '', url: ref }
    }
    case 'product':
    case 'category':
    case 'coupon':
      if (ref === '') return { kind: 'none', target: '', path: '', url: null }
      return { kind: linkType, target: ref, path: '', url: null }
    default:
      return { kind: 'none', target: '', path: '', url: null }
  }
}

function slotView(slot: MarketingSlot): SlotView {
  return {
    id: slot.id,
    title: plainText(slot.title, 100),
    image_file_id: typeof slot.image_file_id === 'number' ? slot.image_file_id : null,
    link: resolveMarketingLink(slot.link_type, slot.link_ref),
  }
}

/** 首页布局 → 视图（停用/未生效项由服务端过滤；客户端仍按 status 兜底）。 */
export function buildHomeView(layout: HomeLayout): HomeView {
  const active = (items: MarketingSlot[] | undefined): SlotView[] =>
    (items ?? []).filter((item) => item.status === 'enabled').map(slotView)
  return {
    banners: active(layout.banners),
    navItems: active(layout.nav_items),
    popupAds: active(layout.popup_ads),
    notices: active(layout.notices),
    pages: (layout.pages ?? []).filter(
      (page) => typeof page.slug === 'string' && page.slug !== '' && typeof page.title === 'string',
    ),
  }
}

function positiveInt(value: unknown): number | null {
  return typeof value === 'number' && Number.isInteger(value) && value > 0 ? value : null
}

const PRODUCT_GRID_IDS_MAX = 100
const PRODUCT_GRID_IMAGE_CONCURRENCY = 6
/** 已登录但无看价权限（待审核/驳回/停用）的价格位文案；未登录 E4 才使用「登录查看」。 */
export const PRODUCT_GRID_PRICE_HIDDEN_TEXT = '审核通过后查看'

/** `product_grid.ref_ids` 防御性整理：正整数、去重保序、上限 100（与 `/products?ids=` 契约一致）。 */
function normalizeProductIds(value: unknown): number[] {
  if (!Array.isArray(value)) return []
  const ids: number[] = []
  for (const entry of value) {
    const id = positiveInt(entry)
    if (id === null || ids.includes(id)) continue
    ids.push(id)
    if (ids.length >= PRODUCT_GRID_IDS_MAX) break
  }
  return ids
}

/**
 * 手机窄屏列数兜底：仅显式 1 列保留，其余（2 列、3–6 列、越界/缺失）统一按 2 列渲染。
 * 3–6 列在手机宽度下单卡可用宽度不足，会导致价格折行/挤压与封面极端裁切（设计评审阻断）。
 */
function normalizeGridColumns(value: unknown): number {
  return positiveInt(value) === 1 ? 1 : 2
}

/** 已发布微页面组件 → 纯文本渲染块（按 sort_no 升序；仅接受闭集组件类型）。 */
export function buildRenderBlocks(components: PublishedComponent[]): RenderBlock[] {
  const blocks: RenderBlock[] = []
  const sorted = [...(components ?? [])].sort((a, b) => a.sort_no - b.sort_no)
  for (const component of sorted) {
    const config = component.config && typeof component.config === 'object' ? component.config : {}
    const title = plainText(component.title, 100)
    const imageIds: number[] = []
    const pushImage = (value: unknown) => {
      const id = positiveInt(value)
      if (id !== null && !imageIds.includes(id)) imageIds.push(id)
    }
    pushImage(config.file_id)
    pushImage(config.image_file_id)
    let link = resolveMarketingLink('none', '')
    switch (component.component_type) {
      case 'notice':
      case 'rich_text':
        blocks.push({
          key: `${component.component_type}-${component.sort_no}`,
          component_type: component.component_type,
          sort_no: component.sort_no,
          title,
          text: plainText(config.text, 2000),
          image_file_ids: [],
          columns: null,
          link,
          product_ids: [],
          products: [],
        })
        break
      case 'image':
        for (const id of component.ref_ids ?? []) pushImage(id)
        blocks.push({
          key: `image-${component.sort_no}`,
          component_type: 'image',
          sort_no: component.sort_no,
          title,
          text: plainText(config.alt, 100),
          image_file_ids: imageIds,
          columns: null,
          link,
          product_ids: [],
          products: [],
        })
        break
      case 'banner':
        link = resolveMarketingLink(
          typeof config.link_type === 'string' ? config.link_type : 'none',
          typeof config.link_ref === 'string' ? config.link_ref : '',
        )
        blocks.push({
          key: `banner-${component.sort_no}`,
          component_type: 'banner',
          sort_no: component.sort_no,
          title,
          text: '',
          image_file_ids: imageIds,
          columns: null,
          link,
          product_ids: [],
          products: [],
        })
        break
      case 'product_grid': {
        blocks.push({
          key: `product_grid-${component.sort_no}`,
          component_type: 'product_grid',
          sort_no: component.sort_no,
          title,
          text: '',
          image_file_ids: [],
          columns: normalizeGridColumns(config.columns),
          link,
          product_ids: normalizeProductIds(component.ref_ids),
          products: [],
        })
        break
      }
      case 'category_grid':
      case 'coupon_grid': {
        const columns = positiveInt(config.columns)
        blocks.push({
          key: `${component.component_type}-${component.sort_no}`,
          component_type: component.component_type,
          sort_no: component.sort_no,
          title,
          text: '',
          image_file_ids: [],
          columns: columns !== null && columns <= 6 ? columns : null,
          link,
          product_ids: [],
          products: [],
        })
        break
      }
      default:
        break
    }
  }
  return blocks
}

/** 批量把公开文件 id 换成本地临时路径（失败降级为空串，不阻断渲染）。 */
export async function hydrateImages<T extends { image_file_id: number | null }>(
  items: T[],
  loader: (fileId: number) => Promise<string>,
): Promise<Array<T & { image_path: string }>> {
  return Promise.all(
    items.map(async (item) => {
      let imagePath = ''
      if (item.image_file_id !== null) {
        try {
          imagePath = await loader(item.image_file_id)
        } catch {
          imagePath = ''
        }
      }
      return { ...item, image_path: imagePath }
    }),
  )
}

/** 批量加载渲染块内的所有图片（按块顺序合并本地路径）。 */
export async function hydrateBlockImages(
  blocks: RenderBlock[],
  loader: (fileId: number) => Promise<string>,
): Promise<RenderBlock[]> {
  return Promise.all(
    blocks.map(async (block) => {
      const paths: string[] = []
      for (const fileId of block.image_file_ids) {
        try {
          paths.push(await loader(fileId))
        } catch {
          // 单张失败不阻断整页渲染
        }
      }
      return { ...block, image_paths: paths }
    }),
  )
}

function toProductGridCard(item: ProductSummary): ProductGridCard {
  const skuUnitId = positiveInt(item.sku_unit_id)
  const minOrderQty = positiveInt(item.min_order_qty)
  const priceRange = item.price_range_cent
  const priceVisible = priceRange !== undefined && priceRange !== null
  return {
    product_id: item.product_id,
    name: item.name,
    spec_text: item.spec_text === undefined || item.spec_text === null ? '' : item.spec_text,
    unit_name: item.unit_name === undefined || item.unit_name === null ? '' : item.unit_name,
    price_text: priceVisible ? productSummaryPriceText(item) : PRODUCT_GRID_PRICE_HIDDEN_TEXT,
    price_visible: priceVisible,
    cover_url: item.cover_url === undefined ? null : item.cover_url,
    cover_path: '',
    sku_unit_id: skuUnitId,
    min_order_qty: minOrderQty === null ? 1 : minOrderQty,
    can_add_to_cart: item.can_add_to_cart === true && skuUnitId !== null,
  }
}

/**
 * V2-B-06：把微页面 `product_grid.ref_ids` 经 `GET /products?ids=` 批量解析为商品卡。
 *
 * - 跨块合并去重后按 100 个一批请求；结果按块内 `ref_ids` 顺序回填；
 * - 不存在/下架商品后端已省略，前端按 id 映射时再次兜底省略，不占位；
 * - `ref_ids` 为空或全部缺失时该块 `products=[]`，由页面渲染既有占位体系。
 */
export async function resolveProductGrids(
  blocks: RenderBlock[],
  fetcher: (ids: number[]) => Promise<ProductSummary[]>,
): Promise<RenderBlock[]> {
  const gridBlocks = blocks.filter((block) => block.component_type === 'product_grid')
  if (gridBlocks.length === 0) return blocks
  const allIds: number[] = []
  for (const block of gridBlocks) {
    for (const id of block.product_ids) {
      if (!allIds.includes(id)) allIds.push(id)
    }
  }
  if (allIds.length === 0) return blocks
  const byId = new Map<number, ProductSummary>()
  for (let offset = 0; offset < allIds.length; offset += PRODUCT_GRID_IDS_MAX) {
    const chunk = allIds.slice(offset, offset + PRODUCT_GRID_IDS_MAX)
    const items = await fetcher(chunk)
    for (const item of items ?? []) {
      if (positiveInt(item.product_id) !== null) byId.set(item.product_id, item)
    }
  }
  return blocks.map((block) => {
    if (block.component_type !== 'product_grid') return block
    const products: ProductGridCard[] = []
    for (const id of block.product_ids) {
      const summary = byId.get(id)
      if (summary === undefined) continue
      products.push(toProductGridCard(summary))
    }
    return { ...block, products }
  })
}

/** 换链 `product_grid` 商品卡封面（公开 file_id → 本地路径，并发 ≤6；失败走无图占位）。 */
export async function hydrateProductGridImages(
  blocks: RenderBlock[],
  loader: (fileId: number) => Promise<string>,
  authenticated = true,
): Promise<RenderBlock[]> {
  return Promise.all(
    blocks.map(async (block) => {
      if (block.component_type !== 'product_grid' || block.products.length === 0) return block
      const products = await mapWithConcurrency(
        block.products,
        PRODUCT_GRID_IMAGE_CONCURRENCY,
        async (product) => ({
          ...product,
          cover_path: await resolvePublicFileImage(product.cover_url, loader, authenticated),
        }),
      )
      return { ...block, products }
    }),
  )
}
