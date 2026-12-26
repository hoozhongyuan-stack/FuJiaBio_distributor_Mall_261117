/**
 * 微页面公开展示（M5-02）：按 slug 读取 `/pages/{slug}`，仅渲染已发布版本。
 *
 * 服务端已按 sanitize 契约清洗；客户端再次纯文本化，不解析 HTML。
 * 页面不存在/已下线/草稿（404）时降级为默认空页。
 */

import { addCartItem, downloadPublicImage, fetchProducts, fetchPublishedPage } from '../../../utils/api'
import {
  buildRenderBlocks,
  hydrateBlockImages,
  hydrateProductGridImages,
  ProductGridCard,
  RenderBlock,
  resolveProductGrids,
} from '../../../utils/marketing'
import { getReduceMotion } from '../../../utils/reduceMotion'
import { describeError, isApiError } from '../../../utils/request'
import { hasToken } from '../../../utils/session'
import { skeletonGateFor, SkeletonHostPage } from '../../../utils/skeleton'
import { setCartBadge } from '../../../utils/tabbar'

Page({
  data: {
    loading: false,
    loaded: false,
    guest: false,
    degraded: false,
    errorKind: '',
    errorMessage: '',
    requestId: '',
    slug: '',
    title: '',
    versionNo: 0,
    blocks: [] as RenderBlock[],
    addingProductId: 0,
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
  },

  onLoad(query: Record<string, string | undefined>) {
    const raw = query === undefined || query === null ? undefined : query.slug
    const slug = typeof raw === 'string' ? decodeURIComponent(raw).trim() : ''
    if (slug === '') {
      this.setData({ degraded: true, errorKind: 'invalid', errorMessage: '缺少页面标识', loading: false })
      return
    }
    this.setData({ slug })
    void this.load(slug)
  },

  onShow() {
    this.setData({ reduceMotion: getReduceMotion() })
  },

  onPullDownRefresh() {
    if (this.data.slug === '') {
      wx.stopPullDownRefresh()
      return
    }
    void this.load(this.data.slug).then(() => wx.stopPullDownRefresh())
  },

  async load(slug: string) {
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
        // 仅成功退场才置 loaded：失败/超时后保持 E6/E7/占位，重试时重新进入骨架。
        if (this.data.errorMessage === '' && !this.data.timedOut && !this.data.degraded) {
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
    this.setData({
      loading: true,
      guest: false,
      timedOut: false,
      skeletonSlow: false,
      errorMessage: '',
      requestId: '',
      errorKind: '',
    })
    try {
      const page = await fetchPublishedPage(slug)
      if (showSkeleton && gate.isTimedOut()) return
      // `/pages/{slug}` 只回装修配置；product_grid.ref_ids 再经 `/products?ids=` 按会话批量取商品卡。
      const resolvedBlocks = await resolveProductGrids(
        buildRenderBlocks(page.components),
        async (ids) => (await fetchProducts({ ids })).items,
      )
      if (showSkeleton && gate.isTimedOut()) return
      const imageBlocks = await hydrateBlockImages(resolvedBlocks, downloadPublicImage)
      if (showSkeleton && gate.isTimedOut()) return
      const blocks = await hydrateProductGridImages(imageBlocks, downloadPublicImage, hasToken())
      if (showSkeleton && gate.isTimedOut()) return
      this.setData({
        loading: false,
        degraded: false,
        errorKind: '',
        title: page.title,
        versionNo: page.version_no,
        blocks,
      })
      if (showSkeleton) {
        gate.finish()
      } else {
        this.setData({ loaded: true })
      }
    } catch (error) {
      if (showSkeleton && gate.isTimedOut()) return
      const view = describeError(error)
      const is404 = isApiError(error) && error.status === 404
      const offline = isApiError(error) && error.status === 0
      const errorKind = is404 ? 'offline-page' : offline ? 'offline' : 'failed'
      const message = is404 ? '页面已下线或不存在' : view.message
      if (showSkeleton || is404) {
        if (showSkeleton) gate.cancel()
        this.setData({
          loading: false,
          skeletonState: showSkeleton ? 'done' : this.data.skeletonState,
          degraded: true,
          errorKind,
          title: '',
          versionNo: 0,
          blocks: [],
          errorMessage: message,
          requestId: view.request_id,
        })
      } else {
        this.setData({
          loading: false,
          errorKind,
          errorMessage: message,
          requestId: view.request_id,
        })
      }
    }
  },

  /** 游客态（E4）：`/pages/{slug}` 仅客户会话可读（匿名 401），无令牌不发请求。 */
  applyGuest() {
    this.setData({
      guest: true,
      loading: false,
      loaded: false,
      degraded: false,
      errorKind: '',
      errorMessage: '',
      requestId: '',
      title: '',
      versionNo: 0,
      blocks: [],
      skeletonState: 'done',
      skeletonSlow: false,
      timedOut: false,
    })
  },

  retry() {
    if (this.data.slug !== '') void this.load(this.data.slug)
  },

  /** 商品网格卡：点击跳商品详情。 */
  onProductTap(event: { currentTarget: { dataset: { id?: number } } }) {
    const id = Number(event.currentTarget.dataset.id)
    if (!Number.isInteger(id) || id <= 0) return
    wx.navigateTo({ url: `/pages/product/detail/index?productId=${id}` })
  },

  /** 商品网格卡快捷加购：按后端返回的默认销售单位与起订量加入购物车。 */
  async onAddProduct(event: { currentTarget: { dataset: { id?: number } } }) {
    const id = Number(event.currentTarget.dataset.id)
    if (!Number.isInteger(id) || id <= 0 || this.data.addingProductId !== 0) return
    const product = this.findGridProduct(id)
    if (product === undefined) return
    if (!product.price_visible) {
      // 无看价权限（待审核/驳回/停用）：加购钮置灰，不做加购请求。
      wx.showToast({ title: '审核通过后可查看采购价', icon: 'none' })
      return
    }
    if (!product.can_add_to_cart || product.sku_unit_id === null) {
      wx.showToast({ title: '该商品暂不可加购', icon: 'none' })
      return
    }
    this.setData({ addingProductId: id })
    try {
      const cart = await addCartItem(product.sku_unit_id, product.min_order_qty)
      const count = cart.items.reduce((sum, item) => sum + item.qty, 0)
      setCartBadge(count)
      wx.showToast({ title: '已加入购物车', icon: 'success' })
    } catch (error) {
      wx.showToast({ title: describeError(error).message, icon: 'none' })
    } finally {
      this.setData({ addingProductId: 0 })
    }
  },

  findGridProduct(productId: number): ProductGridCard | undefined {
    for (const block of this.data.blocks) {
      for (const product of block.products ?? []) {
        if (product.product_id === productId) return product
      }
    }
    return undefined
  },

  goLogin() {
    wx.switchTab({ url: '/pages/index/index' })
  },

  goHome() {
    wx.reLaunch({ url: '/pages/marketing/home/index' })
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },
})
