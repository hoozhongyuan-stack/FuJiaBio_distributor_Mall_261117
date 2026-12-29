/**
 * 我的发票（MP-P14 / W-08）：
 * - 申请列表：`GET /customers/me/invoice-applications`，支持 `status` 与 `order_no` 筛选（B3/B-05）、分页；
 * - 发票抬头管理：顶部入口打开弹层，复用 `GET/POST/PUT/DELETE /customers/me/invoice-titles*` 与订单详情抬头表单校验；
 * - 详情与文件：`GET /invoice-applications/{no}`、`GET /invoices/{invoice_no}` 回显发票号/状态/开具日期/红冲，
 *   附件经 `GET /files/{file_id}` 鉴权下载后打开（PDF 用 openDocument，图片回退 previewImage）；
 * - 空态区分 E1（正常无申请，引导去已完成订单申请开票）与 E2（筛选无结果，清空筛选条件）；
 * - 403 走 E3，8s 超时 E6，离线 E7，骨架/空态/提示条按规范；422 字段走 fieldLabel 中文。
 */

import {
  createInvoiceTitle,
  deleteInvoiceTitle,
  downloadInvoiceFile,
  fetchInvoice,
  fetchInvoiceApplication,
  fetchInvoiceTitles,
  fetchMyInvoiceApplications,
  InvoiceApplication,
  InvoiceTitle,
  updateInvoiceTitle,
} from '../../../utils/api'
import {
  fieldLabel,
  invoiceApplicationStatusText,
  invoiceStatusText,
  invoiceTypeText,
  toInvoiceTitleInput,
  validateInvoiceTitleForm,
} from '../../../utils/customer'
import { DatasetEvent, InputEvent } from '../../../utils/events'
import { fenTextOrDash } from '../../../utils/money'
import { getReduceMotion } from '../../../utils/reduceMotion'
import { describeError, isApiError } from '../../../utils/request'
import { skeletonGateFor, SkeletonHostPage } from '../../../utils/skeleton'

const PAGE_SIZE = 20

interface RedFlushRowView {
  red_invoice_no: string
  amount_text: string
  reason: string
}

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
  invoice_no: string
  invoice_status: string | null
  invoice_status_text: string
  issued_date: string
  invoice_file_id: number | null
}

interface TitleView {
  id: number
  title_type: string
  type_text: string
  title_name: string
  tax_no_text: string
  contact_text: string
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
  detailLoading: boolean
  detailError: string
  detailRequestId: string
  invoiceTypeLabel: string
  invoiceAmountText: string
  redFlushedText: string
  fileId: number | null
  canOpenFile: boolean
  openingFile: boolean
  fileError: string
  fileRequestId: string
  redFlushes: RedFlushRowView[]
  fileNotice: string
  titlesVisible: boolean
  titlesLoading: boolean
  titlesLoaded: boolean
  titlesError: string
  titlesRequestId: string
  titles: TitleView[]
  titleFormVisible: boolean
  titleFormMode: 'create' | 'edit'
  editingTitleId: number
  invType: 'company' | 'personal'
  invName: string
  invTax: string
  invContact: string
  titleFieldErrors: Record<string, string>
  titleError: string
  titleRequestId: string
  titleSubmitting: boolean
  deletingTitleId: number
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
    invoice_no: application.invoice_no === null ? '' : application.invoice_no,
    invoice_status: application.invoice_status,
    invoice_status_text: invoiceStatusText(application.invoice_status),
    issued_date: application.issued_date === null ? '' : application.issued_date,
    invoice_file_id: application.invoice_file_id,
  }
}

function unissuedNotice(application: InvoiceApplication): string {
  if (application.status === 'rejected') {
    return '申请已被驳回，不会生成发票文件；可查看驳回原因后重新申请。'
  }
  if (application.status === 'accepted') {
    return '商家已受理，完成开票后可在此查看发票号并下载发票文件。'
  }
  if (application.status === 'issued') {
    return '申请状态为已开具，但发票信息尚未同步完整，请稍后刷新重试。'
  }
  return '申请已提交，商家受理并开具后可在此下载发票文件。'
}

