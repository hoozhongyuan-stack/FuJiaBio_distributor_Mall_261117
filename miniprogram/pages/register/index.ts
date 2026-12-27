/**
 * 客户注册 / 采购资格申请页（MP-P07 / W-07）。
 *
 * 状态口径以 `GET /customers/me` 为准：
 * - 404（尚未申请）或 `rejected` → 申请采购资格表单（驳回态回填原资料与驳回原因）；
 * - `pending` → E5「采购账号审核中」+ 查看审核进度（重新拉取状态）；
 * - `disabled` → 停用提示；`approved` → 已通过，去选购；
 * - 非客户身份 403 → E3 提示回「我的」；无令牌 → 去登录。
 *
 * 表单一律按 states-spec §04 不套骨架；写操作只调现有 `POST /customers/applications`。
 */

import {
  CustomerProfile,
  fetchAgreement,
  fetchCustomerProfile,
  submitCustomerApplication,
} from '../../utils/api'
import {
  ApplicationFormInput,
  FieldIssue,
  validateApplicationForm,
} from '../../utils/customer'
import { customerProfileStatusText } from '../../utils/format'
import { InputEvent } from '../../utils/events'
import { getReduceMotion } from '../../utils/reduceMotion'
import { describeError, isApiError } from '../../utils/request'
import { hasToken } from '../../utils/session'

type RegisterState = 'checking' | 'form' | 'pending' | 'disabled' | 'approved' | 'login' | 'forbidden' | 'error'

/** 待提交的邀请 token：分享进入后若需先登录，暂存本地，登录后回到注册页仍能完成归因。 */
const PENDING_INVITE_TOKEN_KEY = 'b2b_pending_invite_token'

function normalizeInviteToken(value: unknown): string {
  if (typeof value !== 'string') return ''
  let text = value.trim()
  if (text === '') return ''
  try {
    text = decodeURIComponent(text).trim()
  } catch {
    // 非法转义时按原文使用
  }
  return text
}

function readStoredInviteToken(): string {
  try {
    return normalizeInviteToken(wx.getStorageSync(PENDING_INVITE_TOKEN_KEY))
  } catch {
    return ''
  }
}

function storeInviteToken(token: string): void {
  try {
    if (token === '') {
      wx.removeStorageSync(PENDING_INVITE_TOKEN_KEY)
    } else {
      wx.setStorageSync(PENDING_INVITE_TOKEN_KEY, token)
    }
  } catch {
    // 本地缓存不可用时仅内存态生效，不阻断注册
  }
}

type RegisterData = {
  state: RegisterState
  profile: CustomerProfile | null
  statusText: string
  rejectReason: string
  companyName: string
  storeShortName: string
  contactName: string
  phone: string
  inviteToken: string
  agreed: boolean
  fieldErrors: Record<string, string>
  errorMessage: string
  requestId: string
  submitting: boolean
  agreementVisible: boolean
  agreementCode: string
  agreementTitle: string
  agreementContent: string
  agreementLoading: boolean
  agreementError: string
  reduceMotion: boolean
}

const initialData: RegisterData = {
  state: 'checking',
  profile: null,
  statusText: '',
  rejectReason: '',
  companyName: '',
  storeShortName: '',
  contactName: '',
  phone: '',
  inviteToken: '',
  agreed: false,
  fieldErrors: {},
  errorMessage: '',
  requestId: '',
  submitting: false,
  agreementVisible: false,
  agreementCode: 'register',
  agreementTitle: '',
  agreementContent: '',
  agreementLoading: false,
  agreementError: '',
  reduceMotion: false,
}

function issuesToMap(issues: FieldIssue[]): Record<string, string> {
  const map: Record<string, string> = {}
  for (const issue of issues) map[issue.field] = issue.message
  return map
}

