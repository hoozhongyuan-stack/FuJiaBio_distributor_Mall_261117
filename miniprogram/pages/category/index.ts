/**
 * 分类页（MP-P02 / W-02）：一级分类横条 + 二级侧栏 + 排序/每箱瓶数筛选 + 商品列表 + 底部购物车条。
 *
 * 口径：
 * - 只用现有端点：`GET /categories`、`GET /products`、`GET /products/{id}`（仅每箱瓶数筛选时按需取换算率）、
 *   `GET /cart`；
 * - 销量排序与「已售 N 箱」后端无字段（设计稿疑点 #13），按后端真实能力隐藏「已售」、销量排序给出未开放提示；
 * - 每箱瓶数筛选依赖逐商品详情（ProductSummary 无换算率字段），筛选开启时按当前加载商品取详情换算率并登记；
 * - 价格排序为前端对已加载列表排序（`GET /products` 无排序参数），排序/瓶数筛选下不做分页累积。
 */

import {
  Category,
  downloadPublicImage,
  fetchCart,
  fetchCategories,
  fetchProductDetail,
  fetchProducts,
  ProductSummary,
} from '../../utils/api'
import {
  buildCategoryTree,
  categoryQueryIds,
  CategorySort,
  mapWithConcurrency,
  productPackSize,
  productSummaryPriceText,
  resolvePublicFileImage,
  sortProductSummaries,
} from '../../utils/catalog'
import { summarizeCart } from '../../utils/cart'
import { DatasetEvent, InputEvent } from '../../utils/events'
import { fenTextOrDash } from '../../utils/money'
import { getReduceMotion } from '../../utils/reduceMotion'
import { describeError } from '../../utils/request'
import { hasToken } from '../../utils/session'
import { skeletonGateFor, SkeletonHostPage } from '../../utils/skeleton'
import { setCartBadge, syncTabBar } from '../../utils/tabbar'

const PAGE_SIZE = 10
/** 排序/瓶数筛选/父级合并查询需要一次取更多行（上限 50）。 */
const WIDE_PAGE_SIZE = 50

type TempCategoryIcon = 'category' | 'bottle' | 'cup'

interface CategoryTab {
  id: number
  name: string
  icon_url: string
  icon_path: string
  /** 后端未下发类目图时的临时线性图标路径（A 批素材，按名称关键词兜底，正常/选中两态）。 */
  icon_normal: string
  icon_active: string
}

/** 一级类目临时图标：全部/未知用网格，酒类用 bottle，饮品用 cup。 */
function categoryFallbackIcon(name: string): TempCategoryIcon {
  if (/(酒|啤|白|红|洋|威士忌|伏特加|朗姆|金酒|清酒|梅酒|黄酒)/.test(name)) return 'bottle'
  if (/(饮|水|茶|果|奶|咖啡|可乐|汽水|汁)/.test(name)) return 'cup'
  return 'category'
}

function tempCategoryIconPaths(name: string): { icon_normal: string; icon_active: string } {
  const key = categoryFallbackIcon(name)
  return {
    icon_normal: `/assets/category/cat-${key}-normal@3x.png`,
    icon_active: `/assets/category/cat-${key}-active@3x.png`,
  }
}

interface SideItem {
  id: number
  name: string
}

interface ProductRowView {
  product_id: number
  name: string
  cover_url: string
  spec_text: string
  price_text: string
  can_add_to_cart: boolean
}

type CategoryData = {
  loading: boolean
  loaded: boolean
  timedOut: boolean
  skeletonState: string
  skeletonSlow: boolean
  reduceMotion: boolean
  errorMessage: string
  requestId: string
  categories: Category[]
  parentTabs: CategoryTab[]
  sideItems: SideItem[]
  selectedParentId: number
  selectedChildId: number
  keywordInput: string
  keyword: string
  sortMode: CategorySort
  sortPriceActive: boolean
  packFilter: number
  packSheetVisible: boolean
  packOptions: Array<{ value: number; label: string }>
  items: ProductRowView[]
  page: number
  total: number
  finished: boolean
  loadingMore: boolean
  listLoading: boolean
  /** 列表区是否因筛选无结果（E2）。 */
  emptyFiltered: boolean
  packNotice: string
  packSizes: Record<string, number | null>
  packFailed: Record<string, boolean>
  cartBarMode: 'guest' | 'member' | 'pending' | 'hidden'
  cartCount: number
  cartAmountText: string
  cartCanCheckout: boolean
  reqSeq: number
  rawSummaries: ProductSummary[]
}

