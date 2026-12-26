/**
 * 订单详情：概要、商品、券、金额、收货信息、时间线（倒序），以及未支付时的取消/支付。
 *
 * 409 不整页报错：按后端**顶层** `current_status` 与 `allowed_actions` 就地刷新按钮与状态，
 * 再回查一次详情把时间线补齐。
 */

import {
  applyInvoice,
  cancelOrder,
  createInvoiceTitle,
  createPayment,
  fetchInvoiceTitles,
  fetchMyAfterSales,
  fetchMyInvoiceApplications,
  fetchOrder,
  InvoiceApplication,
  InvoiceTitle,
  Order,
} from '../../../utils/api'
import {
  afterSaleEntryHint,
  afterSaleStatusText,
  canApplyAfterSale,
} from '../../../utils/aftersale'
import {
  invoiceApplicationStatusText,
  parseInvoiceAmount,
  toInvoiceTitleInput,
  validateInvoiceTitleForm,
} from '../../../utils/customer'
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
import { fenTextOrDash, fenToYuan } from '../../../utils/money'
import { invokeWechatPay } from '../../../utils/payment'
import { getReduceMotion } from '../../../utils/reduceMotion'
import { describeError, isApiError, newIdempotencyKey } from '../../../utils/request'
import { getIdentityKind } from '../../../utils/session'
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
  remarkText: string
  afterSaleNo: string
  afterSaleStatusText: string
  afterSaleStatusTone: string
  invoiceApplicationNo: string
  invoiceStatusText: string
  invoiceAmountText: string
  invoiceTitleLabel: string
  invoiceRejectReason: string
  invoiceVisible: boolean
  invoiceDetailView: boolean
  invoiceLoading: boolean
  invoiceTitles: Array<{ id: number; label: string; selected: boolean }>
  selectedTitleId: number
  invoiceNewMode: boolean
  invType: string
  invName: string
  invTax: string
  invContact: string
  invoiceFieldErrors: Record<string, string>
  invoiceError: string
  invoiceRequestId: string
  invoiceSubmitting: boolean
  invoiceCreating: boolean
  invoiceKey: string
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
  /** 员工/业务员跨身份查看订单：按登录身份判定只读，不信任 query 来源标记。 */
  staffReadOnly: boolean
}

