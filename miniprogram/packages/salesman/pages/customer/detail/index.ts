/**
 * 客户详情（MP-P18 / W-12）：
 * - 资料：`GET /admin/customers/{customer_id}`（档案 + 地址 + 归属变更）；
 * - 编辑资料：`PUT /admin/customers/{customer_id}`（需 `customer.edit`，403 在页内提示）；
 * - 客户订单：`GET /orders?customer_id=`（B3/B-15，分页与空态）；
 * - 拜访/跟进历史：`GET /sales/visits?customer_id=`、`GET /sales/follow-ups?customer_id=`；
 * - 入口：代客下单 / 拜访打卡 / 跟进记录；内部备注 memo 缺后端字段（B-03），页面明确占位不伪造。
 */

import {
  Address,
  CustomerDetail,
  CustomerSummary,
  downloadProofFile,
  fetchCustomerDetail,
  fetchOrders,
  fetchSalesFollowUps,
  fetchSalesVisits,
  OrderSummary,
  SalesFollowUpRecord,
  SalesVisitRecord,
  updateCustomerProfile,
} from '../../../../../utils/api'
import {
  fieldLabel,
  validateCustomerProfileForm,
} from '../../../../../utils/customer'
import { DatasetEvent, InputEvent } from '../../../../../utils/events'
import {
  customerProfileStatusText,
  customerStatusText,
  customerStatusTone,
  formatDateTime,
  paymentMethodText,
} from '../../../../../utils/format'
import { fenTextOrDash } from '../../../../../utils/money'
import { getReduceMotion } from '../../../../../utils/reduceMotion'
import { describeError, isApiError } from '../../../../../utils/request'
import {
  clearActingScope,
  setActingCustomerId,
  setActingCustomerProfile,
} from '../../../../../utils/session'
import { skeletonGateFor, SkeletonHostPage } from '../../../../../utils/skeleton'

interface AddressView {
  address_id: number
  receiver: string
  phone: string
  full_address: string
  is_default: boolean
}

interface OrderView {
  order_no: string
  status_text: string
  status_tone: string
  warehouse_name: string
  payable_text: string
  placed_text: string
  summary_text: string
}

interface FollowUpView {
  follow_up_id: number
  content: string
  created_at_text: string
}

interface VisitView {
  visit_id: number
  checked_in_at_text: string
  address_text: string
  location_text: string
  photo_file_id: number
}

interface FieldErrorView {
  field: string
  label: string
  reason: string
}

interface CustomerDetailData {
  customerId: number
  loading: boolean
  loaded: boolean
  forbidden: boolean
  errorMessage: string
  noticeMessage: string
  requestId: string
  errorKind: string
  companyName: string
  shortName: string
  identityCode: string
  statusText: string
  levelText: string
  contactName: string
  phone: string
  groupName: string
  paymentText: string
  rejectReason: string
  createdText: string
  addresses: AddressView[]
  ownershipCount: number
  editing: boolean
  editCompany: string
  editShort: string
  editGroup: string
  editContact: string
  editPhone: string
  saving: boolean
  saveError: string
  saveRequestId: string
  saveFieldErrors: FieldErrorView[]
  orders: OrderView[]
  ordersPage: number
  ordersTotal: number
  ordersFinished: boolean
  ordersLoading: boolean
  ordersLoaded: boolean
  ordersError: string
  ordersRequestId: string
  followUps: FollowUpView[]
  followUpsLoading: boolean
  followUpsLoaded: boolean
  followUpsError: string
  followUpsRequestId: string
  visits: VisitView[]
  visitsLoading: boolean
  visitsLoaded: boolean
  visitsError: string
  visitsRequestId: string
  reduceMotion: boolean
  skeletonState: string
  skeletonSlow: boolean
  timedOut: boolean
}

const ORDER_PAGE_SIZE = 10

function isOfflineError(error: unknown): boolean {
  return (
    error !== null &&
    typeof error === 'object' &&
    (error as { status?: unknown }).status === 0
  )
}

function toAddress(address: Address): AddressView {
  return {
    address_id: address.address_id,
    receiver: address.receiver,
    phone: address.phone,
    full_address: `${address.province}${address.city}${address.district}${address.detail}`,
    is_default: address.is_default,
  }
}

