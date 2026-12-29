/**
 * 下单结果页：单号、应付、状态，以及「去支付 / 查看订单」。
 *
 * 收银台回调后按 `payment_no` 经 GET 与 `/sync` 收敛到支付成功、失败或仍在确认中；
 * `unknown` 时禁止重复发起支付，可手动重试确认。
 */

import { createPayment, fetchOrder, Order, PaymentResult } from '../../../utils/api'
import {
  customerStatusText,
  customerStatusTone,
  formatDateTime,
  paymentMethodText,
  statusText,
} from '../../../utils/format'
import { fenTextOrDash } from '../../../utils/money'
import {
  convergePayment,
  invokeWechatPay,
  PaymentConvergenceResult,
} from '../../../utils/payment'
import { describeError, isApiError, isSessionTerminated, newIdempotencyKey } from '../../../utils/request'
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
  paymentNo: string
  paymentStatus: string
  payButtonText: string
  paySyncRequired: boolean
  canRetryPaySync: boolean
  payRequestId: string
  /** 员工（业务员/后台）代客下单：支付仅客户本人可发起，隐藏「去支付」并提示。 */
  staffViewer: boolean
  payDisabledHint: string
  skeletonState: string
  skeletonSlow: boolean
  timedOut: boolean
}

const activePayPages = new WeakSet<object>()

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
    paymentNo: '',
    paymentStatus: '',
    payButtonText: '去支付',
    paySyncRequired: false,
    canRetryPaySync: false,
    payRequestId: '',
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
    const payBlocked =
      this.data.paySyncRequired ||
      this.data.paymentStatus === 'unknown' ||
      this.data.paymentStatus === 'succeeded'
    this.setData({
      order,
      statusText: customerStatusText(order.customer_status),
      statusTone: customerStatusTone(order.customer_status),
      customerStatusText: customerStatusText(order.customer_status),
      payableText: fenTextOrDash(order.payable_cent),
      paidText: fenTextOrDash(order.paid_cent),
      paymentMethodText: paymentMethodText(order.payment_method),
      placedText: formatDateTime(order.timeline.length > 0 ? order.timeline[0].at : null),
      // 只有客户本人在线支付且仍待付款才给「去支付」；unknown/查询未明时禁止重付，改走「重新确认」。
      canPay: !staffViewer && pendingOnline && !payBlocked,
      payDisabledHint:
        staffViewer && pendingOnline
          ? '业务员代客下单不支持代付，请客户本人登录小程序完成支付'
          : '',
    })
  },

  applyPaymentOutcome(outcome: PaymentConvergenceResult) {
    const paymentStatus = outcome.status === '' ? this.data.paymentStatus : outcome.status
    if (outcome.state === 'succeeded') {
      this.setData({
        paymentNo: outcome.paymentNo,
        paymentStatus: paymentStatus === '' ? 'succeeded' : paymentStatus,
        payKey: '',
        payHint: outcome.message,
        payButtonText: '去支付',
        paySyncRequired: false,
        canRetryPaySync: false,
        payRequestId: '',
        errorMessage: '',
        requestId: '',
      })
      wx.showToast({ title: '支付成功', icon: 'success' })
      return
    }
    if (outcome.state === 'failed') {
      this.setData({
        paymentNo: outcome.paymentNo,
        paymentStatus,
        payKey: '',
        payHint: outcome.message,
        payButtonText: '重新支付',
        paySyncRequired: false,
        canRetryPaySync: false,
        payRequestId: '',
        errorMessage: '',
        requestId: '',
      })
      wx.showToast({ title: paymentStatus === 'closed' ? '支付单已关闭' : '支付失败', icon: 'none' })
      return
    }
    const paySyncRequired =
      paymentStatus === 'unknown' || outcome.queryFailed || paymentStatus === ''
    this.setData({
      paymentNo: outcome.paymentNo,
      paymentStatus,
      payHint: outcome.message,
      payButtonText: paySyncRequired ? '支付确认中' : '去支付',
      paySyncRequired,
      canRetryPaySync: outcome.paymentNo !== '',
      payRequestId: outcome.requestId,
    })
    wx.showToast({ title: '支付确认中', icon: 'none' })
  },

  async onPay() {
    if (this.data.staffViewer) {
      wx.showToast({ title: '业务员代客订单需客户本人支付', icon: 'none' })
      return
    }
    if (this.data.paying || activePayPages.has(this)) return
    if (this.data.paySyncRequired || this.data.paymentStatus === 'unknown') {
      await this.onRetryPaymentSync()
      return
    }
    if (!this.data.canPay) return
    const payKey = this.data.payKey === '' ? newIdempotencyKey('pay') : this.data.payKey
    activePayPages.add(this)
    this.setData({
      paying: true,
      payKey,
      payHint: '正在发起支付…',
      payRequestId: '',
      paySyncRequired: false,
      canRetryPaySync: false,
      errorMessage: '',
      requestId: '',
    })
    try {
      let result: PaymentResult
      try {
        result = await createPayment(this.data.orderNo, payKey)
      } catch (error) {
        if (isSessionTerminated(error)) return
        if (isApiError(error) && error.status === 409) {
          this.setData({ payKey: '', paySyncRequired: false, canRetryPaySync: false })
          const status = error.current_status === undefined ? '未知' : statusText(error.current_status)
          wx.showToast({ title: `订单状态已变为 ${status}`, icon: 'none' })
          await this.load()
          return
        }
        const view = describeError(error)
        const next: Record<string, unknown> = {
          errorMessage: view.message,
          requestId: view.request_id,
          payHint: '发起支付未完成，可点击「重新支付」重试',
          payButtonText: '重新支付',
        }
        if (isApiError(error) && error.status >= 400 && error.status < 500) {
          next.payKey = ''
        }
        this.setData(next)
        return
      }

      try {
        if (result.payment !== null) {
          this.setData({
            paymentNo: result.payment.payment_no,
            paymentStatus: result.payment.status,
            payHint: '正在确认支付结果…',
          })
        }
        if (result.prepay !== null) {
          await invokeWechatPay(result.prepay)
        }
        if (result.payment !== null) {
          const outcome = await convergePayment(result.payment.payment_no, {
            onUpdate: (payment) => this.setData({ paymentStatus: payment.status }),
          })
          if (outcome.sessionTerminated) return
          this.applyPaymentOutcome(outcome)
          await this.load()
          return
        }
        this.setData({ payHint: '该订单无需在线支付', payKey: '', canRetryPaySync: false })
        await this.load()
      } catch (error) {
        if (isSessionTerminated(error)) return
        const view = describeError(error)
        this.setData({
          paymentStatus: this.data.paymentStatus === '' ? 'unknown' : this.data.paymentStatus,
          payHint: '支付仍在确认中（确认查询中断），请点击「重新确认」核实结果，请勿重复支付',
          paySyncRequired: true,
          canRetryPaySync: this.data.paymentNo !== '',
          payRequestId: view.request_id,
        })
        await this.load()
      }
    } finally {
      activePayPages.delete(this)
      this.setData({ paying: false })
    }
  },

  async onRetryPaymentSync() {
    if (this.data.paying || activePayPages.has(this)) return
    const paymentNo = this.data.paymentNo
    if (paymentNo === '') {
      wx.showToast({ title: '支付单号缺失，请刷新订单后再试', icon: 'none' })
      return
    }
    activePayPages.add(this)
    this.setData({ paying: true, payHint: '正在确认支付结果…', payRequestId: '', errorMessage: '', requestId: '' })
    try {
      const outcome = await convergePayment(paymentNo, {
        onUpdate: (payment) => this.setData({ paymentStatus: payment.status }),
      })
      if (outcome.sessionTerminated) return
      this.applyPaymentOutcome(outcome)
      await this.load()
    } catch (error) {
      if (isSessionTerminated(error)) return
      const view = describeError(error)
      this.setData({
        payHint: '支付仍在确认中，请点击「重新确认」重试，请勿重复支付',
        payRequestId: view.request_id,
        paySyncRequired: true,
        canRetryPaySync: true,
      })
    } finally {
      activePayPages.delete(this)
      this.setData({ paying: false })
    }
  },

  copyPayRequestId() {
    if (this.data.payRequestId === '') return
    wx.setClipboardData({ data: this.data.payRequestId })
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
