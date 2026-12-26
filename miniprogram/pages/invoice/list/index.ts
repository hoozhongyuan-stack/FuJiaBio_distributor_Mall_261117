/**
 * 我的发票（MP-P14 / W-08）：
 * - 申请列表：`GET /customers/me/invoice-applications`，支持 `status` 与 `order_no` 筛选（B3/B-05）、分页；
 * - 详情/文件入口按权限占位：后端申请摘要不含发票号/文件字段，详情弹层只展示已有字段并明确提示文件入口未开放；
 * - 空态区分 E1（正常无申请，引导去已完成订单申请开票）与 E2（筛选无结果，清空筛选条件）；
 * - 403 走 E3，8s 超时 E6，离线 E7，骨架/空态/提示条按规范。
 */

import {
  fetchMyInvoiceApplications,
  InvoiceApplication,
} from '../../../utils/api'
import { invoiceApplicationStatusText } from '../../../utils/customer'
import { DatasetEvent, InputEvent } from '../../../utils/events'
import { fenTextOrDash } from '../../../utils/money'
import { getReduceMotion } from '../../../utils/reduceMotion'
import { describeError, isApiError } from '../../../utils/request'
import { skeletonGateFor, SkeletonHostPage } from '../../../utils/skeleton'

const PAGE_SIZE = 20

interface InvoiceRowView {
  application_no: string
  order_no: string
  title_name: string
  tax_no_text: string
  amount_text: string
  available_text: string
  status: string
  status_text: string
  status_tone: string
  reject_reason: string
}

interface InvoiceListData {
  tabs: Array<{ key: string; label: string }>
  activeStatus: string
  orderNo: string
  appliedOrderNo: string
  items: InvoiceRowView[]
  page: number
  total: number
  finished: boolean
  loading: boolean
  loaded: boolean
  loadingMore: boolean
  hasActiveFilters: boolean
  emptyText: string
  forbidden: boolean
  errorMessage: string
  requestId: string
  errorKind: string
  detailVisible: boolean
  detailItem: InvoiceRowView | null
  fileNotice: string
  reduceMotion: boolean
  skeletonState: string
  skeletonSlow: boolean
  timedOut: boolean
}

const TABS = [
  { key: '', label: '全部' },
  { key: 'submitted', label: '已提交' },
  { key: 'accepted', label: '已受理' },
  { key: 'rejected', label: '已驳回' },
  { key: 'issued', label: '已开具' },
]

function emptyTextFor(statusKey: string): string {
  if (statusKey === 'submitted') return '还没有已提交的发票申请'
  if (statusKey === 'accepted') return '还没有已受理的发票申请'
  if (statusKey === 'rejected') return '还没有已驳回的发票申请'
  if (statusKey === 'issued') return '还没有已开具的发票申请'
  return '还没有发票申请'
}

function statusTone(status: string): string {
  if (status === 'issued') return 'completed'
  if (status === 'rejected') return 'exception'
  return 'to-ship'
}

function toRow(application: InvoiceApplication): InvoiceRowView {
  return {
    application_no: application.application_no,
    order_no: application.order_no,
    title_name: application.title_name,
    tax_no_text: application.tax_no === null || application.tax_no === '' ? '—' : application.tax_no,
    amount_text: fenTextOrDash(application.amount_requested_cent),
    available_text: fenTextOrDash(application.available_cent),
    status: application.status,
    status_text: invoiceApplicationStatusText(application.status),
    status_tone: statusTone(application.status),
    reject_reason: application.reject_reason === null ? '' : application.reject_reason,
  }
}

function isOfflineError(error: unknown): boolean {
  return (
    error !== null &&
    typeof error === 'object' &&
    (error as { status?: unknown }).status === 0
  )
}