function summaryOfOrder(order: OrderSummary): string {
  const items = order.items
  if (items !== undefined && items.length > 0) {
    const names = items.slice(0, 2).map((item) => item.product_name)
    const extra = items.length > 2 ? ` 等 ${items.length} 款` : ''
    return `${names.join('、')}${extra}`
  }
  const kindCount = order.item_kind_count ?? 0
  const totalQty = order.total_qty ?? 0
  const parts: string[] = []
  if (kindCount > 0) parts.push(`${kindCount} 款`)
  if (totalQty > 0) parts.push(`${totalQty} 件`)
  return parts.join(' · ')
}

function toOrder(order: OrderSummary): OrderView {
  return {
    order_no: order.order_no,
    status_text: customerStatusText(order.customer_status),
    status_tone: customerStatusTone(order.customer_status),
    warehouse_name: order.warehouse_name,
    payable_text: fenTextOrDash(order.payable_cent),
    placed_text: formatDateTime(order.placed_at),
    summary_text: summaryOfOrder(order),
  }
}

function toFollowUp(item: SalesFollowUpRecord): FollowUpView {
  return {
    follow_up_id: item.follow_up_id,
    content: item.content,
    created_at_text: formatDateTime(item.created_at),
  }
}

function toVisit(item: SalesVisitRecord): VisitView {
  return {
    visit_id: item.visit_id,
    checked_in_at_text: formatDateTime(item.checked_in_at),
    address_text: item.address_text === '' ? '未填写拜访地址' : item.address_text,
    location_text: `纬度 ${item.latitude.toFixed(6)} · 经度 ${item.longitude.toFixed(6)}`,
    photo_file_id: item.photo_file_id,
  }
}

