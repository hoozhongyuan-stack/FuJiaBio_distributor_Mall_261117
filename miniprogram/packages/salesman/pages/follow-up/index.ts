/**
 * 跟进记录（MP-P22 / W-13）：客户下拉 + 文字跟进（≤500 字）+ 历史跟进。
 *
 * 端点：`GET /admin/customers/{id}`（指定客户水合）、`POST /sales/follow-ups`、`GET /sales/follow-ups?customer_id=`；
 * 客户选择走 `customer-picker` 页。表单页按规范不铺骨架；整页 E6/E7、无权限 E3、历史空态 E1 齐备；422 走 fieldLabel 中文字段。
 */

import {
  createSalesFollowUp,
  fetchCustomerDetail,
  fetchSalesFollowUps,
  SalesFollowUpRecord,
} from '../../../../utils/api'
import {
  fieldLabel,
  isSafePositiveInt,
  takeCustomerPickerSelection,
} from '../../../../utils/customer'
import { InputEvent } from '../../../../utils/events'
import { formatDateTime } from '../../../../utils/format'
import { getReduceMotion } from '../../../../utils/reduceMotion'
import { describeError, isApiError } from '../../../../utils/request'

interface HistoryView {
  follow_up_id: number
  content: string
  created_at_text: string
}

interface FieldErrorView {
  field: string
  label: string
  reason: string
}

interface FollowUpData {
  preferredCustomerId: number
  selectedCustomerId: number
  selectedLabel: string
  selectedContact: string
  customerError: string
  content: string
  contentLength: number
  submitting: boolean
  history: HistoryView[]
  historyLoading: boolean
  historyLoaded: boolean
  historyError: string
  historyRequestId: string
  loading: boolean
  loadError: string
  errorKind: string
  requestId: string
  errorMessage: string
  fieldErrors: FieldErrorView[]
  forbidden: boolean
  reduceMotion: boolean
}

const MAX_CONTENT = 500

function isOfflineError(error: unknown): boolean {
  return (
    error !== null &&
    typeof error === 'object' &&
    (error as { status?: unknown }).status === 0
  )
}

function toHistory(item: SalesFollowUpRecord): HistoryView {
  return {
    follow_up_id: item.follow_up_id,
    content: item.content,
    created_at_text: formatDateTime(item.created_at),
  }
}

