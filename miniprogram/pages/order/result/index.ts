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
import { getIdentityKind } from '../../../utils/session'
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
  /** 员工（业务员/后台）代客下单：支付仅客户本人可发起，隐藏「去支付」并提示。 */
  staffViewer: boolean
  payDisabledHint: string
  skeletonState: string
  skeletonSlow: boolean
  timedOut: boolean
}

/** 按已登录身份判定员工：支付三接口仅客户本人，员工/业务员代客不可代付。 */
function isStaffViewer(): boolean {
  try {
    if (typeof getIdentityKind !== 'function') return false
    const kind = getIdentityKind()
    return kind !== '' && kind !== 'customer'
  } catch {
    return false
  }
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
    staffViewer: false,
    payDisabledHint: '',
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
  } as ResultData,

  onLoad(query: Record<string, string | undefined>) {
    const orderNo = query.orderNo === undefined ? '' : query.orderNo
    this.setData({ orderNo, staffViewer: isStaffViewer() })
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
    const staffViewer = this.data.staffViewer
    const pendingOnline =
      order.payment_method === 'online' && order.status === 'pending_payment'
    this.setData({
      order,
      statusText: customerStatusText(order.customer_status),
      statusTone: customerStatusTone(order.customer_status),
      customerStatusText: customerStatusText(order.customer_status),
      payableText: fenTextOrDash(order.payable_cent),
      paidText: fenTextOrDash(order.paid_cent),
      paymentMethodText: paymentMethodText(order.payment_method),
      placedText: formatDateTime(order.timeline.length > 0 ? order.timeline[0].at : null),
      // 只有客户本人在线支付且仍待付款才给「去支付」；员工代客下单不展示支付入口。
      canPay: !staffViewer && pendingOnline,
      payDisabledHint:
        staffViewer && pendingOnline
          ? '业务员代客下单不支持代付，请客户本人登录小程序完成支付'
          : '',
    })
  },

  async onPay() {
    if (this.data.staffViewer) {
      wx.showToast({ title: '业务员代客订单需客户本人支付', icon: 'none' })
      return
    }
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