function isPositiveFileId(value: unknown): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value > 0
}

/** 发票 PDF 附件无扩展名时显式按 pdf 打开；图片或 PDF 打开失败回退图片预览。 */
function openInvoiceFilePath(filePath: string): void {
  if (/\.(png|jpe?g|webp)$/i.test(filePath)) {
    wx.previewImage({ urls: [filePath], current: filePath })
    return
  }
  if (typeof wx.openDocument === 'function') {
    wx.openDocument({
      filePath,
      fileType: 'pdf',
      showMenu: true,
      fail: () => wx.previewImage({ urls: [filePath], current: filePath }),
    })
    return
  }
  wx.previewImage({ urls: [filePath], current: filePath })
}

function isOfflineError(error: unknown): boolean {
  return (
    error !== null &&
    typeof error === 'object' &&
    (error as { status?: unknown }).status === 0
  )
}

/** 422 字段错误中文化（订单号/状态等字段走 fieldLabel），其余沿用后端文案。 */
function requestErrorMessage(error: unknown): string {
  if (isApiError(error) && error.status === 422) {
    const details = error.details === undefined ? [] : error.details
    if (details.length > 0) {
      return details.map((item) => `${fieldLabel(item.field)}：${item.reason}`).join('；')
    }
  }
  return describeError(error).message
}