Page({
  data: {
    preferredCustomerId: 0,
    selectedCustomerId: 0,
    selectedLabel: '',
    selectedContact: '',
    customerError: '',
    content: '',
    contentLength: 0,
    submitting: false,
    history: [],
    historyLoading: false,
    historyLoaded: false,
    historyError: '',
    historyRequestId: '',
    loading: true,
    loadError: '',
    errorKind: '',
    requestId: '',
    errorMessage: '',
    fieldErrors: [],
    forbidden: false,
    reduceMotion: false,
  } as FollowUpData,

  onLoad(query?: Record<string, string | undefined>) {
    this.setData({ reduceMotion: getReduceMotion() })
    const raw = query === undefined ? '' : query.customer_id ?? ''
    const preferred = Number(raw)
    void this.load(isSafePositiveInt(preferred) ? preferred : 0)
  },

  onShow() {
    this.setData({ reduceMotion: getReduceMotion() })
    // 先消费选择结果再处理 loading 守卫：避免水合未完成返回时选择滞留到下一次 onShow。
    const selection = takeCustomerPickerSelection('follow-up')
    if (selection !== null) {
      void this.load(selection.customer_id)
      return
    }
    if (this.data.loading) return
  },

  onPullDownRefresh() {
    void this.reload().then(() => wx.stopPullDownRefresh())
  },

  async reload() {
    const preferred =
      this.data.selectedCustomerId > 0
        ? this.data.selectedCustomerId
        : this.data.preferredCustomerId
    await this.load(preferred)
  },

  async load(preferredCustomerId: number) {
    const targetId = isSafePositiveInt(preferredCustomerId) ? preferredCustomerId : 0
    this.setData({
      loading: true,
      preferredCustomerId: targetId,
      selectedCustomerId: 0,
      selectedLabel: '',
      selectedContact: '',
      customerError: '',
      loadError: '',
      errorKind: '',
      requestId: '',
      forbidden: false,
      errorMessage: '',
      fieldErrors: [],
      history: [],
      historyLoading: false,
      historyLoaded: false,
      historyError: '',
      historyRequestId: '',
    })
    if (targetId === 0) {
      this.setData({ loading: false })
      return
    }
    const requestedId = targetId
    try {
      const detail = await fetchCustomerDetail(requestedId)
      if (this.data.preferredCustomerId !== requestedId) return
      this.setData({
        loading: false,
        selectedCustomerId: detail.customer_id,
        selectedLabel: detail.company_name,
        selectedContact: `${detail.contact_name} · ${detail.phone}`,
        customerError: '',
        history: [],
        historyLoaded: false,
      })
      await this.loadHistory()
    } catch (error) {
      if (this.data.preferredCustomerId !== requestedId) return
      if (isApiError(error) && error.status === 403) {
        this.setData({ forbidden: true, loading: false })
        return
      }
      if (isApiError(error) && error.status === 404) {
        this.setData({
          loading: false,
          selectedCustomerId: 0,
          selectedLabel: '',
          selectedContact: '',
          customerError: '指定的客户不存在或不在你的客户范围，请重新选择客户',
        })
        return
      }
      const view = describeError(error)
      this.setData({
        loading: false,
        errorKind: isOfflineError(error) ? 'offline' : 'failed',
        loadError: view.message,
        requestId: view.request_id,
      })
    }
  },

  goCustomerPicker() {
    // 体验补丁：客户卡水合期间禁用选择（加载中不跳选择器）。
    if (this.data.loading) return
    wx.navigateTo({
      url: `/packages/salesman/pages/customer-picker/index?selected_id=${this.data.selectedCustomerId}&source=follow-up`,
    })
  },

  async loadHistory() {
    const customerId = this.data.selectedCustomerId
    if (customerId <= 0) {
      this.setData({ history: [], historyLoaded: true, historyLoading: false })
      return
    }
    this.setData({ historyLoading: true, historyError: '', historyRequestId: '' })
    try {
      const response = await fetchSalesFollowUps({ customer_id: customerId, limit: 50 })
      if (customerId !== this.data.selectedCustomerId) return
      this.setData({
        history: (response.items === undefined ? [] : response.items).map(toHistory),
        historyLoading: false,
        historyLoaded: true,
        historyError: '',
        historyRequestId: '',
      })
    } catch (error) {
      if (customerId !== this.data.selectedCustomerId) return
      const view = describeError(error)
      this.setData({
        historyLoading: false,
        historyLoaded: false,
        historyError: view.message,
        historyRequestId: view.request_id,
      })
    }
  },

  onContentInput(event: InputEvent) {
    const content = event.detail.value
    this.setData({ content, contentLength: content.length, errorMessage: '' })
  },

  async onSubmit() {
    if (this.data.submitting) return
    // 体验补丁：客户卡水合期间禁用提交。
    if (this.data.loading) return
    if (this.data.selectedCustomerId <= 0) {
      this.setData({
        errorMessage: '请选择跟进客户',
        fieldErrors: [{ field: 'customer_id', label: fieldLabel('customer_id'), reason: '请选择跟进客户' }],
      })
      return
    }
    const content = this.data.content.trim()
    if (content === '') {
      this.setData({
        errorMessage: '请填写跟进内容',
        fieldErrors: [{ field: 'content', label: fieldLabel('content'), reason: '请填写跟进内容' }],
      })
      return
    }
    if (content.length > MAX_CONTENT) {
      this.setData({
        errorMessage: '跟进内容不能超过 500 字',
        fieldErrors: [
          { field: 'content', label: fieldLabel('content'), reason: '跟进内容不能超过 500 字' },
        ],
      })
      return
    }
    this.setData({ submitting: true, errorMessage: '', requestId: '', fieldErrors: [] })
    try {
      await createSalesFollowUp(this.data.selectedCustomerId, content)
      this.setData({ submitting: false, content: '', contentLength: 0 })
      wx.showToast({ title: '跟进记录已保存', icon: 'success' })
      await this.loadHistory()
    } catch (error) {
      if (isApiError(error) && error.status === 422) {
        const details = error.details === undefined ? [] : error.details
        const fieldErrors = details.map((item) => ({
          field: item.field,
          label: fieldLabel(item.field),
          reason: item.reason,
        }))
        this.setData({
          submitting: false,
          errorMessage: fieldErrors.length === 0 ? error.message : '请检查表单填写',
          requestId: error.request_id,
          fieldErrors,
        })
        return
      }
      const view = describeError(error)
      this.setData({
        submitting: false,
        errorMessage: error instanceof Error && isApiError(error) && error.status === 403
          ? '当前身份不能保存跟进记录'
          : view.message,
        requestId: view.request_id,
      })
      if (isApiError(error) && error.status === 403) {
        wx.showToast({ title: '当前身份不能保存跟进记录', icon: 'none' })
      }
    }
  },

  retry() {
    void this.reload()
  },

  retryHistory() {
    void this.loadHistory()
  },

  copyRequestId() {
    const requestId = this.data.requestId || this.data.historyRequestId
    if (requestId === '') return
    wx.setClipboardData({ data: requestId })
  },

  goWorkbench() {
    wx.reLaunch({ url: '/packages/salesman/pages/home/index' })
  },
})
