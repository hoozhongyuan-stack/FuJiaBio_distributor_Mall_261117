/**
 * 客户选择页（可搜索、分页）：拜访打卡 / 跟进记录共用。
 *
 * 数据来源 `GET /admin/customers`（`customer.view` + 本人范围，由后端判定）。
 * 选中后只回传 `customer_id`（带会话指纹/来源页/短时效），由调用方经详情接口水合展示字段。
 */

import { CustomerSummary, fetchCustomers } from '../../../../utils/api'
import {
  CustomerPickerSource,
  clearCustomerPickerSelection,
  isSafePositiveInt,
  writeCustomerPickerSelection,
} from '../../../../utils/customer'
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
  committedKeyword: string
  keywordActive: boolean
  selectedId: number
  source: CustomerPickerSource | ''
  selecting: boolean
  items: CustomerView[]
  page: number
  total: number
  loading: boolean
  loaded: boolean
  finished: boolean
  errorMessage: string
  requestId: string
  forbidden: boolean
  requestSeq: number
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

function normalizeSource(value: unknown): CustomerPickerSource | '' {
  if (value === 'visit') return 'visit'
  if (value === 'follow-up') return 'follow-up'
  return ''
}

Page({
  data: {
    keyword: '',
    committedKeyword: '',
    keywordActive: false,
    selectedId: 0,
    source: '',
    selecting: false,
    items: [],
    page: 0,
    total: 0,
    loading: false,
    loaded: false,
    finished: false,
    errorMessage: '',
    requestId: '',
    forbidden: false,
    requestSeq: 0,
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
  } as PickerData,

  onLoad(query?: Record<string, string | undefined>) {
    const raw = query === undefined ? '' : query.selected_id ?? ''
    const selected = Number(raw)
    this.setData({
      selectedId: isSafePositiveInt(selected) ? selected : 0,
      source: normalizeSource(query === undefined ? undefined : query.source),
    })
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
    this.setData({ keyword: event.detail.value })
  },

  /** 搜索只提交输入框关键词；分页始终按已提交关键词请求，避免未搜索的新词混入。 */
  onSearch() {
    const committedKeyword = this.data.keyword.trim()
    this.setData({ committedKeyword, keywordActive: committedKeyword !== '' })
    void this.load(true)
  },

  /** P-SAL-P2-6：清空搜索关键词并复位结果/分页（reset 起始，finished 随之复位）。 */
  clearKeyword() {
    this.setData({ keyword: '', committedKeyword: '', keywordActive: false })
    void this.load(true)
  },

  async load(reset: boolean) {
    if (!reset && (this.data.loading || this.data.finished)) return
    const seq = this.data.requestSeq + 1
    const page = reset ? 1 : this.data.page + 1
    const keyword = this.data.committedKeyword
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
      requestSeq: seq,
      loading: true,
      timedOut: false,
      skeletonSlow: false,
      forbidden: false,
      errorMessage: '',
      requestId: '',
      // reset 起始（搜索/清空/下拉刷新）先复位 finished，避免上一轮末页态阻断新一轮分页。
      finished: reset ? false : this.data.finished,
    })
    try {
      const response = await fetchCustomers({ keyword, page, page_size: PAGE_SIZE })
      if (seq !== this.data.requestSeq) return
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
      if (seq !== this.data.requestSeq) return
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
    if (this.data.selecting) return
    const customerId = Number(event.currentTarget.dataset.id)
    const customer = this.data.items.find((item) => item.customer_id === customerId)
    if (customer === undefined || !isSafePositiveInt(customerId)) return
    const source = this.data.source
    if (source === '') return
    this.setData({ selecting: true, selectedId: customerId })
    writeCustomerPickerSelection(customerId, source)
    wx.navigateBack({
      delta: 1,
      fail: () => {
        clearCustomerPickerSelection()
        // 体验补丁：redirectTo 失败时复位 selecting，避免导航锁残留导致无法再次选择。
        wx.redirectTo({
          url: '/packages/salesman/pages/home/index',
          fail: () => {
            this.setData({ selecting: false })
          },
        })
      },
    })
  },

  goWorkbench() {
    wx.reLaunch({ url: '/packages/salesman/pages/home/index' })
  },
})