Page({
  data: {
    tabs: TABS,
    activeStatus: '',
    orderNo: '',
    appliedOrderNo: '',
    items: [],
    page: 0,
    total: 0,
    finished: false,
    loading: true,
    loaded: false,
    loadingMore: false,
    hasActiveFilters: false,
    emptyText: emptyTextFor(''),
    forbidden: false,
    errorMessage: '',
    requestId: '',
    errorKind: '',
    detailVisible: false,
    detailItem: null,
    fileNotice: '发票文件下载入口按权限占位：当前申请摘要不含发票号与文件字段，开票完成后的文件下载将在后续批次接入。',
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
  } as InvoiceListData,

  onLoad(query?: Record<string, string | undefined>) {
    const orderNo = query === undefined || query.order_no === undefined ? '' : query.order_no.trim()
    this.setData({ orderNo, appliedOrderNo: orderNo })
    void this.load(true)
  },

  onShow() {
    this.setData({ reduceMotion: getReduceMotion() })
  },

  onPullDownRefresh() {
    void this.load(true).then(() => wx.stopPullDownRefresh())
  },

  onReachBottom() {
    void this.loadMore()
  },

  onOrderNoInput(event: InputEvent) {
    this.setData({ orderNo: event.detail.value })
  },

  onTabTap(event: DatasetEvent<{ key: string }>) {
    const key = event.currentTarget.dataset.key
    if (key === this.data.activeStatus) return
    this.setData({
      activeStatus: key,
      emptyText: emptyTextFor(key),
      items: [],
      page: 0,
      total: 0,
      finished: false,
      loading: true,
      loaded: false,
      errorMessage: '',
      requestId: '',
      errorKind: '',
      timedOut: false,
    })
    void this.load(true)
  },

  onSearch() {
    this.setData({ appliedOrderNo: this.data.orderNo.trim() })
    void this.reloadFromFirstPage()
  },

  onClearFilters() {
    this.setData({
      activeStatus: '',
      orderNo: '',
      appliedOrderNo: '',
      emptyText: emptyTextFor(''),
    })
    void this.reloadFromFirstPage()
  },

  async reloadFromFirstPage() {
    this.setData({
      items: [],
      page: 0,
      total: 0,
      finished: false,
      loading: true,
      loaded: false,
      errorMessage: '',
      requestId: '',
      errorKind: '',
      timedOut: false,
    })
    await this.load(true)
  },

  async load(reset: boolean) {
    if (!reset && (this.data.loading || this.data.finished)) return
    const page = reset ? 1 : this.data.page + 1
    const showSkeleton = this.data.items.length === 0
    const gate = skeletonGateFor(
      this as unknown as SkeletonHostPage,
      () => {
        this.setData({ loading: false, timedOut: true })
      },
      () => {
        if (this.data.errorMessage === '' && !this.data.forbidden) {
          this.setData({ loading: false, loaded: true })
        } else {
          this.setData({ loading: false })
        }
      },
    )
    if (showSkeleton) {
      gate.start()
    } else {
      gate.cancel()
      this.setData({ skeletonState: 'done' })
    }
    const hasActiveFilters = this.data.activeStatus !== '' || this.data.appliedOrderNo !== ''
    this.setData({
      loading: true,
      timedOut: false,
      skeletonSlow: false,
      forbidden: false,
      errorMessage: '',
      requestId: '',
      errorKind: '',
      hasActiveFilters,
    })
    try {
      const response = await fetchMyInvoiceApplications({
        status: this.data.activeStatus,
        order_no: this.data.appliedOrderNo,
        page,
        page_size: PAGE_SIZE,
      })
      if (showSkeleton && gate.isTimedOut()) return
      const rows = (response.items === undefined ? [] : response.items).map(toRow)
      const merged = reset ? rows : this.data.items.concat(rows)
      this.setData({
        items: merged,
        page,
        total: response.page.total,
        finished: rows.length === 0 || merged.length >= response.page.total,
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
          items: [],
          skeletonState: showSkeleton ? 'done' : this.data.skeletonState,
        })
        return
      }
      const view = describeError(error)
      const errorKind = isOfflineError(error) ? 'offline' : 'failed'
      if (showSkeleton) {
        gate.cancel()
        this.setData({
          loading: false,
          loaded: false,
          skeletonState: 'done',
          errorKind,
          errorMessage: view.message,
          requestId: view.request_id,
        })
      } else {
        this.setData({
          loading: false,
          loaded: true,
          errorKind,
          errorMessage: view.message,
          requestId: view.request_id,
        })
      }
    }
  },

  async loadMore() {
    if (this.data.loading || this.data.loadingMore || this.data.finished) return
    this.setData({ loadingMore: true })
    try {
      const response = await fetchMyInvoiceApplications({
        status: this.data.activeStatus,
        order_no: this.data.appliedOrderNo,
        page: this.data.page + 1,
        page_size: PAGE_SIZE,
      })
      const rows = (response.items === undefined ? [] : response.items).map(toRow)
      const merged = this.data.items.concat(rows)
      this.setData({
        items: merged,
        page: response.page.page,
        total: response.page.total,
        finished: rows.length === 0 || merged.length >= response.page.total,
        loadingMore: false,
      })
    } catch (error) {
      const view = describeError(error)
      this.setData({
        loadingMore: false,
        errorKind: isOfflineError(error) ? 'offline' : 'failed',
        errorMessage: view.message,
        requestId: view.request_id,
      })
    }
  },

  onOpenDetail(event: DatasetEvent<{ no: string }>) {
    const applicationNo = event.currentTarget.dataset.no
    if (applicationNo === undefined || applicationNo === '') return
    const target = this.data.items.find((item) => item.application_no === applicationNo)
    if (target === undefined) return
    this.setData({ detailVisible: true, detailItem: target })
  },

  closeDetail() {
    this.setData({ detailVisible: false })
  },

  noop() {
    // 阻止弹层内容区冒泡
  },

  onFileEntry() {
    wx.showToast({ title: '发票文件下载后续开放', icon: 'none' })
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },

  retry() {
    void this.load(true)
  },

  goOrders() {
    wx.navigateTo({ url: '/pages/order/list/index?status=completed' })
  },

  goHome() {
    wx.switchTab({ url: '/pages/index/index' })
  },
})
