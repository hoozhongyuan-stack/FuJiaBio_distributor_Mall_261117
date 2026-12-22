/**
 * 下单结果页：单号、应付、状态，以及「去支付 / 查看订单」。
 *
 * 支付只负责拉起收银台；用户完成后统一提示「支付确认中」，真实入账以服务端回调为准，
 * 本页不轮询、不伪造成功。
 */

import { createPayment, fetchOrder, Order } from '../../../utils/api'
import {
  customerStatusText,
  customerStatusTone,
  formatDateTime,
  paymentMethodText,
  paymentStatusText,
  statusText,
} from '../../../utils/format'
import { fenTextOrDash } from '../../../utils/money'
import { invokeWechatPay } from '../../../utils/payment'
import { describeError, isApiError, newIdempotencyKey } from '../../../utils/request'
import { skeletonGateFor, SkeletonHostPage } from '../../../utils/skeleton'

type ResultData = {
  orderNo: string
  order: Order | null
  loading: boolean
  loadError: string
  requestId: string
  errorMessage: string
  statusText: string
  statusTone: string
  customerStatusText: string
  payableText: string
  paidText: string
  paymentMethodText: string
  placedText: string
  canPay: boolean
  paying: boolean
  payKey: string
  payHint: string
  skeletonState: string
  skeletonSlow: boolean
  timedOut: boolean
}

Page({
  data: {
    orderNo: '',
    order: null,
    loading: true,
    loadError: '',
    requestId: '',
    errorMessage: '',
    statusText: '',
    statusTone: 'exception',
    customerStatusText: '',
    payableText: '—',
    paidText: '—',
    paymentMethodText: '',
    placedText: '—',
    canPay: false,
    paying: false,
    payKey: '',
    payHint: '',
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
  } as ResultData,

  onLoad(query: Record<string, string | undefined>) {
    const orderNo = query.orderNo === undefined ? '' : query.orderNo
    this.setData({ orderNo })
    if (orderNo === '') {
      this.setData({ loading: false, loadError: '缺少订单号' })
      return
    }
    void this.load()
  },

  async load() {
    const showSkeleton = this.data.order === null
    const gate = skeletonGateFor(
      this as unknown as SkeletonHostPage,
      () => {
        this.setData({ loading: false, timedOut: true })
      },
      () => {
        this.setData({ loading: false })
      },
    )
    if (showSkeleton) {
      gate.start()
    } else {
      gate.cancel()
      this.setData({ skeletonState: 'done' })
    }
    this.setData({ loading: true, timedOut: false, skeletonSlow: false, loadError: '', requestId: '' })
    try {
      const order = await fetchOrder(this.data.orderNo)
      if (showSkeleton && gate.isTimedOut()) return
      this.applyOrder(order)
      if (showSkeleton) {
        gate.finish()
      } else {
        this.setData({ loading: false })
      }
    } catch (error) {
      if (showSkeleton && gate.isTimedOut()) return
      const view = describeError(error)
      if (showSkeleton) {
        this.setData({ loadError: view.message, requestId: view.request_id })
        gate.finish()
      } else {
        this.setData({ loading: false, errorMessage: view.message, requestId: view.request_id })
      }
    }
  },

  applyOrder(order: Order) {
    this.setData({
      order,
      statusText: customerStatusText(order.customer_status),
      statusTone: customerStatusTone(order.customer_status),
      customerStatusText: customerStatusText(order.customer_status),
      payableText: fenTextOrDash(order.payable_cent),
      paidText: fenTextOrDash(order.paid_cent),
      paymentMethodText: paymentMethodText(order.payment_method),
      placedText: formatDateTime(order.timeline.length > 0 ? order.timeline[0].at : null),
      // 只有在线支付且仍待付款才给「去支付」。
      canPay: order.payment_method === 'online' && order.status === 'pending_payment',
    })
  },

  async onPay() {
    if (!this.data.canPay || this.data.paying) return
    const payKey = this.data.payKey === '' ? newIdempotencyKey('pay') : this.data.payKey
    this.setData({ paying: true, payKey, errorMessage: '', requestId: '', payHint: '' })
    try {
      const result = await createPayment(this.data.orderNo, payKey)
      if (result.prepay === null) {
        // 本地网关没有 prepay 时只能展示支付单状态，不做任何成功假设。
        const hint =
          result.payment === null ? '该订单无需在线支付' : `支付单状态：${paymentStatusText(result.payment.status)}`
        this.setData({ payHint: hint })
        await this.load()
        return
      }
      const completed = await invokeWechatPay(result.prepay)
      this.setData({
        payHint: completed
          ? '支付确认中，请稍后刷新查看订单状态'
          : '支付未完成，结果确认中，请稍后刷新查看',
      })
      await this.load()
    } catch (error) {
      if (isApiError(error) && error.status === 409) {
        // 状态已变更（例如已支付/已关闭）：按顶层状态刷新界面。
        const status = error.current_status === undefined ? '未知' : statusText(error.current_status)
        wx.showToast({ title: `订单状态已变为 ${status}`, icon: 'none' })
        await this.load()
        return
      }
      const view = describeError(error)
      this.setData({ errorMessage: view.message, requestId: view.request_id })
    } finally {
      this.setData({ paying: false })
    }
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },

  copyOrderNo() {
    if (this.data.orderNo === '') return
    wx.setClipboardData({ data: this.data.orderNo })
  },

  retry() {
    void this.load()
  },

  goDetail() {
    if (this.data.orderNo === '') return
    wx.redirectTo({ url: `/pages/order/detail/index?orderNo=${this.data.orderNo}` })
  },

  goIndex() {
    wx.reLaunch({ url: '/pages/index/index' })
  },
})
