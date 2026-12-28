/**
 * 常购清单（MP-P10 / V2-B-05）：接 `GET /customers/me/frequent-products`。
 *
 * 数据口径（契约）：客户本人近 365 天有效订单按 `sku_unit_id` 去重聚合，仅返回当前可售项；
 * `last_unit_price_cent=null`（已登录但无看价权限：待审核/驳回/停用）时价格位显示
 * 「审核通过后查看」（未登录 E4 的「登录查看」口径仅用于游客价格位），不冒充 0。
 * 分页：page/page_size（默认 10 条，后端上限 50），上拉加载更多；骨架/E1/E3/E4/E6/E7 齐备。
 */

import {
  addCartItem,
  downloadPublicImage,
  fetchCart,
  fetchFrequentProducts,
  FrequentProduct,
} from '../../utils/api'
import { mapWithConcurrency, resolvePublicFileImage } from '../../utils/catalog'
import { DatasetEvent } from '../../utils/events'
import { formatDateTime } from '../../utils/format'
import { fenToYuan } from '../../utils/money'
import { getReduceMotion } from '../../utils/reduceMotion'
import { describeError, isApiError } from '../../utils/request'
import { hasToken } from '../../utils/session'
import { skeletonGateFor, SkeletonHostPage } from '../../utils/skeleton'
import { setCartBadge } from '../../utils/tabbar'

const PAGE_SIZE = 10
/** 公开封面换链并发上限（与分类页一致）。 */
const IMAGE_CONCURRENCY = 6
/** 已登录但无看价权限时的价格位文案（states-spec E4 仅未登录使用「登录查看」，E5/审核态用审核口径）。 */
const PRICE_HIDDEN_TEXT = '审核通过后查看'

interface FrequentRowView {
  product_id: number
  sku_unit_id: number
  name: string
  spec_text: string
  unit_name: string
  cover_url: string
  price_text: string
  price_visible: boolean
  min_order_qty: number
  order_count: number
  total_qty: number
  last_ordered_text: string
  can_add_to_cart: boolean
}

function toRow(item: FrequentProduct, coverPath: string): FrequentRowView {
  const priceCent = item.last_unit_price_cent
  const priceVisible = priceCent !== null && priceCent !== undefined
  const minOrderQty = Number.isFinite(item.min_order_qty) && item.min_order_qty > 0 ? item.min_order_qty : 1
  return {
    product_id: item.product_id,
    sku_unit_id: item.sku_unit_id,
    name: item.name,
    spec_text: item.spec_text === undefined || item.spec_text === null ? '' : item.spec_text,
    unit_name: item.unit_name === undefined || item.unit_name === null ? '' : item.unit_name,
    cover_url: coverPath,
    price_text: priceVisible ? `¥${fenToYuan(priceCent)}` : PRICE_HIDDEN_TEXT,
    price_visible: priceVisible,
    min_order_qty: minOrderQty,
    order_count: item.order_count,
    total_qty: item.total_qty,
    last_ordered_text: formatDateTime(item.last_ordered_at).slice(0, 10),
    can_add_to_cart: Number.isInteger(item.sku_unit_id) && item.sku_unit_id > 0,
  }
}

function isOfflineError(error: unknown): boolean {
  return isApiError(error) && error.status === 0
}