function toTitleView(title: InvoiceTitle): TitleView {
  return {
    id: title.id,
    title_type: title.title_type,
    type_text: title.title_type === 'personal' ? '个人' : '企业',
    title_name: title.title_name,
    tax_no_text:
      title.tax_no === null || title.tax_no === '' ? '未填写税号' : title.tax_no,
    contact_text:
      title.contact_phone === undefined || title.contact_phone === ''
        ? '未填写联系方式'
        : title.contact_phone,
  }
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
    detailLoading: false,
    detailError: '',
    detailRequestId: '',
    invoiceTypeLabel: '',
    invoiceAmountText: '',
    redFlushedText: '',
    fileId: null,
    canOpenFile: false,
    openingFile: false,
    fileError: '',
    fileRequestId: '',
    redFlushes: [],
    fileNotice: '',
    titlesVisible: false,
    titlesLoading: false,
    titlesLoaded: false,
    titlesError: '',
    titlesRequestId: '',
    titles: [],
    titleFormVisible: false,
    titleFormMode: 'create',
    editingTitleId: 0,
    invType: 'company',
    invName: '',
    invTax: '',
    invContact: '',
    titleFieldErrors: {},
    titleError: '',
    titleRequestId: '',
    titleSubmitting: false,
    deletingTitleId: 0,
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
      const message = requestErrorMessage(error)
      const errorKind = isOfflineError(error) ? 'offline' : 'failed'
      if (showSkeleton) {
        gate.cancel()
        this.setData({
          loading: false,
          loaded: false,
          skeletonState: 'done',
          errorKind,
          errorMessage: message,
          requestId: view.request_id,
        })
      } else {
        this.setData({
          loading: false,
          loaded: true,
          errorKind,
          errorMessage: message,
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
        errorMessage: requestErrorMessage(error),
        requestId: view.request_id,
      })
    }
  },

  onOpenDetail(event: DatasetEvent<{ no: string }>) {
    const applicationNo = event.currentTarget.dataset.no
    if (applicationNo === undefined || applicationNo === '') return
    const target = this.data.items.find((item) => item.application_no === applicationNo)
    if (target === undefined) return
    this.setData({
      detailVisible: true,
      detailItem: target,
      detailLoading: true,
      detailError: '',
      detailRequestId: '',
      fileError: '',
      fileRequestId: '',
      fileNotice: '',
      canOpenFile: isPositiveFileId(target.invoice_file_id),
      fileId: target.invoice_file_id,
      invoiceTypeLabel: '',
      invoiceAmountText: '',
      redFlushedText: '',
      redFlushes: [],
    })
    void this.loadDetail(applicationNo)
  },

  async loadDetail(applicationNo: string) {
    if (applicationNo === '') return
    this.setData({ detailLoading: true, detailError: '', detailRequestId: '' })
    let application: InvoiceApplication
    try {
      application = await fetchInvoiceApplication(applicationNo)
    } catch (error) {
      if (!this.data.detailVisible || this.data.detailItem === null || this.data.detailItem.application_no !== applicationNo) return
      const view = describeError(error)
      this.setData({
        detailLoading: false,
        detailError: requestErrorMessage(error),
        detailRequestId: view.request_id,
        fileError: '',
        fileRequestId: '',
      })
      return
    }

    if (!this.data.detailVisible || this.data.detailItem === null || this.data.detailItem.application_no !== applicationNo) return

    let row = toRow(application)
    let fileId: number | null = isPositiveFileId(application.invoice_file_id) ? application.invoice_file_id : null
    let fileNotice = unissuedNotice(application)
    let invoiceTypeLabel = ''
    let invoiceAmountText = ''
    let redFlushedText = ''
    let redFlushes: RedFlushRowView[] = []
    let fileError = ''
    let fileRequestId = ''

    if (application.invoice_no !== null && application.invoice_no !== '') {
      try {
        const invoice = await fetchInvoice(application.invoice_no)
        if (!this.data.detailVisible || this.data.detailItem === null || this.data.detailItem.application_no !== applicationNo) return
        const invoiceFileId = isPositiveFileId(invoice.file_id) ? invoice.file_id : fileId
        fileId = invoiceFileId
        row = {
          ...row,
          invoice_no: invoice.invoice_no,
          invoice_status: invoice.status,
          invoice_status_text: invoiceStatusText(invoice.status),
          issued_date: invoice.issued_date === undefined ? row.issued_date : invoice.issued_date,
          invoice_file_id: fileId,
        }
        invoiceTypeLabel = invoiceTypeText(invoice.invoice_type)
        invoiceAmountText = fenTextOrDash(invoice.amount_cent)
        redFlushedText = fenTextOrDash(invoice.red_flushed_cent)
        redFlushes = (invoice.red_flushes === undefined ? [] : invoice.red_flushes).map((entry) => ({
          red_invoice_no: entry.red_invoice_no,
          amount_text: fenTextOrDash(entry.amount_cent),
          reason: entry.reason,
        }))
        const canDownload = isPositiveFileId(fileId)
        if (canDownload) {
          fileNotice =
            invoice.status === 'fully_red_flushed'
              ? '该发票已全额红冲，原票附件可查看，请结合红冲记录核对。'
              : invoice.status === 'partially_red_flushed'
                ? '该发票存在部分红冲，请结合红冲记录核对金额。'
                : '发票附件经服务端鉴权后打开。'
        } else {
          fileNotice = '已获取发票信息，但附件编号无效，请稍后刷新重试。'
        }
      } catch (error) {
        if (!this.data.detailVisible || this.data.detailItem === null || this.data.detailItem.application_no !== applicationNo) return
        const view = describeError(error)
        fileError = `发票详情加载失败：${requestErrorMessage(error)}`
        fileRequestId = view.request_id
        fileNotice = isPositiveFileId(fileId)
          ? '已回显申请中的发票信息，可直接打开附件或重试发票详情。'
          : '发票详情暂未加载成功，请点击重试。'
      }
    }

    const canOpenFile = isPositiveFileId(fileId)
    this.setData({
      detailLoading: false,
      detailItem: row,
      items: this.data.items.map((item) => (item.application_no === applicationNo ? row : item)),
      invoiceTypeLabel,
      invoiceAmountText,
      redFlushedText,
      redFlushes,
      fileId,
      canOpenFile,
      fileNotice,
      fileError,
      fileRequestId,
    })
  },

  retryDetail() {
    if (this.data.detailItem === null || this.data.detailLoading) return
    void this.loadDetail(this.data.detailItem.application_no)
  },

  copyDetailRequestId() {
    if (this.data.detailRequestId === '') return
    wx.setClipboardData({ data: this.data.detailRequestId })
  },

  copyFileRequestId() {
    if (this.data.fileRequestId === '') return
    wx.setClipboardData({ data: this.data.fileRequestId })
  },

  closeDetail() {
    this.setData({ detailVisible: false })
  },

  noop() {
    // 阻止弹层内容区冒泡
  },

  async onFileEntry() {
    if (this.data.openingFile || this.data.detailLoading) return
    const fileId = this.data.fileId
    if (!this.data.canOpenFile || fileId === null || !isPositiveFileId(fileId)) {
      wx.showToast({ title: '发票尚未开具完成，开具后可下载', icon: 'none' })
      return
    }
    this.setData({ openingFile: true, fileError: '', fileRequestId: '' })
    try {
      const filePath = await downloadInvoiceFile(fileId)
      openInvoiceFilePath(filePath)
    } catch (error) {
      const view = describeError(error)
      const message = view.message === '' ? '发票文件打开失败，请稍后重试' : view.message
      this.setData({ fileError: message, fileRequestId: view.request_id })
      wx.showToast({ title: message, icon: 'none' })
    } finally {
      this.setData({ openingFile: false })
    }
  },

  onOpenTitles() {
    this.setData({
      titlesVisible: true,
      titleFormVisible: false,
      titleFieldErrors: {},
      titleError: '',
      titleRequestId: '',
    })
    if (!this.data.titlesLoaded) {
      void this.loadTitles()
    }
  },

  closeTitles() {
    if (this.data.titleSubmitting || this.data.deletingTitleId !== 0) return
    this.setData({ titlesVisible: false, titleFormVisible: false })
  },

  async loadTitles() {
    this.setData({ titlesLoading: true, titlesError: '', titlesRequestId: '' })
    try {
      const response = await fetchInvoiceTitles()
      const items = response.items === undefined ? [] : response.items
      this.setData({
        titlesLoading: false,
        titlesLoaded: true,
        titles: items.map(toTitleView),
        titlesError: '',
        titlesRequestId: '',
      })
    } catch (error) {
      const view = describeError(error)
      this.setData({
        titlesLoading: false,
        titlesLoaded: false,
        titlesError: requestErrorMessage(error),
        titlesRequestId: view.request_id,
      })
    }
  },

  onStartCreateTitle() {
    this.setData({
      titleFormVisible: true,
      titleFormMode: 'create',
      editingTitleId: 0,
      invType: 'company',
      invName: '',
      invTax: '',
      invContact: '',
      titleFieldErrors: {},
      titleError: '',
      titleRequestId: '',
    })
  },

  onStartEditTitle(event: DatasetEvent<{ id: number }>) {
    const titleId = Number(event.currentTarget.dataset.id)
    const target = this.data.titles.find((item) => item.id === titleId)
    if (target === undefined) return
    this.setData({
      titleFormVisible: true,
      titleFormMode: 'edit',
      editingTitleId: target.id,
      invType: target.title_type === 'personal' ? 'personal' : 'company',
      invName: target.title_name,
      invTax: target.tax_no_text === '未填写税号' ? '' : target.tax_no_text,
      invContact: target.contact_text === '未填写联系方式' ? '' : target.contact_text,
      titleFieldErrors: {},
      titleError: '',
      titleRequestId: '',
    })
  },

  onCancelTitleForm() {
    if (this.data.titleSubmitting) return
    this.setData({ titleFormVisible: false, titleFieldErrors: {}, titleError: '', titleRequestId: '' })
  },

  onTitleTypeTap(event: DatasetEvent<{ type: string }>) {
    const type = event.currentTarget.dataset.type === 'personal' ? 'personal' : 'company'
    this.setData({
      invType: type,
      invTax: type === 'personal' ? '' : this.data.invTax,
      titleFieldErrors: {},
      titleError: '',
    })
  },

  onTitleFieldInput(event: InputEvent & DatasetEvent<{ field: string }>) {
    const field = event.currentTarget.dataset.field
    const value = event.detail.value
    if (field === 'invName') this.setData({ invName: value, titleError: '' })
    if (field === 'invTax') this.setData({ invTax: value, titleError: '' })
    if (field === 'invContact') this.setData({ invContact: value, titleError: '' })
  },

  async onSubmitTitle() {
    if (this.data.titleSubmitting) return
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
      this.setData({
        titleFieldErrors: map,
        titleError: `${fieldLabel(issues[0].field)}：${issues[0].message}`,
      })
      return
    }
    const mode = this.data.titleFormMode
    const editingId = this.data.editingTitleId
    this.setData({
      titleSubmitting: true,
      titleFieldErrors: {},
      titleError: '',
      titleRequestId: '',
    })
    try {
      const payload = toInvoiceTitleInput(input)
      const saved =
        mode === 'edit' && editingId > 0
          ? await updateInvoiceTitle(editingId, payload)
          : await createInvoiceTitle(payload)
      const view = toTitleView(saved)
      const titles =
        mode === 'edit' && editingId > 0
          ? this.data.titles.map((item) => (item.id === editingId ? view : item))
          : this.data.titles.concat([view])
      this.setData({
        titleSubmitting: false,
        titles,
        titlesLoaded: true,
        titleFormVisible: false,
        titleFormMode: 'create',
        editingTitleId: 0,
        invType: 'company',
        invName: '',
        invTax: '',
        invContact: '',
        titleFieldErrors: {},
        titleError: '',
        titleRequestId: '',
      })
      wx.showToast({ title: mode === 'edit' ? '抬头已更新' : '抬头已保存', icon: 'success' })
    } catch (error) {
      const next: Record<string, unknown> = { titleSubmitting: false }
      const view = describeError(error)
      if (isApiError(error) && error.details !== undefined) {
        const map: Record<string, string> = {}
        for (const detail of error.details) map[detail.field] = detail.reason
        next.titleFieldErrors = map
      }
      next.titleError = requestErrorMessage(error)
      next.titleRequestId = view.request_id
      this.setData(next)
    }
  },

  onDeleteTitle(event: DatasetEvent<{ id: number }>) {
    const titleId = Number(event.currentTarget.dataset.id)
    const target = this.data.titles.find((item) => item.id === titleId)
    if (target === undefined || this.data.deletingTitleId !== 0 || this.data.titleSubmitting) return
    wx.showModal({
      title: '删除该发票抬头？',
      content: `${target.title_name}${target.tax_no_text === '未填写税号' ? '' : `（${target.tax_no_text}）`}`,
      confirmText: '确认删除',
      success: (res) => {
        if (res.confirm) void this.deleteTitle(titleId)
      },
    })
  },

  async deleteTitle(titleId: number) {
    if (this.data.deletingTitleId !== 0) return
    this.setData({ deletingTitleId: titleId, titleError: '', titleRequestId: '' })
    try {
      await deleteInvoiceTitle(titleId)
      this.setData({
        deletingTitleId: 0,
        titles: this.data.titles.filter((item) => item.id !== titleId),
        titleFormVisible:
          this.data.titleFormMode === 'edit' && this.data.editingTitleId === titleId
            ? false
            : this.data.titleFormVisible,
        editingTitleId: this.data.editingTitleId === titleId ? 0 : this.data.editingTitleId,
      })
      wx.showToast({ title: '抬头已删除', icon: 'success' })
    } catch (error) {
      const view = describeError(error)
      this.setData({
        deletingTitleId: 0,
        titleError: requestErrorMessage(error),
        titleRequestId: view.request_id,
      })
    }
  },

  retryTitles() {
    void this.loadTitles()
  },

  copyTitleRequestId() {
    if (this.data.titleRequestId === '') return
    wx.setClipboardData({ data: this.data.titleRequestId })
  },

  copyTitlesRequestId() {
    if (this.data.titlesRequestId === '') return
    wx.setClipboardData({ data: this.data.titlesRequestId })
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
