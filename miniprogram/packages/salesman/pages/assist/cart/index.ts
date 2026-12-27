/**
 * 代客购物车：顶部常驻客户信息，购物车逻辑复用 `utils/cart`，结算复用主包结算页。
 *
 * 代客身份由 `utils/session` 写入，请求层自动带 `X-Acting-Customer-Id`；
 * 切换客户必须清空代客范围与价格/地址/券缓存，避免串客户数据。
 */

import { Cart, downloadPublicImage, fetchCart, removeCartItem, updateCartItem } from '../../../../../utils/api'
import { CartRowView, summarizeCart } from '../../../../../utils/cart'
import { mapWithConcurrency, resolvePublicFileImage } from '../../../../../utils/catalog'
import { DatasetEvent } from '../../../../../utils/events'
import { getReduceMotion } from '../../../../../utils/reduceMotion'
import { describeError } from '../../../../../utils/request'
import {
  clearActingScope,
  getActingCustomerId,
  getActingCustomerProfile,
  hasToken,
} from '../../../../../utils/session'
import { skeletonGateFor, SkeletonHostPage } from '../../../../../utils/skeleton'

type AssistCartData = {
  company: string
  contact: string
  phone: string
  actingCustomerId: number
  loading: boolean
  loaded: boolean
  errorMessage: string
  requestId: string
  rows: CartRowView[]
  goodsAmountText: string
  itemCount: number
  canCheckout: boolean
  blocked: boolean
  blockReason: string
  priceVisible: boolean
  updatingItemId: number
  reduceMotion: boolean
  skeletonState: string
  skeletonSlow: boolean
  timedOut: boolean
}