Page({
  data: {
    guest: false,
    loading: true,
    loaded: false,
    forbidden: false,
    errorKind: '',
    errorMessage: '',
    requestId: '',
    items: [] as FrequentRowView[],
    page: 1,
    total: 0,
    finished: true,
    loadingMore: false,
    windowDays: 365,
    addingSkuUnitId: 0,
    cartCount: 0,
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
    reqSeq: 0,
  },

  onLoad() {
    void this.load()
  },

  onShow() {
    this.setData({ reduceMotion: getReduceMotion() })
    void this.loadCartSummary()
  },

  onPullDownRefresh() {
    void this.load().then(() => wx.stopPullDownRefresh())
  },

  onReachBottom() {
    void this.loadMore()
  },

  async load() {
    if (!hasToken()) {
      this.applyGuest()
      return
    }
    const showSkeleton = !this.data.loaded
    const gate = skeletonGateFor(
      this as unknown as SkeletonHostPage,
      () => {
        this.setData({ loading: false, timedOut: true })
      },
      () => {
        // 仅成功退场才置 loaded：失败/超时后保持 E6/E7，重试时重新进入骨架。
        if (this.data.errorMessage === '' && !this.data.timedOut && !this.data.forbidden) {
          this.setData({ loading: false, loaded: true })
        } else {
          this.setData({ loading: false })
        }
      },
    )
    if (showSkeleton) {
      gate.start()
    } else {
      gate.cancel()
      this.setData({ skeletonState: 'done' })
    }
    const seq = this.data.reqSeq + 1
    const patch: Record<string, unknown> = {
      reqSeq: seq,
      loading: true,
      guest: false,
      timedOut: false,
      skeletonSlow: false,
      forbidden: false,
      errorMessage: '',
      requestId: '',
      errorKind: '',
      // 刷新/重试取消残留的加载更多态
      loadingMore: false,
    }
    if (showSkeleton) {
      // 首屏/失败重试复位分页游标，避免沿用上一次的 page/total/finished
      patch.page = 1
      patch.total = 0
      patch.finished = true
    }
    this.setData(patch)
    try {
      const response = await fetchFrequentProducts({ page: 1, page_size: PAGE_SIZE })
      if (seq !== this.data.reqSeq) return
      if (showSkeleton && gate.isTimedOut()) return
      const authenticated = hasToken()
      const rows = await mapWithConcurrency(response.items ?? [], IMAGE_CONCURRENCY, async (item) =>
        toRow(item, await resolvePublicFileImage(item.cover_key, downloadPublicImage, authenticated)),
      )
      if (seq !== this.data.reqSeq) return
      if (showSkeleton && gate.isTimedOut()) return
      const total = response.page !== undefined && response.page !== null ? response.page.total : rows.length
      const windowDays =
        typeof response.window_days === 'number' && response.window_days > 0
          ? response.window_days
          : this.data.windowDays
      this.setData({
        items: rows,
        page: 1,
        total,
        finished: rows.length === 0 || rows.length >= total,
        loadingMore: false,
        windowDays,
        errorKind: '',
        errorMessage: '',
        requestId: '',
      })
      if (showSkeleton) {
        gate.finish()
      } else {
        this.setData({ loading: false, loaded: true })
      }
    } catch (error) {
      if (seq !== this.data.reqSeq) return
      if (showSkeleton && gate.isTimedOut()) return
      if (isApiError(error) && error.status === 403) {
        if (showSkeleton) gate.cancel()
        this.setData({
          forbidden: true,
          loading: false,
          loaded: false,
          items: [],
          page: 1,
          total: 0,
          finished: true,
          loadingMore: false,
          skeletonState: showSkeleton ? 'done' : this.data.skeletonState,
          errorKind: '',
          errorMessage: '',
          requestId: '',
        })
        return
      }
      const view = describeError(error)
      const errorKind = isOfflineError(error) ? 'offline' : 'failed'
      if (showSkeleton) {
        gate.cancel()
        this.setData({
          loading: false,
          loaded: false,
          page: 1,
          total: 0,
          finished: true,
          loadingMore: false,
          skeletonState: 'done',
          errorKind,
          errorMessage: view.message,
          requestId: view.request_id,
        })
      } else {
        // 已有列表时静默刷新失败：保留内容与既有分页游标 + 顶部提示条。
        this.setData({
          loading: false,
          loaded: true,
          loadingMore: false,
          errorKind,
          errorMessage: view.message,
          requestId: view.request_id,
        })
      }
    }
  },

  async loadMore() {
    if (!this.data.loaded || this.data.guest || this.data.forbidden) return
    if (this.data.loading || this.data.loadingMore || this.data.finished) return
    const nextPage = this.data.page + 1
    const seq = this.data.reqSeq + 1
    this.setData({ reqSeq: seq, loadingMore: true })
    try {
      const response = await fetchFrequentProducts({ page: nextPage, page_size: PAGE_SIZE })
      if (seq !== this.data.reqSeq) return
      const authenticated = hasToken()
      const rows = await mapWithConcurrency(response.items ?? [], IMAGE_CONCURRENCY, async (item) =>
        toRow(item, await resolvePublicFileImage(item.cover_key, downloadPublicImage, authenticated)),
      )
      if (seq !== this.data.reqSeq) return
      const seen = new Set(this.data.items.map((row) => row.sku_unit_id))
      const fresh = rows.filter((row) => !seen.has(row.sku_unit_id))
      const items = this.data.items.concat(fresh)
      const total = response.page !== undefined && response.page !== null ? response.page.total : items.length
      this.setData({
        items,
        page: nextPage,
        total,
        loadingMore: false,
        finished: rows.length === 0 || items.length >= total,
      })
    } catch (error) {
      if (seq !== this.data.reqSeq) return
      this.setData({ loadingMore: false })
      wx.showToast({ title: describeError(error).message, icon: 'none' })
    }
  },

  /** 游客态（E4）：端点仅客户本人可读，无令牌不发请求。 */
  applyGuest() {
    this.setData({
      guest: true,
      loading: false,
      loaded: false,
      forbidden: false,
      errorKind: '',
      errorMessage: '',
      requestId: '',
      items: [],
      page: 1,
      total: 0,
      finished: true,
      loadingMore: false,
      skeletonState: 'done',
      skeletonSlow: false,
      timedOut: false,
    })
  },

  /** onShow 刷新购物车角标与件数；失败不阻断常购列表。 */
  async loadCartSummary() {
    if (!hasToken()) return
    try {
      const cart = await fetchCart()
      const count = (cart.items ?? []).reduce((sum, item) => sum + item.qty, 0)
      setCartBadge(count)
      this.setData({ cartCount: count })
    } catch {
      // 购物车态失败保留旧角标
    }
  },

  /** 快捷加购：沿用后端返回的默认销售单位与起订量，与首页热销卡一致。 */
  async onAdd(event: DatasetEvent<{ skuUnitId: number }>) {
    const skuUnitId = Number(event.currentTarget.dataset.skuUnitId)
    if (!Number.isInteger(skuUnitId) || skuUnitId <= 0 || this.data.addingSkuUnitId !== 0) return
    const row = this.data.items.find((item) => item.sku_unit_id === skuUnitId)
    if (row === undefined) return
    if (!row.can_add_to_cart) {
      wx.showToast({ title: '该商品暂不可加购', icon: 'none' })
      return
    }
    this.setData({ addingSkuUnitId: skuUnitId })
    try {
      const cart = await addCartItem(skuUnitId, row.min_order_qty)
      const count = (cart.items ?? []).reduce((sum, item) => sum + item.qty, 0)
      setCartBadge(count)
      this.setData({ cartCount: count })
      wx.showToast({ title: '已加入购物车', icon: 'success' })
    } catch (error) {
      wx.showToast({ title: describeError(error).message, icon: 'none' })
    } finally {
      this.setData({ addingSkuUnitId: 0 })
    }
  },

  onProductTap(event: DatasetEvent<{ id: number }>) {
    const id = Number(event.currentTarget.dataset.id)
    if (!Number.isInteger(id) || id <= 0) return
    wx.navigateTo({ url: `/pages/product/detail/index?productId=${id}` })
  },

  retry() {
    void this.load()
  },

  goLogin() {
    wx.switchTab({ url: '/pages/index/index' })
  },

  goHome() {
    wx.switchTab({ url: '/pages/index/index' })
  },

  goCategory() {
    wx.switchTab({ url: '/pages/category/index' })
  },

  goCart() {
    wx.switchTab({ url: '/pages/cart/index' })
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },
})
