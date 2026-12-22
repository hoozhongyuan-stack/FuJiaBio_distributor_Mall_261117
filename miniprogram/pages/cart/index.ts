/**
 * 购物车：行列表 + 数量步进 + 删除 + 去结算。
 *
 * 金额全部来自后端（`*_cent`），本页只做展示；任一失效行存在时不允许结算。
 */

import { Cart, fetchCart, removeCartItem, updateCartItem } from '../../utils/api'
import { CartRowView, summarizeCart } from '../../utils/cart'
import { DatasetEvent } from '../../utils/events'
import { getReduceMotion } from '../../utils/reduceMotion'
import { describeError } from '../../utils/request'
import { skeletonGateFor, SkeletonHostPage } from '../../utils/skeleton'

interface RowDataset {
  id: number
  delta: number
}

Page({
  data: {
    loading: true,
    loaded: false,
    errorMessage: '',
    requestId: '',
    rows: [] as CartRowView[],
    goodsAmountText: '—',
    itemCount: 0,
    canCheckout: false,
    blocked: false,
    blockReason: '',
    priceVisible: true,
    updatingItemId: 0,
    actingCustomerId: 0,
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
  },

  onShow() {
    this.setData({ reduceMotion: getReduceMotion() })
    void this.load()
  },

  async onPullDownRefresh() {
    await this.load()
    wx.stopPullDownRefresh()
  },

  async load() {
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
    const showSkeleton = !this.data.loaded
    if (showSkeleton) gate.start()
    this.setData({ loading: true, timedOut: false, skeletonSlow: false, errorMessage: '', requestId: '' })
    try {
      const cart: Cart = await fetchCart()
      if (showSkeleton && gate.isTimedOut()) return
      this.applyCart(cart)
      if (showSkeleton) {
        gate.finish()
      } else {
        this.setData({ loading: false, loaded: true })
      }
    } catch (error) {
      if (showSkeleton && gate.isTimedOut()) return
      const view = describeError(error)
      this.setData({
        errorMessage: view.message,
        requestId: view.request_id,
      })
      if (showSkeleton) {
        gate.finish()
      } else {
        this.setData({ loading: false, loaded: true })
      }
    }
  },

  applyCart(cart: Cart) {
    const summary = summarizeCart(cart)
    this.setData({
      rows: summary.rows,
      goodsAmountText: summary.goods_amount_text,
      itemCount: summary.item_count,
      canCheckout: summary.can_checkout,
      blocked: summary.blocked,
      blockReason: summary.block_reason,
      priceVisible: summary.price_visible,
      actingCustomerId: cart.acting_customer_id === null ? 0 : cart.acting_customer_id,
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

  /** 数量步进：±1，最小 1；同一时间只允许改一行。 */
  async onStep(event: DatasetEvent<RowDataset>) {
    const { id, delta } = event.currentTarget.dataset
    if (this.data.updatingItemId !== 0) return
    const row = this.data.rows.find((item) => item.item_id === id)
    if (row === undefined) return
    const qty = row.qty + delta
    if (qty < 1) {
      wx.showToast({ title: '数量不能小于 1', icon: 'none' })
      return
    }
    await this.changeQty(id, qty)
  },

  async changeQty(itemId: number, qty: number) {
    this.setData({ updatingItemId: itemId })
    try {
      const cart = await updateCartItem(itemId, qty)
      this.applyCart(cart)
    } catch (error) {
      const view = describeError(error)
      wx.showToast({ title: view.message, icon: 'none' })
    } finally {
      this.setData({ updatingItemId: 0 })
    }
  },

  onRemove(event: DatasetEvent<{ id: number }>) {
    const itemId = event.currentTarget.dataset.id
    wx.showModal({
      title: '删除商品',
      content: '确定从购物车移除该商品？',
      success: (res) => {
        if (res.confirm) void this.remove(itemId)
      },
    })
  },

  async remove(itemId: number) {
    try {
      await removeCartItem(itemId)
      await this.load()
    } catch (error) {
      const view = describeError(error)
      wx.showToast({ title: view.message, icon: 'none' })
    }
  },

  goCheckout() {
    if (!this.data.canCheckout) {
      if (this.data.blocked) {
        wx.showToast({ title: `请先处理：${this.data.blockReason}`, icon: 'none' })
        return
      }
      wx.showToast({ title: this.data.priceVisible ? '购物车没有可结算商品' : '当前身份暂不展示价格', icon: 'none' })
      return
    }
    wx.navigateTo({ url: '/pages/checkout/index' })
  },

  goBrowse() {
    wx.reLaunch({ url: '/pages/index/index' })
  },
})
