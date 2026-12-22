/**
 * 订单详情：概要、商品、券、金额、收货信息、时间线（倒序），以及未支付时的取消/支付。
 *
 * 409 不整页报错：按后端**顶层** `current_status` 与 `allowed_actions` 就地刷新按钮与状态，
 * 再回查一次详情把时间线补齐。
 */

import { cancelOrder, createPayment, fetchOrder, Order } from '../../../utils/api'
import { afterSaleEntryHint, canApplyAfterSale } from '../../../utils/aftersale'
import {
  channelText,
  customerStatusText,
  customerStatusTone,
  formatDateTime,
  orderStatusText,
  paymentMethodText,
  paymentStatusText,
  priceSourceText,
  slotText,
  statusText,
} from '../../../utils/format'
import { fenTextOrDash } from '../../../utils/money'
import { invokeWechatPay } from '../../../utils/payment'
import { getReduceMotion } from '../../../utils/reduceMotion'
import { describeError, isApiError, newIdempotencyKey } from '../../../utils/request'
import { skeletonGateFor, SkeletonHostPage } from '../../../utils/skeleton'

interface OrderItemView {
  product_name: string
  spec_text: string
  unit_name: string
  qty: number
  unit_price_text: string
  line_amount_text: string
  discount_text: string
  net_text: string
  price_source_text: string
  /** 已完成订单的实收差异标记（实收 < 应订时显示）。 */
  received_tag: string
}

interface OrderCouponView {
  name: string
  discount_text: string
  sort_no: number
}

interface TimelineView {
  at_text: string
  event: string
  operator: string
  result: string
}