const initialData: CategoryData = {
  loading: true,
  loaded: false,
  timedOut: false,
  skeletonState: 'loading',
  skeletonSlow: false,
  reduceMotion: false,
  errorMessage: '',
  requestId: '',
  categories: [],
  parentTabs: [],
  sideItems: [],
  selectedParentId: 0,
  selectedChildId: 0,
  keywordInput: '',
  keyword: '',
  sortMode: 'default',
  sortPriceActive: false,
  packFilter: 0,
  packSheetVisible: false,
  packOptions: [
    { value: 0, label: '不限' },
    { value: 12, label: '12 瓶' },
    { value: 15, label: '15 瓶' },
    { value: 24, label: '24 瓶' },
  ],
  items: [],
  page: 1,
  total: 0,
  finished: true,
  loadingMore: false,
  listLoading: false,
  emptyFiltered: false,
  packNotice: '',
  packSizes: {},
  packFailed: {},
  cartBarMode: 'guest',
  cartCount: 0,
  cartAmountText: '—',
  cartCanCheckout: false,
  reqSeq: 0,
  rawSummaries: [],
}

function toProductRow(item: ProductSummary, coverPath: string): ProductRowView {
  const unitName = item.unit_name === undefined || item.unit_name === null ? '' : item.unit_name
  const specParts: string[] = []
  if (item.min_order_qty !== undefined && item.min_order_qty !== null && item.min_order_qty > 0) {
    specParts.push(`${item.min_order_qty} ${unitName === '' ? '件' : unitName}起订`)
  }
  return {
    product_id: item.product_id,
    name: item.name,
    cover_url: coverPath,
    spec_text: specParts.join(' · '),
    price_text: productSummaryPriceText(item),
    can_add_to_cart:
      item.can_add_to_cart === true &&
      item.sku_unit_id !== undefined &&
      item.sku_unit_id !== null &&
      item.sku_unit_id > 0,
  }
}

