/**
 * 代客下单第一步：选客户。
 *
 * 数据来源 `GET /admin/customers`（`customer.view` + 本人范围，由后端判定）。
 * 选中客户后写入代客范围（`X-Acting-Customer-Id`）并清理上一个客户的价格/地址/券缓存。
 */

import { CustomerSummary, fetchCustomers } from '../../../../../utils/api'
import { DatasetEvent, InputEvent } from '../../../../../utils/events'
import { customerProfileStatusText, paymentMethodText } from '../../../../../utils/format'
import { getReduceMotion } from '../../../../../utils/reduceMotion'
import { describeError } from '../../../../../utils/request'
import {
  clearActingScope,
  getActingCustomerId,
  setActingCustomerId,
  setActingCustomerProfile,
} from '../../../../../utils/session'
import { skeletonGateFor, SkeletonHostPage } from '../../../../../utils/skeleton'

const PAGE_SIZE = 20

interface CustomerView {
  customer_id: number
  avatar_text: string
  company_name: string
  contact_name: string
  phone: string
  status_text: string
  level_name: string
  payment_text: string
}

type CustomersData = {
  keyword: string
  keywordActive: boolean
  items: CustomerView[]
  page: number
  total: number
  loading: boolean
  loaded: boolean
  finished: boolean
  errorMessage: string
  requestId: string
  actingCustomerId: number
  reduceMotion: boolean
  skeletonState: string
  skeletonSlow: boolean
  timedOut: boolean
}

function toView(customer: CustomerSummary): CustomerView {
  return {
    customer_id: customer.customer_id,
    avatar_text: customer.company_name.slice(0, 1),
    company_name: customer.company_name,
    contact_name: customer.contact_name,
    phone: customer.phone,
    status_text: customerProfileStatusText(customer.status),
    level_name: customer.level_name === null ? '' : customer.level_name,
    payment_text: customer.payment_methods.map(paymentMethodText).join(' / '),
  }
}

Page({
  data: {
    keyword: '',
    keywordActive: false,
    items: [],
    page: 0,
    total: 0,
    loading: false,
    loaded: false,
    finished: false,
    errorMessage: '',
    requestId: '',
    actingCustomerId: 0,
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
  } as CustomersData,

  onLoad() {
    const acting = getActingCustomerId()
    this.setData({ actingCustomerId: acting === null ? 0 : acting })
    void this.load(true)
  },

  onShow() {
    this.setData({ reduceMotion: getReduceMotion() })
  },

  onReachBottom() {
    void this.load(false)
  },

  onPullDownRefresh() {
    void this.load(true).then(() => wx.stopPullDownRefresh())
  },

  onKeywordInput(event: InputEvent) {
    const keyword = event.detail.value
    this.setData({ keyword, keywordActive: keyword.trim() !== '' })
  },

  onSearch() {
    void this.load(true)
  },

  async load(reset: boolean) {
    if (this.data.loading) return
    if (!reset && this.data.finished) return
    const page = reset ? 1 : this.data.page + 1
    const showSkeleton = this.data.items.length === 0
    const gate = skeletonGateFor(
      this as unknown as SkeletonHostPage,
      () => {
        // 超时不标记 loaded，下拉重试时仍走骨架。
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
      const response = await fetchCustomers({
        keyword: this.data.keyword.trim(),
        page,
        page_size: PAGE_SIZE,
      })
      if (showSkeleton && gate.isTimedOut()) return
      const rows = response.items.map(toView)
      const items = reset ? rows : this.data.items.concat(rows)
      this.setData({
        items,
        page,
        total: response.page.total,
        loaded: true,
        finished: rows.length === 0 || items.length >= response.page.total,
      })
      if (showSkeleton) {
        gate.finish()
      } else {
        this.setData({ loading: false, loaded: true })
      }
    } catch (error) {
      if (showSkeleton && gate.isTimedOut()) return
      const view = describeError(error)
      this.setData({ loading: false, loaded: true, errorMessage: view.message, requestId: view.request_id })
      if (showSkeleton) gate.finish()
    }
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },

  retry() {
    void this.load(true)
  },

  goExpand() {
    wx.showToast({ title: '拓客入口暂未开放，请联系管理员分配客户', icon: 'none' })
  },

  clearKeyword() {
    this.setData({ keyword: '', keywordActive: false })
    void this.load(true)
  },

  goDetail(event: DatasetEvent<{ id: number }>) {
    const customerId = Number(event.currentTarget.dataset.id)
    if (customerId <= 0) return
    wx.navigateTo({
      url: `/packages/salesman/pages/customer/detail/index?customer_id=${customerId}`,
    })
  },

  onSelect(event: DatasetEvent<{ id: number }>) {
    const customerId = event.currentTarget.dataset.id
    const customer = this.data.items.find((item) => item.customer_id === customerId)
    if (customer === undefined) return

    // 切客户必须先清掉上一个客户的代客范围与所有按客户缓存的报价/地址/券。
    clearActingScope()
    setActingCustomerId(customer.customer_id)
    setActingCustomerProfile({
      customer_id: customer.customer_id,
      company_name: customer.company_name,
      contact_name: customer.contact_name,
      phone: customer.phone,
    })
    wx.navigateTo({ url: '/packages/salesman/pages/assist/cart/index' })
  },
})