type DetailData = {
  orderNo: string
  order: Order | null
  loading: boolean
  loadError: string
  requestId: string
  errorMessage: string
  statusText: string
  statusTone: string
  channelText: string
  paymentText: string
  goodsText: string
  discountText: string
  payableText: string
  paidText: string
  refundedText: string
  slotText: string
  payDeadlineText: string
  items: OrderItemView[]
  coupons: OrderCouponView[]
  receiverName: string
  receiverPhone: string
  receiverAddress: string
  deliveryVisible: boolean
  courierName: string
  courierPhone: string
  deliveryStatusText: string
  signedAtText: string
  afterSaleDeadlineText: string
  canApplyAfterSale: boolean
  afterSaleHint: string
  timeline: TimelineView[]
  canPay: boolean
  canCancel: boolean
  actionHint: string
  paying: boolean
  payKey: string
  cancelKey: string
  payHint: string
  noticeMessage: string
  reduceMotion: boolean
  skeletonState: string
  skeletonSlow: boolean
  timedOut: boolean
  forbidden: boolean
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
    channelText: '',
    paymentText: '',
    goodsText: '—',
    discountText: '—',
    payableText: '—',
    paidText: '—',
    refundedText: '—',
    slotText: '不限',
    payDeadlineText: '—',
    items: [],
    coupons: [],
    receiverName: '',
    receiverPhone: '',
    receiverAddress: '',
    deliveryVisible: false,
    courierName: '',
    courierPhone: '',
    deliveryStatusText: '',
    signedAtText: '—',
    afterSaleDeadlineText: '—',
    canApplyAfterSale: false,
    afterSaleHint: '',
    timeline: [],
    canPay: false,
    canCancel: false,
    actionHint: '',
    paying: false,
    payKey: '',
    cancelKey: '',
    payHint: '',
    noticeMessage: '',
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
    forbidden: false,
  } as DetailData,

  onLoad(query: Record<string, string | undefined>) {
    const orderNo = query.orderNo === undefined ? '' : query.orderNo
    this.setData({ orderNo })
    if (orderNo === '') {
      this.setData({ loading: false, loadError: '缺少订单号' })
      return
    }
    void this.load()
  },

  onShow() {
    this.setData({ reduceMotion: getReduceMotion() })
  },

  onPullDownRefresh() {
    void this.load().then(() => wx.stopPullDownRefresh())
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
    this.setData({
      loading: true,
      loadError: '',
      requestId: '',
      timedOut: false,
      skeletonSlow: false,
      forbidden: false,
      errorMessage: '',
      noticeMessage: '',
    })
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
      if (isApiError(error) && (error.status === 403 || error.status === 404)) {
        // 越权/不存在统一 E3，不暴露「订单不存在」。
        this.setData({ forbidden: true, loading: false, loadError: '', requestId: '' })
        if (showSkeleton) gate.finish()
        return
      }
      const view = describeError(error)
      if (showSkeleton) {
        this.setData({ loadError: view.message, requestId: view.request_id })
        gate.finish()
      } else {
        // 有缓存内容时静默刷新失败：保留内容 + 顶部提示条（可重试），不整块报错。
        this.setData({ loading: false, noticeMessage: view.message })
      }
    }
  },

  applyOrder(order: Order) {
    const actions = order.allowed_actions === undefined ? [] : order.allowed_actions
    const timeline = order.timeline
      .map((entry) => ({
        at_text: formatDateTime(entry.at),
        event: entry.event,
        operator: entry.operator === null ? '' : entry.operator,
        result: entry.result,
      }))
      .reverse()

    const delivery = order.delivery === null || order.delivery === undefined ? null : order.delivery
    const hasCourier = delivery !== null && delivery.courier_name !== null && delivery.courier_name !== ''
    const completed = delivery !== null && delivery.task_status === 'completed'
    this.setData({
      order,
      statusText: customerStatusText(order.customer_status),
      statusTone: customerStatusTone(order.customer_status),
      channelText: channelText(order.channel),
      paymentText: paymentMethodText(order.payment_method),
      goodsText: fenTextOrDash(order.goods_amount_cent),
      discountText: fenTextOrDash(order.discount_cent),
      payableText: fenTextOrDash(order.payable_cent),
      paidText: fenTextOrDash(order.paid_cent),
      refundedText: fenTextOrDash(order.refunded_cent),
      slotText: slotText(order.expected_slot),
      payDeadlineText: formatDateTime(order.pay_deadline_at),
      items: order.items.map((item) => ({
        product_name: item.product_name,
        spec_text: item.spec_text,
        unit_name: item.unit_name,
        qty: item.qty,
        unit_price_text: fenTextOrDash(item.unit_price_cent),
        line_amount_text: fenTextOrDash(item.line_amount_cent),
        discount_text: fenTextOrDash(item.discount_share_cent),
        net_text: fenTextOrDash(item.net_amount_cent),
        price_source_text: priceSourceText(item.price_source),
        received_tag:
          item.qty_received === null || item.qty_received === undefined || item.qty_received >= item.qty
            ? ''
            : `实收 ${item.qty_received}/${item.qty}`,
      })),
      coupons: order.coupons.map((coupon) => ({
        name: coupon.name,
        discount_text: fenTextOrDash(coupon.discount_cent),
        sort_no: coupon.sort_no,
      })),
      receiverName: order.receiver === undefined ? '' : order.receiver.name,
      receiverPhone: order.receiver === undefined ? '' : order.receiver.phone,
      receiverAddress: order.receiver === undefined ? '' : order.receiver.address,
      deliveryVisible: hasCourier || completed,
      courierName: delivery === null || delivery.courier_name === null ? '' : delivery.courier_name,
      courierPhone: delivery === null || delivery.courier_phone === null ? '' : delivery.courier_phone,
      deliveryStatusText:
        delivery === null ? '' : orderStatusText(delivery.task_status),
      signedAtText:
        delivery === null ? '—' : formatDateTime(delivery.signed_at),
      afterSaleDeadlineText: formatDateTime(order.after_sale_deadline_at),
      // 入口条件与后端客户自助分支同口径：已签收完成且未过售后时限。
      canApplyAfterSale: canApplyAfterSale(order, new Date()),
      afterSaleHint: afterSaleEntryHint(order, new Date()),
      timeline,
      canPay: order.payment_method === 'online' && (actions.indexOf('pay') >= 0 || order.status === 'pending_payment'),
      canCancel: actions.indexOf('cancel') >= 0 || order.status === 'pending_payment',
      actionHint: order.status === 'pending_payment' ? '' : '已出库订单不能取消，如需取消请联系业务员',
    })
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

  onApplyAfterSale() {
    if (!this.data.canApplyAfterSale) {
      wx.showToast({ title: this.data.afterSaleHint === '' ? '当前订单不能申请售后' : this.data.afterSaleHint, icon: 'none' })
      return
    }
    wx.navigateTo({
      url: `/packages/aftersale/pages/create/index?order_no=${encodeURIComponent(this.data.orderNo)}`,
    })
  },

  /** E3 出口：回到订单列表查看自己的订单。 */
  goOrders() {
    wx.navigateTo({ url: '/pages/order/list/index' })
  },

  /** 查看该订单的售后记录：带 order_no 打开「我的售后」，列表按订单过滤。 */
  goAfterSales() {
    if (this.data.orderNo === '') return
    wx.navigateTo({
      url: `/packages/aftersale/pages/home/index?order_no=${encodeURIComponent(this.data.orderNo)}`,
    })
  },

  /** 取消订单：弹窗收集原因；同一次取消重试复用同一把幂等键。 */
  onCancel() {
    if (!this.data.canCancel) {
      wx.showToast({ title: '当前状态不可取消', icon: 'none' })
      return
    }
    wx.showModal({
      title: '取消订单',
      editable: true,
      placeholderText: '请填写取消原因（选填）',
      confirmText: '提交',
      success: (res) => {
        if (!res.confirm) return
        const input = res.content === undefined ? '' : res.content.trim()
        const reason = input === '' ? '客户主动取消' : input.slice(0, 200)
        void this.cancel(reason)
      },
    })
  },

  async cancel(reason: string) {
    const cancelKey = this.data.cancelKey === '' ? newIdempotencyKey('cancel') : this.data.cancelKey
    this.setData({ cancelKey, errorMessage: '', requestId: '' })
    try {
      const order = await cancelOrder(this.data.orderNo, reason, cancelKey)
      this.applyOrder(order)
      this.setData({ cancelKey: '' })
      wx.showToast({ title: '订单已取消', icon: 'success' })
    } catch (error) {
      if (isApiError(error) && error.status === 409) {
        this.applyConflict(error.current_status, error.allowed_actions)
        // 状态已经变了，换一把键，避免用旧键重放旧参数。
        this.setData({ cancelKey: '' })
        return
      }
      const view = describeError(error)
      this.setData({ errorMessage: view.message, requestId: view.request_id })
    }
  },

  /** 用 409 顶层的 `current_status` / `allowed_actions` 就地刷新，不整页报错。 */
  applyConflict(currentStatus: string | undefined, allowedActions: string[] | undefined) {
    const status = currentStatus === undefined ? '' : currentStatus
    const actions = allowedActions === undefined ? [] : allowedActions
    this.setData({
      statusText: statusText(status),
      statusTone: customerStatusTone(status),
      canPay: actions.indexOf('pay') >= 0,
      canCancel: actions.indexOf('cancel') >= 0,
      errorMessage: '',
      requestId: '',
    })
    wx.showToast({ title: `订单状态已变为「${statusText(status)}」`, icon: 'none' })
    void this.load()
  },

  async onPay() {
    if (!this.data.canPay || this.data.paying) return
    const payKey = this.data.payKey === '' ? newIdempotencyKey('pay') : this.data.payKey
    this.setData({ paying: true, payKey, errorMessage: '', requestId: '', payHint: '' })
    try {
      const result = await createPayment(this.data.orderNo, payKey)
      if (result.prepay === null) {
        const hint =
          result.payment === null ? '该订单无需在线支付' : `支付单状态：${paymentStatusText(result.payment.status)}`
        this.setData({ payHint: hint })
        await this.load()
        return
      }
      const completed = await invokeWechatPay(result.prepay)
      this.setData({
        payHint: completed ? '支付确认中，请稍后刷新查看订单状态' : '支付未完成，结果确认中，请稍后刷新查看',
      })
      await this.load()
    } catch (error) {
      if (isApiError(error) && error.status === 409) {
        this.applyConflict(error.current_status, error.allowed_actions)
        return
      }
      const view = describeError(error)
      this.setData({ errorMessage: view.message, requestId: view.request_id })
    } finally {
      this.setData({ paying: false })
    }
  },
})