Page({
  data: {
    customerId: 0,
    loading: true,
    loaded: false,
    forbidden: false,
    errorMessage: '',
    noticeMessage: '',
    requestId: '',
    errorKind: '',
    companyName: '',
    shortName: '',
    identityCode: '',
    statusText: '',
    levelText: '',
    contactName: '',
    phone: '',
    groupName: '',
    paymentText: '',
    rejectReason: '',
    createdText: '',
    addresses: [],
    ownershipCount: 0,
    editing: false,
    editCompany: '',
    editShort: '',
    editGroup: '',
    editContact: '',
    editPhone: '',
    saving: false,
    saveError: '',
    saveRequestId: '',
    saveFieldErrors: [],
    orders: [],
    ordersPage: 0,
    ordersTotal: 0,
    ordersFinished: false,
    ordersLoading: false,
    ordersLoaded: false,
    ordersError: '',
    ordersRequestId: '',
    followUps: [],
    followUpsLoading: false,
    followUpsLoaded: false,
    followUpsError: '',
    followUpsRequestId: '',
    visits: [],
    visitsLoading: false,
    visitsLoaded: false,
    visitsError: '',
    visitsRequestId: '',
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
  } as CustomerDetailData,

  onLoad(query?: Record<string, string | undefined>) {
    const customerId = query === undefined ? 0 : Number(query.customer_id ?? '')
    this.setData({ customerId, reduceMotion: getReduceMotion() })
    if (!Number.isFinite(customerId) || customerId <= 0) {
      this.setData({
        loading: false,
        loaded: false,
        forbidden: true,
        skeletonState: 'done',
      })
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

  onReachBottom() {
    void this.loadOrders(false)
  },

  async load() {
    const customerId = this.data.customerId
    const showSkeleton = !this.data.loaded
    const gate = skeletonGateFor(
      this as unknown as SkeletonHostPage,
      () => {
        this.setData({ loading: false, timedOut: true })
      },
      () => {
        if (this.data.errorMessage === '' && !this.data.timedOut && !this.data.forbidden) {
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
    this.setData({
      loading: true,
      timedOut: false,
      skeletonSlow: false,
      forbidden: false,
      errorMessage: '',
      noticeMessage: '',
      requestId: '',
      errorKind: '',
    })
    try {
      const detail = await fetchCustomerDetail(customerId)
      if (showSkeleton && gate.isTimedOut()) return
      if (customerId !== this.data.customerId) return
      this.applyDetail(detail)
      if (showSkeleton) {
        gate.finish()
      } else {
        this.setData({ loading: false, loaded: true })
      }
      await Promise.all([
        this.loadOrders(true),
        this.loadFollowUps(),
        this.loadVisits(),
      ])
    } catch (error) {
      if (showSkeleton && gate.isTimedOut()) return
      if (isApiError(error) && (error.status === 403 || error.status === 404)) {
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
          noticeMessage: view.message,
          requestId: view.request_id,
        })
      }
    }
  },

  applyDetail(detail: CustomerDetail) {
    this.setData({
      companyName: detail.company_name,
      shortName: detail.store_short_name,
      identityCode: detail.identity_code,
      statusText: customerProfileStatusText(detail.status),
      levelText: detail.level_name === null || detail.level_name === '' ? '未定级' : detail.level_name,
      contactName: detail.contact_name,
      phone: detail.phone,
      groupName: detail.group_name,
      paymentText: detail.payment_methods.map(paymentMethodText).join(' / '),
      rejectReason: detail.reject_reason === null ? '' : detail.reject_reason,
      createdText: formatDateTime(detail.created_at),
      addresses: detail.addresses.map(toAddress),
      ownershipCount: detail.ownership_changes.length,
    })
  },

  async loadOrders(reset: boolean) {
    if (this.data.ordersLoading) return
    if (!reset && this.data.ordersFinished) return
    const customerId = this.data.customerId
    const page = reset ? 1 : this.data.ordersPage + 1
    this.setData({ ordersLoading: true, ordersError: '', ordersRequestId: '' })
    try {
      const response = await fetchOrders({
        customer_id: customerId,
        page,
        page_size: ORDER_PAGE_SIZE,
      })
      if (customerId !== this.data.customerId) return
      const rows = (response.items === undefined ? [] : response.items).map(toOrder)
      const merged = reset ? rows : this.data.orders.concat(rows)
      const total = response.page.total
      this.setData({
        orders: merged,
        ordersPage: page,
        ordersTotal: total,
        ordersFinished: rows.length === 0 || merged.length >= total,
        ordersLoading: false,
        ordersLoaded: true,
        ordersError: '',
        ordersRequestId: '',
      })
    } catch (error) {
      if (customerId !== this.data.customerId) return
      const view = describeError(error)
      this.setData({
        ordersLoading: false,
        ordersLoaded: false,
        ordersError: isApiError(error) && error.status === 403 ? '无权查看该客户订单' : view.message,
        ordersRequestId: view.request_id,
      })
    }
  },

  async loadFollowUps() {
    const customerId = this.data.customerId
    this.setData({ followUpsLoading: true, followUpsError: '', followUpsRequestId: '' })
    try {
      const response = await fetchSalesFollowUps({ customer_id: customerId, limit: 20 })
      if (customerId !== this.data.customerId) return
      this.setData({
        followUps: (response.items === undefined ? [] : response.items).map(toFollowUp),
        followUpsLoading: false,
        followUpsLoaded: true,
      })
    } catch (error) {
      if (customerId !== this.data.customerId) return
      const view = describeError(error)
      this.setData({
        followUpsLoading: false,
        followUpsLoaded: false,
        followUpsError: view.message,
        followUpsRequestId: view.request_id,
      })
    }
  },

  async loadVisits() {
    const customerId = this.data.customerId
    this.setData({ visitsLoading: true, visitsError: '', visitsRequestId: '' })
    try {
      const response = await fetchSalesVisits({ customer_id: customerId, limit: 20 })
      if (customerId !== this.data.customerId) return
      this.setData({
        visits: (response.items === undefined ? [] : response.items).map(toVisit),
        visitsLoading: false,
        visitsLoaded: true,
      })
    } catch (error) {
      if (customerId !== this.data.customerId) return
      const view = describeError(error)
      this.setData({
        visitsLoading: false,
        visitsLoaded: false,
        visitsError: view.message,
        visitsRequestId: view.request_id,
      })
    }
  },

  onStartEdit() {
    this.setData({
      editing: true,
      editCompany: this.data.companyName,
      editShort: this.data.shortName,
      editGroup: this.data.groupName,
      editContact: this.data.contactName,
      editPhone: this.data.phone,
      saveError: '',
      saveRequestId: '',
      saveFieldErrors: [],
    })
  },

  onCancelEdit() {
    if (this.data.saving) return
    this.setData({ editing: false, saveError: '', saveRequestId: '', saveFieldErrors: [] })
  },

  onEditInput(event: InputEvent & DatasetEvent<{ field: string }>) {
    const field = event.currentTarget.dataset.field
    const value = event.detail.value
    if (field === 'company_name') this.setData({ editCompany: value, saveError: '' })
    else if (field === 'store_short_name') this.setData({ editShort: value, saveError: '' })
    else if (field === 'group_name') this.setData({ editGroup: value, saveError: '' })
    else if (field === 'contact_name') this.setData({ editContact: value, saveError: '' })
    else if (field === 'phone') this.setData({ editPhone: value, saveError: '' })
  },

  async onSaveEdit() {
    if (this.data.saving) return
    const input = {
      company_name: this.data.editCompany,
      store_short_name: this.data.editShort,
      group_name: this.data.editGroup,
      contact_name: this.data.editContact,
      phone: this.data.editPhone,
    }
    const issues = validateCustomerProfileForm(input)
    if (issues.length > 0) {
      this.setData({
        saveError: '请检查表单填写',
        saveFieldErrors: issues.map((item) => ({
          field: item.field,
          label: fieldLabel(item.field),
          reason: item.message,
        })),
      })
      return
    }
    this.setData({ saving: true, saveError: '', saveRequestId: '', saveFieldErrors: [] })
    try {
      const updated: CustomerSummary = await updateCustomerProfile(this.data.customerId, input)
      this.setData({
        saving: false,
        editing: false,
        companyName: updated.company_name,
        shortName: updated.store_short_name,
        groupName: updated.group_name === undefined ? this.data.groupName : updated.group_name,
        contactName: updated.contact_name,
        phone: updated.phone,
        statusText: customerProfileStatusText(updated.status),
        levelText:
          updated.level_name === null || updated.level_name === ''
            ? '未定级'
            : updated.level_name,
      })
      wx.showToast({ title: '客户资料已保存', icon: 'success' })
    } catch (error) {
      if (isApiError(error) && error.status === 422) {
        const details = error.details === undefined ? [] : error.details
        const fieldErrors = details.map((item) => ({
          field: item.field,
          label: fieldLabel(item.field),
          reason: item.reason,
        }))
        this.setData({
          saving: false,
          saveError: fieldErrors.length === 0 ? error.message : '请检查表单填写',
          saveRequestId: error.request_id,
          saveFieldErrors: fieldErrors,
        })
        return
      }
      if (isApiError(error) && error.status === 403) {
        const view = describeError(error)
        this.setData({
          saving: false,
          saveError: '当前账号没有编辑客户资料的权限',
          saveRequestId: view.request_id,
        })
        wx.showToast({ title: '当前账号没有编辑客户资料的权限', icon: 'none' })
        return
      }
      const view = describeError(error)
      this.setData({
        saving: false,
        saveError: view.message,
        saveRequestId: view.request_id,
      })
    }
  },

  onAssist() {
    if (this.data.customerId <= 0) return
    clearActingScope()
    setActingCustomerId(this.data.customerId)
    setActingCustomerProfile({
      customer_id: this.data.customerId,
      company_name: this.data.companyName,
      contact_name: this.data.contactName,
      phone: this.data.phone,
    })
    wx.navigateTo({ url: '/packages/salesman/pages/assist/cart/index' })
  },

  goVisit() {
    wx.navigateTo({
      url: `/packages/salesman/pages/visit/index?customer_id=${this.data.customerId}`,
    })
  },

  goFollowUp() {
    wx.navigateTo({
      url: `/packages/salesman/pages/follow-up/index?customer_id=${this.data.customerId}`,
    })
  },

  goOrderDetail(event: DatasetEvent<{ no: string }>) {
    const orderNo = event.currentTarget.dataset.no
    if (orderNo === undefined || orderNo === '') return
    wx.navigateTo({
      url: `/pages/order/detail/index?orderNo=${encodeURIComponent(orderNo)}&source=staff`,
    })
  },

  loadMoreOrders() {
    void this.loadOrders(false)
  },

  retryOrders() {
    void this.loadOrders(true)
  },

  retryFollowUps() {
    void this.loadFollowUps()
  },

  retryVisits() {
    void this.loadVisits()
  },

  onPreviewVisitPhoto(event: DatasetEvent<{ id: number }>) {
    const fileId = Number(event.currentTarget.dataset.id)
    if (fileId <= 0) return
    void this.previewVisitPhoto(fileId)
  },

  async previewVisitPhoto(fileId: number) {
    try {
      const path = await downloadProofFile(fileId)
      wx.previewImage({ urls: [path], current: path })
    } catch (error) {
      wx.showToast({ title: describeError(error).message, icon: 'none' })
    }
  },

  copyRequestId() {
    const requestId = this.data.requestId || this.data.saveRequestId
    if (requestId === '') return
    wx.setClipboardData({ data: requestId })
  },

  retry() {
    if (this.data.customerId <= 0) return
    void this.load()
  },

  goBack() {
    wx.navigateBack({
      fail: () => {
        wx.redirectTo({ url: '/packages/salesman/pages/assist/customers/index' })
      },
    })
  },
})
