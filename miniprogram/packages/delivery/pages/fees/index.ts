/**
 * 我的配送费：`GET /couriers/me/delivery-fees?month=YYYY-MM`。
 *
 * 展示本月签收单量、配送费、已结/待结与逐单计费依据；M3 只计提不结算，
 * `settled_cent` 恒为 0，结算入口归 M4（置灰提示）。
 */

import { fetchDeliveryFees } from '../../../../utils/api'
import { formatDateTime } from '../../../../utils/format'
import { fenToYuan } from '../../../../utils/money'
import { describeError, isSessionTerminated } from '../../../../utils/request'
import { beginRequest, settleFailure, settleSuccess } from '../../../../utils/requestGuard'

interface FeeItemView {
  task_no: string
  order_no: string
  signed_at_text: string
  fee_text: string
}

interface FeesData {
  month: string
  loading: boolean
  loaded: boolean
  loadSeq: number
  count: number
  totalText: string
  settledText: string
  unsettledText: string
  items: FeeItemView[]
  errorMessage: string
  requestId: string
}

function currentMonth(): string {
  const now = new Date()
  return `${now.getFullYear()}-${(now.getMonth() + 1).toString().padStart(2, '0')}`
}

Page({
  data: {
    month: currentMonth(),
    loading: true,
    loaded: false,
    loadSeq: 0,
    count: 0,
    totalText: '¥0.00',
    settledText: '¥0.00',
    unsettledText: '¥0.00',
    items: [],
    errorMessage: '',
    requestId: '',
  } as FeesData,

  onLoad() {
    void this.load()
  },

  onPullDownRefresh() {
    void this.load().then(() => wx.stopPullDownRefresh())
  },

  onMonthChange(event: WechatMiniprogram.CustomEvent<{ value: string }>) {
    const month = event.detail.value
    if (month === '' || month === this.data.month) return
    this.setData({ month, items: [], loaded: false, errorMessage: '', requestId: '' })
    void this.load()
  },

  async load() {
    const request = beginRequest(this.data.loadSeq)
    this.setData({ loadSeq: request.seq, loading: true, errorMessage: '', requestId: '' })
    try {
      const fees = await fetchDeliveryFees(this.data.month)
      const settled = settleSuccess(request.seq, this.data.loadSeq)
      if (settled === null) return
      this.setData({
        ...settled,
        count: fees.items.length,
        totalText: `¥${fenToYuan(fees.total_cent)}`,
        settledText: `¥${fenToYuan(fees.settled_cent)}`,
        unsettledText: `¥${fenToYuan(fees.total_cent - fees.settled_cent)}`,
        items: fees.items.map((item) => ({
          task_no: item.task_no,
          order_no: item.order_no,
          signed_at_text: formatDateTime(item.signed_at),
          fee_text: `¥${fenToYuan(item.delivery_fee_cent)}`,
        })),
      })
    } catch (error) {
      if (isSessionTerminated(error)) return
      const settled = settleFailure(request.seq, this.data.loadSeq)
      if (settled === null) return
      const view = describeError(error)
      this.setData({ ...settled, errorMessage: view.message, requestId: view.request_id })
    }
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },

  retry() {
    void this.load()
  },

  onSettle() {
    wx.showToast({ title: '结算入口将在 M4 开放', icon: 'none' })
  },
})