Page({
  data: initialData as CategoryData,

  onLoad() {
    void this.loadAll()
  },

  onShow() {
    this.setData({ reduceMotion: getReduceMotion() })
    syncTabBar(this, 1)
    void this.loadCartSummary()
  },

  async onPullDownRefresh() {
    await this.loadProducts(true)
    await this.loadCartSummary()
    wx.stopPullDownRefresh()
  },

  onReachBottom() {
    void this.loadMore()
  },

  async loadAll() {
    const gate = skeletonGateFor(
      this as unknown as SkeletonHostPage,
      () => {
        this.setData({ loading: false, timedOut: true })
      },
      () => {
        this.setData({ loading: false, loaded: true })
      },
    )
    const showSkeleton = !this.data.loaded
    if (showSkeleton) gate.start()
    this.setData({ loading: true, timedOut: false, skeletonSlow: false, errorMessage: '', requestId: '' })
    try {
      const categories = await fetchCategories()
      if (showSkeleton && gate.isTimedOut()) return
      await this.applyCategories(categories)
      if (showSkeleton && gate.isTimedOut()) return
      await this.loadProducts(true, showSkeleton ? gate : undefined)
      if (!showSkeleton) this.setData({ loading: false, loaded: true })
    } catch (error) {
      if (showSkeleton && gate.isTimedOut()) return
      const view = describeError(error)
      this.setData({ errorMessage: view.message, requestId: view.request_id })
      if (showSkeleton) {
        gate.finish()
      } else {
        this.setData({ loading: false, loaded: true })
      }
    }
  },

  async applyCategories(categories: Category[]) {
    const tree = buildCategoryTree(categories)
    const authenticated = hasToken()
    const parents = await mapWithConcurrency(tree.parents, 6, async (item) => ({
      id: item.id,
      name: item.name,
      icon_url: item.icon_url ?? '',
      // 分类 icon_url 是公开 file_id 字符串：已登录经 GET /files/{id} 取图（并发 ≤6）；游客/失败/非数字回退临时线性图标（按类目名关键词兜底）
      icon_path: await resolvePublicFileImage(item.icon_url, downloadPublicImage, authenticated),
      ...tempCategoryIconPaths(item.name),
    }))
    const parentTabs: CategoryTab[] = [
      { id: 0, name: '全部商品', icon_url: '', icon_path: '', ...tempCategoryIconPaths('全部商品') },
      ...parents,
    ]
    this.setData({ categories, parentTabs })
    this.refreshSideItems()
  },

  refreshSideItems() {
    const tree = buildCategoryTree(this.data.categories)
    const parentId = this.data.selectedParentId
    let children: Category[] = []
    if (parentId === 0) {
      children = tree.all.filter((item) => item.parent_id !== null)
    } else {
      children = tree.childrenByParent[String(parentId)] ?? []
    }
    const sideItems: SideItem[] = [{ id: 0, name: '全部' }].concat(
      children.map((item) => ({ id: item.id, name: item.name })),
    )
    this.setData({ sideItems })
  },

  /** 当前筛选对应的分类 id 集合（空数组表示不按分类过滤）。 */
  queryCategoryIds(): number[] {
    const tree = buildCategoryTree(this.data.categories)
    return categoryQueryIds(tree, this.data.selectedParentId, this.data.selectedChildId)
  },

  onParentTap(event: DatasetEvent<{ id: number }>) {
    const id = Number(event.currentTarget.dataset.id)
    if (id === this.data.selectedParentId) return
    this.setData({ selectedParentId: id, selectedChildId: 0 }, () => {
      this.refreshSideItems()
    })
    void this.loadProducts(true)
  },

  onChildTap(event: DatasetEvent<{ id: number }>) {
    const id = Number(event.currentTarget.dataset.id)
    if (id === this.data.selectedChildId) return
    this.setData({ selectedChildId: id })
    void this.loadProducts(true)
  },

  onKeywordInput(event: InputEvent) {
    this.setData({ keywordInput: event.detail.value })
  },

  onSearch() {
    this.setData({ keyword: this.data.keywordInput.trim() })
    void this.loadProducts(true)
  },

  onClearFilters() {
    this.setData(
      {
        keywordInput: '',
        keyword: '',
        sortMode: 'default',
        sortPriceActive: false,
        packFilter: 0,
        selectedParentId: 0,
        selectedChildId: 0,
      },
      () => {
        this.refreshSideItems()
      },
    )
    void this.loadProducts(true)
  },

  onSortTap(event: DatasetEvent<{ key: string }>) {
    const key = event.currentTarget.dataset.key
    if (key === 'sales') {
      // 设计稿疑点 #13：后端 ProductSummary 无销量字段，按后端真实能力不提供排序。
      wx.showToast({ title: '销量排序暂未开放', icon: 'none' })
      return
    }
    if (key === 'pack') {
      this.setData({ packSheetVisible: true })
      return
    }
    if (key === 'price') {
      const next: CategorySort = this.data.sortMode === 'price_asc' ? 'price_desc' : 'price_asc'
      this.setData({ sortMode: next, sortPriceActive: true })
      void this.loadProducts(true)
      return
    }
    this.setData({ sortMode: 'default', sortPriceActive: false })
    void this.loadProducts(true)
  },

  onPackSelect(event: DatasetEvent<{ value: number }>) {
    const value = Number(event.currentTarget.dataset.value)
    this.setData({ packFilter: value, packSheetVisible: false, packNotice: value === 0 ? '' : this.data.packNotice })
    void this.loadProducts(true)
  },

  closePackSheet() {
    this.setData({ packSheetVisible: false })
  },

  noop() {
    // 阻止弹层内容区冒泡
  },

  async loadProducts(reset: boolean, gate?: ReturnType<typeof skeletonGateFor>) {
    if (!reset && (this.data.loading || this.data.finished)) return
    if (!reset) this.setData({ loadingMore: true })
    const seq = this.data.reqSeq + 1
    this.setData({ reqSeq: seq })
    const wide = this.data.sortMode !== 'default' || this.data.packFilter !== 0 || this.data.keyword !== ''
    const ids = this.queryCategoryIds()
    const page = reset ? 1 : this.data.page + 1
    this.setData({
      listLoading: reset,
      errorMessage: reset ? '' : this.data.errorMessage,
      requestId: reset ? '' : this.data.requestId,
    })
    try {
      let summaries: ProductSummary[] = []
      let total = 0
      if (ids.length > 1) {
        const pages = await Promise.all(
          ids.map((id) =>
            fetchProducts({
              category_id: id,
              keyword: this.data.keyword,
              page: 1,
              page_size: WIDE_PAGE_SIZE,
            }),
          ),
        )
        const seen = new Set<number>()
        for (const response of pages) {
          for (const item of response.items) {
            if (seen.has(item.product_id)) continue
            seen.add(item.product_id)
            summaries.push(item)
          }
        }
        total = summaries.length
      } else if (wide) {
        const response = await fetchProducts({
          category_id: ids.length === 1 ? ids[0] : undefined,
          keyword: this.data.keyword,
          page: 1,
          page_size: WIDE_PAGE_SIZE,
        })
        summaries = response.items
        total = response.page.total
      } else {
        const response = await fetchProducts({
          category_id: ids.length === 1 ? ids[0] : undefined,
          keyword: this.data.keyword,
          page,
          page_size: PAGE_SIZE,
        })
        summaries = response.items
        total = response.page.total
      }
      if (seq !== this.data.reqSeq) return
      if (gate !== undefined && gate.isTimedOut()) return
      const previous = reset || wide ? [] : this.data.rawSummaries
      const merged = previous.concat(summaries)
      this.setData({ rawSummaries: merged })
      let sorted = sortProductSummaries(merged, this.data.sortMode)
      sorted = await this.applyPackLookup(sorted)
      if (seq !== this.data.reqSeq) return
      if (gate !== undefined && gate.isTimedOut()) return
      const filtered = sorted.filter((item) => this.matchesPack(item))
      const authenticated = hasToken()
      const rows: ProductRowView[] = await mapWithConcurrency(filtered, 6, async (item) =>
        toProductRow(
          item,
          await resolvePublicFileImage(item.cover_url, downloadPublicImage, authenticated),
        ),
      )
      if (seq !== this.data.reqSeq) return
      const hasFilter = this.hasActiveFilter()
      this.setData({
        items: rows,
        page,
        total,
        finished: wide || merged.length >= total || summaries.length === 0,
        loadingMore: false,
        listLoading: false,
        emptyFiltered: rows.length === 0 && hasFilter,
        packNotice: this.data.packFilter === 0 ? '' : this.data.packNotice,
      })
      if (gate !== undefined) {
        gate.finish()
      }
    } catch (error) {
      if (seq !== this.data.reqSeq) return
      if (gate !== undefined && gate.isTimedOut()) return
      const view = describeError(error)
      this.setData({
        loadingMore: false,
        listLoading: false,
        errorMessage: view.message,
        requestId: view.request_id,
      })
      if (gate !== undefined) {
        gate.finish()
      }
    }
  },

  async loadMore() {
    if (this.data.loading || this.data.loadingMore || this.data.finished) return
    if (this.data.sortMode !== 'default' || this.data.packFilter !== 0 || this.data.keyword !== '') return
    if (this.queryCategoryIds().length > 1) return
    await this.loadProducts(false)
  },

  hasActiveFilter(): boolean {
    return (
      this.data.keyword !== '' ||
      this.data.packFilter !== 0 ||
      this.data.sortMode !== 'default' ||
      this.data.selectedParentId !== 0 ||
      this.data.selectedChildId !== 0
    )
  },

  /** 每箱瓶数筛选：按需逐商品拉详情取换算率（`GET /products/{id}`），并发上限 6；失败 fail-open。 */
  async applyPackLookup(items: ProductSummary[]): Promise<ProductSummary[]> {
    if (this.data.packFilter === 0) return items
    const cache: Record<string, number | null> = { ...this.data.packSizes }
    const failedMap: Record<string, boolean> = { ...this.data.packFailed }
    // 未拿到换算率的（含上次失败）都重试；当前失败项由 matchesPack fail-open 保留显示
    const missing = items.filter((item) => cache[String(item.product_id)] === undefined)
    if (missing.length > 0) {
      const results = await mapWithConcurrency(missing, 6, async (item) => {
        try {
          const detail = await fetchProductDetail(item.product_id)
          return { id: item.product_id, size: productPackSize(detail), failed: false }
        } catch {
          return { id: item.product_id, size: null, failed: true }
        }
      })
      let anyFailed = false
      for (const result of results) {
        const key = String(result.id)
        if (result.failed) {
          failedMap[key] = true
          anyFailed = true
        } else {
          delete failedMap[key]
          cache[key] = result.size
        }
      }
      this.setData({
        packSizes: cache,
        packFailed: failedMap,
        packNotice: anyFailed ? '部分商品规格暂未取到，已保留显示（未参与瓶数筛选）' : '',
      })
    }
    return items
  },

  matchesPack(item: ProductSummary): boolean {
    if (this.data.packFilter === 0) return true
    const key = String(item.product_id)
    // 详情拉取失败或尚未取到：fail-open 保留该商品，不因弱网/限流无提示消失
    if (this.data.packFailed[key] === true) return true
    const size = this.data.packSizes[key]
    if (size === undefined) return true
    return size === this.data.packFilter
  },

  async loadCartSummary() {
    if (!hasToken()) {
      this.setData({ cartBarMode: 'guest', cartCount: 0, cartAmountText: '—', cartCanCheckout: false })
      return
    }
    try {
      const cart = await fetchCart()
      const summary = summarizeCart(cart)
      const count = cart.items.reduce((sum, item) => sum + item.qty, 0)
      setCartBadge(count)
      this.setData({
        cartBarMode: cart.price_visible ? 'member' : 'pending',
        cartCount: count,
        cartAmountText: fenTextOrDash(cart.goods_amount_cent),
        cartCanCheckout: summary.can_checkout,
      })
    } catch {
      // 非客户身份或拉取失败时不阻断分类浏览，底部条退化为登录入口。
      this.setData({ cartBarMode: 'guest', cartCount: 0, cartAmountText: '—', cartCanCheckout: false })
    }
  },

  onProductTap(event: DatasetEvent<{ id: number }>) {
    const id = Number(event.currentTarget.dataset.id)
    if (id <= 0) return
    wx.navigateTo({ url: `/pages/product/detail/index?productId=${id}` })
  },

  onQuickPick(event: DatasetEvent<{ id: number }>) {
    const id = Number(event.currentTarget.dataset.id)
    if (id <= 0) return
    wx.navigateTo({ url: `/pages/product/detail/index?productId=${id}&openSku=1` })
  },

  onCartBarAction() {
    if (this.data.cartBarMode === 'guest') {
      wx.switchTab({ url: '/pages/index/index' })
      return
    }
    if (this.data.cartBarMode === 'pending') {
      wx.navigateTo({ url: '/pages/register/index' })
      return
    }
    if (this.data.cartBarMode === 'member') {
      if (this.data.cartCount > 0 && this.data.cartCanCheckout) {
        wx.navigateTo({ url: '/pages/checkout/index' })
        return
      }
      wx.switchTab({ url: '/pages/cart/index' })
    }
  },

  goCart() {
    wx.switchTab({ url: '/pages/cart/index' })
  },

  retry() {
    this.setData({ loaded: false })
    void this.loadAll()
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },
})