Page({
  data: {
    company: '',
    contact: '',
    phone: '',
    actingCustomerId: 0,
    loading: true,
    loaded: false,
    errorMessage: '',
    requestId: '',
    rows: [],
    goodsAmountText: '—',
    itemCount: 0,
    canCheckout: false,
    blocked: false,
    blockReason: '',
    priceVisible: true,
    updatingItemId: 0,
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
  } as AssistCartData,

  onShow() {
    this.setData({ reduceMotion: getReduceMotion() })
    const profile = getActingCustomerProfile()
    const acting = getActingCustomerId()
    this.setData({
      company: profile === null ? '' : profile.company_name,
      contact: profile === null ? '' : profile.contact_name,
      phone: profile === null ? '' : profile.phone,
      actingCustomerId: acting === null ? 0 : acting,
    })
    if (acting === null) {
      this.setData({ loading: false, loaded: true, errorMessage: '还没有选择代客客户，请先选择客户' })
      return
    }
    void this.load()
  },

  onPullDownRefresh() {
    void this.load().then(() => wx.stopPullDownRefresh())
  },

  async load() {
    const showSkeleton = !this.data.loaded
    const gate = skeletonGateFor(
      this as unknown as SkeletonHostPage,
      () => {
        // 超时不标记 loaded，避免下拉重试时被当成有缓存内容而跳过骨架
        this.setData({ loading: false, timedOut: true })
      },
      () => {
        this.setData({ loading: false, loaded: true })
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
      timedOut: false,
      skeletonSlow: false,
      errorMessage: '',
      requestId: '',
    })
    try {
      const cart: Cart = await fetchCart()
      if (showSkeleton && gate.isTimedOut()) return
      const summary = summarizeCart(cart)
      const rows = await this.hydrateCovers(summary.rows)
      if (showSkeleton && gate.isTimedOut()) return
      this.setData({
        rows,
        goodsAmountText: summary.goods_amount_text,
        itemCount: summary.item_count,
        canCheckout: summary.can_checkout,
        blocked: summary.blocked,
        blockReason: summary.block_reason,
        priceVisible: summary.price_visible,
      })
      if (showSkeleton) {
        gate.finish()
      } else {
        this.setData({ loading: false, loaded: true })
      }
    } catch (error) {
      if (showSkeleton && gate.isTimedOut()) return
      const view = describeError(error)
      if (showSkeleton) {
        this.setData({ errorMessage: view.message, requestId: view.request_id })
        gate.finish()
      } else {
        this.setData({
          loading: false,
          loaded: true,
          errorMessage: view.message,
          requestId: view.request_id,
        })
      }
    }
  },

  async hydrateCovers(rows: CartRowView[]): Promise<CartRowView[]> {
    const existing = new Map<number, { key: string | null; url: string }>(
      this.data.rows.map((row) => [row.item_id, { key: row.cover_key, url: row.cover_url }]),
    )
    const authenticated = hasToken()
    return mapWithConcurrency(rows, 6, async (row) => {
      const cached = existing.get(row.item_id)
      if (cached !== undefined && cached.url !== '' && cached.key === row.cover_key) {
        return { ...row, cover_url: cached.url }
      }
      const coverUrl = await resolvePublicFileImage(row.cover_key, downloadPublicImage, authenticated)
      return { ...row, cover_url: coverUrl }
    })
  },

  onCoverError(event: DatasetEvent<{ id: number }>) {
    const id = Number(event.currentTarget.dataset.id)
    const rows = this.data.rows.map((row) => (row.item_id === id ? { ...row, cover_url: '' } : row))
    this.setData({ rows })
  },

  async applyCart(cart: Cart) {
    const summary = summarizeCart(cart)
    const rows = await this.hydrateCovers(summary.rows)
    this.setData({
      rows,
      goodsAmountText: summary.goods_amount_text,
      itemCount: summary.item_count,
      canCheckout: summary.can_checkout,
      blocked: summary.blocked,
      blockReason: summary.block_reason,
      priceVisible: summary.price_visible,
    })
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },

  retry() {
    this.setData({ loaded: false })
    void this.load()
  },

  async onStep(event: DatasetEvent<{ id: number; delta: number }>) {
    const { id, delta } = event.currentTarget.dataset
    if (this.data.updatingItemId !== 0) return
    const row = this.data.rows.find((item) => item.item_id === id)
    if (row === undefined) return
    const qty = row.qty + delta
    if (qty < 1) {
      wx.showToast({ title: '数量不能小于 1', icon: 'none' })
      return
    }
    this.setData({ updatingItemId: id })
    try {
      const cart = await updateCartItem(id, qty)
      await this.applyCart(cart)
    } catch (error) {
      wx.showToast({ title: describeError(error).message, icon: 'none' })
    } finally {
      this.setData({ updatingItemId: 0 })
    }
  },

  onRemove(event: DatasetEvent<{ id: number }>) {
    const itemId = event.currentTarget.dataset.id
    wx.showModal({
      title: '删除商品',
      content: '确定从该客户的购物车移除该商品？',
      success: (res) => {
        if (!res.confirm) return
        void this.remove(itemId)
      },
    })
  },

  async remove(itemId: number) {
    try {
      await removeCartItem(itemId)
      await this.load()
    } catch (error) {
      wx.showToast({ title: describeError(error).message, icon: 'none' })
    }
  },

  goCheckout() {
    if (!this.data.canCheckout) {
      if (this.data.blocked) {
        wx.showToast({ title: `请先处理：${this.data.blockReason}`, icon: 'none' })
        return
      }
      wx.showToast({ title: '该客户购物车没有可结算商品', icon: 'none' })
      return
    }
    // 复用主包结算页：代客头由请求层按存储里的代客客户自动带上。
    wx.navigateTo({ url: '/pages/checkout/index' })
  },

  onSwitchCustomer() {
    wx.showModal({
      title: '切换客户',
      content: '切换后将清空当前客户的价格、地址与券缓存',
      success: (res) => {
        if (!res.confirm) return
        clearActingScope()
        if (getCurrentPages().length > 1) {
          wx.navigateBack({ delta: 1 })
          return
        }
        wx.redirectTo({ url: '/packages/salesman/pages/assist/customers/index' })
      },
    })
  },

  /** 结束代客：清理代客范围与客户作用域缓存，回业务员工作台。 */
  onEndActing() {
    clearActingScope()
    wx.reLaunch({ url: '/packages/salesman/pages/home/index' })
  },
})