Page({
  data: initialData as RegisterData,

  onLoad(query?: Record<string, string | undefined>) {
    const fromQuery = normalizeInviteToken(query === undefined ? undefined : query.invite_token)
    if (fromQuery !== '') {
      storeInviteToken(fromQuery)
      this.setData({ inviteToken: fromQuery })
    } else {
      this.setData({ inviteToken: readStoredInviteToken() })
    }
    void this.loadStatus()
  },

  onShow() {
    this.setData({ reduceMotion: getReduceMotion() })
  },

  async loadStatus() {
    this.setData({ reduceMotion: getReduceMotion() })
    if (!hasToken()) {
      this.setData({ state: 'login' })
      return
    }
    this.setData({ state: 'checking', errorMessage: '', requestId: '' })
    try {
      const profile = await fetchCustomerProfile()
      this.applyProfile(profile)
    } catch (error) {
      if (isApiError(error) && error.status === 404) {
        this.setData({
          state: 'form',
          profile: null,
          statusText: customerProfileStatusText(''),
          rejectReason: '',
        })
        return
      }
      if (isApiError(error) && error.status === 403) {
        this.setData({ state: 'forbidden' })
        return
      }
      const view = describeError(error)
      this.setData({ state: 'error', errorMessage: view.message, requestId: view.request_id })
    }
  },

  applyProfile(profile: CustomerProfile) {
    const rejectReason = profile.reject_reason === null ? '' : profile.reject_reason
    // 已有申请/已通过/已停用不再需要待提交邀请；仅驳回可重提时保留。
    if (profile.status !== 'rejected') {
      this.clearInviteToken()
    }
    if (profile.status === 'pending') {
      this.setData({
        state: 'pending',
        profile,
        statusText: customerProfileStatusText(profile.status),
        rejectReason,
        companyName: profile.company_name,
        contactName: profile.contact_name,
        phone: profile.phone,
      })
      return
    }
    if (profile.status === 'disabled') {
      this.setData({
        state: 'disabled',
        profile,
        statusText: customerProfileStatusText(profile.status),
        rejectReason,
      })
      return
    }
    if (profile.status === 'approved') {
      this.setData({
        state: 'approved',
        profile,
        statusText: customerProfileStatusText(profile.status),
        rejectReason,
      })
      return
    }
    // rejected / 其他可重提状态：回填原资料供修改后重新提交。
    this.setData({
      state: 'form',
      profile,
      statusText: customerProfileStatusText(profile.status),
      rejectReason,
      companyName: profile.company_name,
      storeShortName: profile.store_short_name,
      contactName: profile.contact_name,
      phone: profile.phone,
    })
  },

  retry() {
    void this.loadStatus()
  },

  clearInviteToken() {
    storeInviteToken('')
    if (this.data.inviteToken !== '') {
      this.setData({ inviteToken: '' })
    }
  },

  onFieldInput(event: InputEvent & { currentTarget: { dataset: { field?: string } } }) {
    const field = event.currentTarget.dataset.field
    if (field === undefined) return
    const allowed = ['companyName', 'storeShortName', 'contactName', 'phone']
    if (allowed.indexOf(field) < 0) return
    const patch: Record<string, unknown> = { [field]: event.detail.value, errorMessage: '', requestId: '' }
    this.setData(patch)
  },

  onToggleAgree() {
    this.setData({ agreed: !this.data.agreed })
  },

  async openAgreement(event: { currentTarget: { dataset: { code?: string } } }) {
    const code = event.currentTarget.dataset.code === 'privacy' ? 'privacy' : 'register'
    this.setData({
      agreementVisible: true,
      agreementCode: code,
      agreementTitle: code === 'privacy' ? '隐私协议' : '采购注册协议',
      agreementContent: '',
      agreementError: '',
      agreementLoading: true,
    })
    try {
      const agreement = await fetchAgreement(code)
      this.setData({
        agreementLoading: false,
        agreementTitle: agreement.title,
        agreementContent: agreement.content_html,
      })
    } catch (error) {
      const view = describeError(error)
      this.setData({
        agreementLoading: false,
        agreementError: isApiError(error) && error.status === 404 ? '协议暂未发布' : view.message,
      })
    }
  },

  closeAgreement() {
    this.setData({ agreementVisible: false })
  },

  noop() {
    // 阻止弹层内容区冒泡
  },

  async onSubmit() {
    if (this.data.submitting) return
    const form: ApplicationFormInput = {
      company_name: this.data.companyName,
      store_short_name: this.data.storeShortName,
      contact_name: this.data.contactName,
      phone: this.data.phone,
      agreed: this.data.agreed,
    }
    const issues = validateApplicationForm(form)
    if (issues.length > 0) {
      this.setData({ fieldErrors: issuesToMap(issues) })
      wx.showToast({ title: issues[0].message, icon: 'none' })
      return
    }
    this.setData({ submitting: true, fieldErrors: {}, errorMessage: '', requestId: '' })
    try {
      const inviteToken = this.data.inviteToken.trim()
      const result = await submitCustomerApplication({
        company_name: form.company_name.trim(),
        store_short_name: form.store_short_name.trim(),
        contact_name: form.contact_name.trim(),
        phone: form.phone.trim(),
        ...(inviteToken === '' ? {} : { invite_token: inviteToken }),
      })
      this.clearInviteToken()
      const previous = this.data.profile
      const profile: CustomerProfile =
        previous === null
          ? {
              customer_id: result.customer_id,
              status: result.status,
              company_name: form.company_name.trim(),
              store_short_name: form.store_short_name.trim(),
              group_name: '',
              contact_name: form.contact_name.trim(),
              phone: form.phone.trim(),
              level_id: null,
              level_name: null,
              discount_bps: null,
              payment_methods: [],
              reject_reason: null,
            }
          : { ...previous, status: result.status }
      this.setData({ submitting: false, profile })
      wx.showToast({ title: '申请已提交', icon: 'success' })
      this.applyProfile(profile)
    } catch (error) {
      const next: Record<string, unknown> = { submitting: false }
      if (isApiError(error) && error.details !== undefined) {
        const map: Record<string, string> = {}
        for (const detail of error.details) map[detail.field] = detail.reason
        next.fieldErrors = map
      }
      const view = describeError(error)
      next.errorMessage = view.message
      next.requestId = view.request_id
      this.setData(next)
    }
  },

  goLogin() {
    wx.switchTab({ url: '/pages/index/index' })
  },

  goProfile() {
    wx.switchTab({ url: '/pages/profile/index' })
  },

  goCategory() {
    wx.switchTab({ url: '/pages/category/index' })
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },
})