/** 按已登录身份判定员工只读；会话模块缺失/未识别身份时按客户流程处理（兼容测试桩）。 */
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
    remarkText: '无',
    afterSaleNo: '',
    afterSaleStatusText: '',
    afterSaleStatusTone: 'cancelled',
    invoiceApplicationNo: '',
    invoiceStatusText: '',
    invoiceAmountText: '—',
    invoiceTitleLabel: '',
    invoiceRejectReason: '',
    invoiceVisible: false,
    invoiceDetailView: false,
    invoiceLoading: false,
    invoiceTitles: [],
    selectedTitleId: 0,
    invoiceNewMode: false,
    invType: 'company',
    invName: '',
    invTax: '',
    invContact: '',
    invoiceFieldErrors: {},
    invoiceError: '',
    invoiceRequestId: '',
    invoiceSubmitting: false,
    invoiceCreating: false,
    invoiceKey: '',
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
    staffReadOnly: false,
  } as DetailData,

  onLoad(query: Record<string, string | undefined>) {
    const orderNo = query.orderNo === undefined ? '' : query.orderNo
    // 只读口径以登录身份为准：业务员/员工/配送员等非客户身份一律只读；query 的 source=staff 仅作入口标记。
    const staffReadOnly = isStaffViewer()
    this.setData({ orderNo, staffReadOnly })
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
      if (!this.data.staffReadOnly) {
        void this.loadRelated()
      }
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
      // 入口条件与后端客户自助分支同口径：已签收完成且未过售后时限；员工只读模式一律关闭。
      canApplyAfterSale: !this.data.staffReadOnly && canApplyAfterSale(order, new Date()),
      afterSaleHint: this.data.staffReadOnly ? '' : afterSaleEntryHint(order, new Date()),
      timeline,
      remarkText:
        order.remark === null || order.remark === undefined || order.remark.trim() === ''
          ? '无'
          : order.remark.trim(),
      canPay:
        !this.data.staffReadOnly &&
        order.payment_method === 'online' &&
        (actions.indexOf('pay') >= 0 || order.status === 'pending_payment'),
      canCancel:
        !this.data.staffReadOnly &&
        (actions.indexOf('cancel') >= 0 || order.status === 'pending_payment'),
      actionHint: this.data.staffReadOnly
        ? ''
        : order.status === 'pending_payment'
          ? ''
          : '已出库订单不能取消，如需取消请联系业务员',
    })
  },

  /** 补充展示：售后编号/状态回显 + 发票申请摘要（不阻塞订单主信息）。 */
  async loadRelated() {
    await Promise.all([this.loadAfterSaleInfo(), this.loadInvoiceInfo()])
  },

  async loadAfterSaleInfo() {
    try {
      const response = await fetchMyAfterSales({ order_no: this.data.orderNo, page: 1, page_size: 5 })
      const items = response.items === undefined ? [] : response.items
      // 与发票路径一致：按 order_no 精确匹配当前订单，避免拿到其它订单的售后单
      const latest = items.find((item) => item.order_no === this.data.orderNo) ?? null
      if (latest === null) {
        this.setData({ afterSaleNo: '', afterSaleStatusText: '', afterSaleStatusTone: 'cancelled' })
        return
      }
      this.setData({
        afterSaleNo: latest.after_sale_no,
        afterSaleStatusText: afterSaleStatusText(latest.status),
        afterSaleStatusTone: latest.status === 'refunded' ? 'completed' : latest.status === 'rejected' ? 'exception' : 'delivering',
      })
    } catch {
      // 售后信息只做补充回显，失败不影响订单详情
    }
  },

  async loadInvoiceInfo() {
    try {
      const response = await fetchMyInvoiceApplications({
        order_no: this.data.orderNo,
        page: 1,
        page_size: 50,
      })
      const items = response.items === undefined ? [] : response.items
      this.applyInvoiceApplication(items.find((item) => item.order_no === this.data.orderNo) ?? null)
    } catch {
      // 发票摘要只做补充回显，失败不影响订单详情
    }
  },

  applyInvoiceApplication(application: InvoiceApplication | null) {
    if (application === null) {
      this.setData({
        invoiceApplicationNo: '',
        invoiceStatusText: '',
        invoiceAmountText: '—',
        invoiceTitleLabel: '',
        invoiceRejectReason: '',
      })
      return
    }
    this.setData({
      invoiceApplicationNo: application.application_no,
      invoiceStatusText: invoiceApplicationStatusText(application.status),
      invoiceAmountText: fenTextOrDash(application.amount_requested_cent),
      invoiceTitleLabel: `${application.title_name}${application.tax_no === null ? '' : `（${application.tax_no}）`}`,
      invoiceRejectReason: application.reject_reason === null ? '' : application.reject_reason,
    })
  },

  /** 完成订单「申请发票」入口（W-10）：已申请则看申请详情，未申请则选/建抬头并提交。 */
  async onOpenInvoice() {
    if (this.data.staffReadOnly) {
      wx.showToast({ title: '业务员只读，不能代客户申请开票', icon: 'none' })
      return
    }
    const order = this.data.order
    if (order === null) return
    if (order.status !== 'completed') {
      wx.showToast({ title: '订单签收完成后才能申请开票', icon: 'none' })
      return
    }
    if (this.data.invoiceApplicationNo !== '') {
      this.setData({
        invoiceVisible: true,
        invoiceDetailView: true,
        invoiceError: '',
        invoiceRequestId: '',
      })
      return
    }
    this.setData({
      invoiceVisible: true,
      invoiceDetailView: false,
      invoiceLoading: true,
      invoiceError: '',
      invoiceRequestId: '',
      invoiceFieldErrors: {},
      invoiceTitles: [],
      selectedTitleId: 0,
      invoiceNewMode: false,
      invType: 'company',
      invName: '',
      invTax: '',
      invContact: '',
    })
    try {
      const response = await fetchInvoiceTitles()
      const titles: InvoiceTitle[] = response.items === undefined ? [] : response.items
      const views = titles.map((title) => ({
        id: title.id,
        label: `${title.title_name}${title.tax_no === null || title.tax_no === '' ? '' : `（${title.tax_no}）`}`,
        selected: title.id === (titles[0] === undefined ? 0 : titles[0].id),
      }))
      this.setData({
        invoiceLoading: false,
        invoiceTitles: views,
        selectedTitleId: titles[0] === undefined ? 0 : titles[0].id,
        invoiceNewMode: titles.length === 0,
      })
    } catch (error) {
      const view = describeError(error)
      this.setData({
        invoiceLoading: false,
        invoiceNewMode: true,
        invoiceError: view.message,
        invoiceRequestId: view.request_id,
      })
    }
  },

  closeInvoice() {
    if (this.data.invoiceSubmitting || this.data.invoiceCreating) return
    this.setData({ invoiceVisible: false })
  },

  noop() {
    // 阻止弹层内容区冒泡
  },

  onSelectInvoiceTitle(event: { currentTarget: { dataset: { id?: number } } }) {
    const id = Number(event.currentTarget.dataset.id)
    if (id <= 0) return
    this.setData({
      selectedTitleId: id,
      // 申请参数（title_id）变化：换新幂等键
      invoiceKey: '',
      invoiceTitles: this.data.invoiceTitles.map((item) => ({ ...item, selected: item.id === id })),
    })
  },

  copyInvoiceRequestId() {
    if (this.data.invoiceRequestId === '') return
    wx.setClipboardData({ data: this.data.invoiceRequestId })
  },

  onShowNewTitle() {
    this.setData({ invoiceNewMode: true, invoiceFieldErrors: {}, invoiceError: '' })
  },

  onCancelNewTitle() {
    if (this.data.invoiceTitles.length === 0) return
    this.setData({ invoiceNewMode: false, invoiceFieldErrors: {}, invoiceError: '' })
  },

  onInvTypeTap(event: { currentTarget: { dataset: { type?: string } } }) {
    const type = event.currentTarget.dataset.type === 'personal' ? 'personal' : 'company'
    this.setData({ invType: type, invTax: type === 'personal' ? '' : this.data.invTax, invoiceFieldErrors: {} })
  },

  onInvFieldInput(event: { detail: { value: string }; currentTarget: { dataset: { field?: string } } }) {
    const field = event.currentTarget.dataset.field
    if (field === 'invName') this.setData({ invName: event.detail.value, invoiceError: '' })
    if (field === 'invTax') this.setData({ invTax: event.detail.value, invoiceError: '' })
    if (field === 'invContact') this.setData({ invContact: event.detail.value, invoiceError: '' })
  },

  async onSubmitNewTitle() {
    if (this.data.invoiceCreating) return
    const input = {
      title_type: this.data.invType === 'personal' ? ('personal' as const) : ('company' as const),
      title_name: this.data.invName,
      tax_no: this.data.invTax,
      contact_phone: this.data.invContact,
    }
    const issues = validateInvoiceTitleForm(input)
    if (issues.length > 0) {
      const map: Record<string, string> = {}
      for (const issue of issues) map[issue.field] = issue.message
      this.setData({ invoiceFieldErrors: map })
      wx.showToast({ title: issues[0].message, icon: 'none' })
      return
    }
    this.setData({ invoiceCreating: true, invoiceFieldErrors: {}, invoiceError: '', invoiceRequestId: '' })
    try {
      const created = await createInvoiceTitle(toInvoiceTitleInput(input))
      const label = `${created.title_name}${created.tax_no === null || created.tax_no === '' ? '' : `（${created.tax_no}）`}`
      const titles = this.data.invoiceTitles
        .map((item) => ({ ...item, selected: false }))
        .concat([{ id: created.id, label, selected: true }])
      this.setData({
        invoiceCreating: false,
        invoiceTitles: titles,
        selectedTitleId: created.id,
        invoiceNewMode: false,
        invoiceKey: '',
        invName: '',
        invTax: '',
        invContact: '',
        invType: 'company',
      })
      wx.showToast({ title: '抬头已保存', icon: 'success' })
    } catch (error) {
      const next: Record<string, unknown> = { invoiceCreating: false }
      if (isApiError(error) && error.details !== undefined) {
        const map: Record<string, string> = {}
        for (const detail of error.details) map[detail.field] = detail.reason
        next.invoiceFieldErrors = map
      }
      const view = describeError(error)
      next.invoiceError = view.message
      next.invoiceRequestId = view.request_id
      this.setData(next)
    }
  },

  async onSubmitInvoice() {
    if (this.data.invoiceSubmitting) return
    const order = this.data.order
    if (order === null) return
    if (this.data.selectedTitleId <= 0) {
      wx.showToast({ title: '请先选择或新增发票抬头', icon: 'none' })
      return
    }
    const amount = parseInvoiceAmount(fenToYuan(order.payable_cent))
    if (amount.cent === null) {
      wx.showToast({ title: amount.error, icon: 'none' })
      return
    }
    const key = this.data.invoiceKey === '' ? newIdempotencyKey('invoice') : this.data.invoiceKey
    this.setData({
      invoiceSubmitting: true,
      invoiceKey: key,
      invoiceFieldErrors: {},
      invoiceError: '',
      invoiceRequestId: '',
    })
    try {
      const application = await applyInvoice(order.order_no, this.data.selectedTitleId, amount.cent, key)
      this.setData({ invoiceSubmitting: false, invoiceKey: '', invoiceVisible: false })
      this.applyInvoiceApplication(application)
      wx.showToast({ title: '已提交开票申请', icon: 'success' })
    } catch (error) {
      // 失败保留幂等键：网络重试复用首次键；仅 409（状态/参数冲突）或参数变化时换键
      const next: Record<string, unknown> = { invoiceSubmitting: false }
      if (isApiError(error) && error.status === 409) {
        next.invoiceKey = ''
      }
      if (isApiError(error) && error.details !== undefined) {
        const map: Record<string, string> = {}
        for (const detail of error.details) map[detail.field] = detail.reason
        next.invoiceFieldErrors = map
      }
      const view = describeError(error)
      next.invoiceError = view.message
      next.invoiceRequestId = view.request_id
      this.setData(next)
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

  onApplyAfterSale() {
    if (this.data.staffReadOnly) {
      wx.showToast({ title: '业务员只读，不能代客户申请售后', icon: 'none' })
      return
    }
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
    if (this.data.staffReadOnly) {
      wx.showToast({ title: '业务员只读模式下不进入客户售后列表', icon: 'none' })
      return
    }
    if (this.data.orderNo === '') return
    wx.navigateTo({
      url: `/packages/aftersale/pages/home/index?order_no=${encodeURIComponent(this.data.orderNo)}`,
    })
  },

  /** 取消订单：弹窗收集原因；同一次取消重试复用同一把幂等键。 */
  onCancel() {
    if (this.data.staffReadOnly) {
      wx.showToast({ title: '业务员只读，不能代客户取消订单', icon: 'none' })
      return
    }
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
    if (this.data.staffReadOnly) {
      wx.showToast({ title: '业务员只读，不能代客户支付', icon: 'none' })
      return
    }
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
