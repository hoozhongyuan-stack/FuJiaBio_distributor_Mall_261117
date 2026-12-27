/**
 * 客户选择页（可搜索、分页）：拜访打卡 / 跟进记录共用。
 *
 * 数据来源 `GET /admin/customers`（`customer.view` + 本人范围，由后端判定）。
 * 选中后写入一次性选择结果并返回上一页，由调用方消费。
 */

import { CustomerSummary, fetchCustomers } from '../../../../utils/api'
import { writeCustomerPickerSelection } from '../../../../utils/customer'
import { DatasetEvent, InputEvent } from '../../../../utils/events'
import { getReduceMotion } from '../../../../utils/reduceMotion'
import { describeError, isApiError } from '../../../../utils/request'
import { skeletonGateFor, SkeletonHostPage } from '../../../../utils/skeleton'

const PAGE_SIZE = 20

interface CustomerView {
  customer_id: number
  avatar_text: string
  company_name: string
  contact_name: string
  phone: string
}

type PickerData = {
  keyword: string
  keywordActive: boolean
  selectedId: number
  items: CustomerView[]
  page: number
  total: number
  loading: boolean
  loaded: boolean
  finished: boolean
  errorMessage: string
  requestId: string
  forbidden: boolean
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
  }
}

Page({
  data: {
    keyword: '',
    keywordActive: false,
    selectedId: 0,
    items: [],
    page: 0,
    total: 0,
    loading: false,
    loaded: false,
    finished: false,
    errorMessage: '',
    requestId: '',
    forbidden: false,
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
  } as PickerData,

  onLoad(query?: Record<string, string | undefined>) {
    const raw = query === undefined ? '' : query.selected_id ?? ''
    const selectedId = Number(raw)
    this.setData({ selectedId: Number.isFinite(selectedId) && selectedId > 0 ? selectedId : 0 })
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

  clearKeyword() {
    this.setData({ keyword: '', keywordActive: false })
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
      forbidden: false,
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
      if (isApiError(error) && error.status === 403) {
        if (showSkeleton) gate.cancel()
        this.setData({
          forbidden: true,
          loading: false,
          loaded: false,
          skeletonState: showSkeleton ? 'done' : this.data.skeletonState,
        })
        return
      }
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

  onSelect(event: DatasetEvent<{ id: number }>) {
    const customerId = Number(event.currentTarget.dataset.id)
    const customer = this.data.items.find((item) => item.customer_id === customerId)
    if (customer === undefined) return
    writeCustomerPickerSelection({
      customer_id: customer.customer_id,
      company_name: customer.company_name,
      contact_name: customer.contact_name,
      phone: customer.phone,
    })
    wx.navigateBack({
      delta: 1,
      fail: () => {
        wx.redirectTo({ url: '/packages/salesman/pages/home/index' })
      },
    })
  },

  goWorkbench() {
    wx.reLaunch({ url: '/packages/salesman/pages/home/index' })
  },
})
