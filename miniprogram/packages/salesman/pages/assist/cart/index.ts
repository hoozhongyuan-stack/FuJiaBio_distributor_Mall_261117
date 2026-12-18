/**
 * 代客购物车：顶部常驻客户信息，购物车逻辑复用 `utils/cart`，结算复用主包结算页。
 *
 * 代客身份由 `utils/session` 写入，请求层自动带 `X-Acting-Customer-Id`；
 * 切换客户必须清空代客范围与价格/地址/券缓存，避免串客户数据。
 */

import { Cart, fetchCart, removeCartItem, updateCartItem } from '../../../../../utils/api'
import { CartRowView, summarizeCart } from '../../../../../utils/cart'
import { DatasetEvent } from '../../../../../utils/events'
import { describeError } from '../../../../../utils/request'
import {
  clearActingScope,
  getActingCustomerId,
  getActingCustomerProfile,
} from '../../../../../utils/session'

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
  } as AssistCartData,

  onShow() {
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
    this.setData({ loading: true, errorMessage: '', requestId: '' })
    try {
      const cart: Cart = await fetchCart()
      const summary = summarizeCart(cart)
      this.setData({
        rows: summary.rows,
        goodsAmountText: summary.goods_amount_text,
        itemCount: summary.item_count,
        canCheckout: summary.can_checkout,
        blocked: summary.blocked,
        blockReason: summary.block_reason,
        priceVisible: summary.price_visible,
        loading: false,
        loaded: true,
      })
    } catch (error) {
      const view = describeError(error)
      this.setData({ loading: false, loaded: true, errorMessage: view.message, requestId: view.request_id })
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
    })
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },

  retry() {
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
      this.applyCart(cart)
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
})
