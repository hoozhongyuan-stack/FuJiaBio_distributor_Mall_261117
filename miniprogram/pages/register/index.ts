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
  miniLogin,
  resolveInvite,
  submitCustomerApplication,
} from '../../utils/api'
import {
  ApplicationFormInput,
  FieldIssue,
  fieldLabel,
  validateApplicationForm,
} from '../../utils/customer'
import { isDevMockSession } from '../../utils/devMock'
import { customerProfileStatusText } from '../../utils/format'
import { InputEvent } from '../../utils/events'
import { getReduceMotion } from '../../utils/reduceMotion'
import { describeError, isApiError } from '../../utils/request'
import {
  clearActingScope,
  clearDevMockToken,
  getDevMockToken,
  getIdentityKind,
  getToken,
  hasToken,
  setToken,
} from '../../utils/session'

type RegisterState = 'checking' | 'form' | 'pending' | 'disabled' | 'approved' | 'login' | 'forbidden' | 'error'

/**
 * 待提交邀请：与入口会话上下文绑定（guest 或当前登录账号指纹）。
 * 退出登录/切换账号/非客户 403/不可重提状态/取消邀请时清除。
 */
const PENDING_INVITE_STORAGE_KEY = 'b2b_pending_invite'
const MAX_INVITE_TOKEN_LENGTH = 128
const INVITE_TOKEN_TOO_LONG = '邀请信息超过 128 个字符，无法使用，请清除后继续'

function inviteTokenLength(token: string): number {
  return Array.from(token).length
}

function isInviteTokenTooLong(token: string): boolean {
  return inviteTokenLength(token) > MAX_INVITE_TOKEN_LENGTH
}

interface PendingInviteRecord {
  token: string
  context: string
}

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

/** 会话上下文指纹：不落明文登录令牌，仅用于判断是否同一入口会话/账号。 */
function sessionInviteContext(): string {
  if (!hasToken()) return 'guest'
  const raw = getToken() || getDevMockToken()
  let hash = 2166136261
  for (let index = 0; index < raw.length; index += 1) {
    hash ^= raw.charCodeAt(index)
    hash = Math.imul(hash, 16777619) >>> 0
  }
  return `${getIdentityKind() || 'unknown'}:${hash.toString(16)}`
}

function clearPendingInvite(): void {
  try {
    wx.removeStorageSync(PENDING_INVITE_STORAGE_KEY)
  } catch {
    // 本地缓存不可用时忽略
  }
}

function readPendingInvite(): string {
  try {
    const stored = wx.getStorageSync(PENDING_INVITE_STORAGE_KEY)
    if (stored === null || typeof stored !== 'object') return ''
    const record = stored as Partial<PendingInviteRecord>
    const token = normalizeInviteToken(record.token)
    if (token === '' || record.context !== sessionInviteContext() || isInviteTokenTooLong(token)) {
      clearPendingInvite()
      return ''
    }
    return token
  } catch {
    clearPendingInvite()
    return ''
  }
}

function writePendingInvite(token: string): void {
  const normalized = normalizeInviteToken(token)
  if (normalized === '' || isInviteTokenTooLong(normalized)) {
    clearPendingInvite()
    return
  }
  try {
    wx.setStorageSync(PENDING_INVITE_STORAGE_KEY, {
      token: normalized,
      context: sessionInviteContext(),
    })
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
  inviteSource: string
  inviteSourceLoading: boolean
  inviteConfirmed: boolean
  inviteError: string
  attributionNeutralHint: string
  loginPhone: string
  loggingIn: boolean
  loginError: string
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
  inviteSource: '',
  inviteSourceLoading: false,
  inviteConfirmed: false,
  inviteError: '',
  attributionNeutralHint: '',
  loginPhone: '',
  loggingIn: false,
  loginError: '',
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
      if (isInviteTokenTooLong(fromQuery)) {
        this.setData({
          inviteToken: fromQuery,
          inviteSource: '',
          inviteSourceLoading: false,
          inviteConfirmed: false,
          inviteError: INVITE_TOKEN_TOO_LONG,
        })
        clearPendingInvite()
      } else {
        this.setData({
          inviteToken: fromQuery,
          inviteSource: '',
          inviteSourceLoading: false,
          inviteConfirmed: false,
          inviteError: '',
        })
        writePendingInvite(fromQuery)
        void this.resolveInviteSource(fromQuery)
      }
    } else {
      const stored = readPendingInvite()
      if (stored !== '') {
        this.setData({
          inviteToken: stored,
          inviteSource: '',
          inviteSourceLoading: false,
          inviteConfirmed: false,
          inviteError: '',
        })
        void this.resolveInviteSource(stored)
      }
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
        this.clearInviteToken()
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
    clearPendingInvite()
    if (
      this.data.inviteToken !== '' ||
      this.data.inviteSource !== '' ||
      this.data.inviteConfirmed ||
      this.data.inviteSourceLoading ||
      this.data.inviteError !== '' ||
      this.data.attributionNeutralHint !== ''
    ) {
      this.setData({
        inviteToken: '',
        inviteSource: '',
        inviteSourceLoading: false,
        inviteConfirmed: false,
        inviteError: '',
        attributionNeutralHint: '',
      })
    }
  },

  /** 清除无效邀请信息后继续普通申请。 */
  onClearInviteAndContinue() {
    this.clearInviteToken()
    const fieldErrors = { ...this.data.fieldErrors }
    delete fieldErrors.invite_token
    this.setData({ fieldErrors, errorMessage: '', requestId: '' })
    wx.showToast({ title: '已清除邀请信息', icon: 'none' })
  },

  async resolveInviteSource(token: string) {
    if (isInviteTokenTooLong(token)) {
      this.setData({
        inviteSource: '',
        inviteSourceLoading: false,
        inviteError: INVITE_TOKEN_TOO_LONG,
        attributionNeutralHint: '',
      })
      return
    }
    this.setData({
      inviteSource: '正在确认邀请来源…',
      inviteSourceLoading: true,
      inviteError: '',
      attributionNeutralHint: '',
    })
    try {
      const resolution = await resolveInvite(token)
      if (this.data.inviteToken !== token) return
      const name =
        typeof resolution.salesperson_name === 'string' ? resolution.salesperson_name.trim() : ''
      // B-2：resolve 成功但 attributable===false（来源业务员当前不可归因，如停用/非业务员）时，
      // 显示中性提示，不展示具体停用原因、不阻断提交；仍可带邀请提交。
      const attributionNeutralHint =
        resolution.attributable === false
          ? '该邀请来源当前不可归因，提交后可能不会分配业务员'
          : ''
      this.setData({
        inviteSource: name === '' ? '来自业务员的邀请' : `来自业务员「${name}」的邀请`,
        inviteSourceLoading: false,
        attributionNeutralHint,
      })
    } catch (error) {
      if (this.data.inviteToken !== token) return
      if (isApiError(error) && error.status === 404) {
        // 邀请不存在/已停用/已过期：清理暂存，按普通申请继续。
        this.clearInviteToken()
        return
      }
      // 网络/其他失败：保留 token 并用中性文案，用户可确认或取消；清掉上一次的不可归因提示。
      this.setData({
        inviteSource: '来自业务员的邀请',
        inviteSourceLoading: false,
        attributionNeutralHint: '',
      })
    }
  },

  onToggleInviteConfirm() {
    if (this.data.inviteToken === '') return
    this.setData({ inviteConfirmed: !this.data.inviteConfirmed })
  },

  onCancelInvite() {
    if (this.data.inviteToken === '') return
    this.clearInviteToken()
    wx.showToast({ title: '已取消邀请归因', icon: 'none' })
  },

  onLoginPhoneInput(event: InputEvent) {
    this.setData({ loginPhone: event.detail.value, loginError: '' })
  },

  /** 页内登录：登录后留在注册页并继续查询档案/提交申请，不再用 switchTab 销毁本页。 */
  async onLoginSubmit() {
    if (this.data.loggingIn) return
    const phone = this.data.loginPhone.trim()
    if (!/^\d{6,20}$/.test(phone)) {
      wx.showToast({ title: '请输入正确的手机号', icon: 'none' })
      return
    }
    this.setData({ loggingIn: true, loginError: '', requestId: '' })
    try {
      const result = await miniLogin(phone)
      if (!isDevMockSession()) {
        clearDevMockToken()
        setToken(result.token)
      }
      clearActingScope()
      // 入口上下文从 guest 绑定到新登录账号，邀请 token 继续保留给本人注册。
      if (this.data.inviteToken !== '') {
        writePendingInvite(this.data.inviteToken)
      }
      this.setData({ loggingIn: false, loginPhone: '' })
      await this.loadStatus()
    } catch (error) {
      const view = describeError(error)
      this.setData({
        loggingIn: false,
        loginError: view.message,
        requestId: view.request_id,
      })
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
    const inviteToken = this.data.inviteToken.trim()
    const useInvite = inviteToken !== '' && this.data.inviteConfirmed
    if (inviteToken !== '' && isInviteTokenTooLong(inviteToken)) {
      this.setData({
        inviteError: INVITE_TOKEN_TOO_LONG,
        fieldErrors: { ...this.data.fieldErrors, invite_token: INVITE_TOKEN_TOO_LONG },
        errorMessage: '',
        requestId: '',
      })
      wx.showToast({ title: INVITE_TOKEN_TOO_LONG, icon: 'none' })
      return
    }
    this.setData({ submitting: true, fieldErrors: {}, errorMessage: '', requestId: '', inviteError: '' })
    try {
      const result = await submitCustomerApplication({
        company_name: form.company_name.trim(),
        store_short_name: form.store_short_name.trim(),
        contact_name: form.contact_name.trim(),
        phone: form.phone.trim(),
        ...(useInvite ? { invite_token: inviteToken } : {}),
      })
      // D10（B-SEC-1）：attribution_applied 语义为「邀请归属已生效」。
      // attributed/reassigned/kept_existing 均为 true（含改派与原归属命中）。
      // false 分两种（判定必须在 clearInviteToken 清掉 hint 之前，否则丢失中性提示上下文）：
      //   - resolve 阶段已显示中性 hint（邀请本身不可归因，如 inactive_salesperson）：
      //     提示「邀请来源当前不可归因」，不带「已记录」字样；
      //   - resolve 正常（hint 为空）但提交时 false = state_not_eligible（超时幂等重试，
      //     库内既有归属已生效）：不提示「归属未生效」，按申请成功走。
      // invalid_token 在 resolve 404 时已 clearInviteToken，useInvite 为 false，不进此分支。
      const attributionNeutralHint = this.data.attributionNeutralHint
      if (
        useInvite &&
        inviteToken !== '' &&
        result.attribution_applied === false &&
        attributionNeutralHint !== ''
      ) {
        wx.showToast({ title: '申请已提交，邀请来源当前不可归因', icon: 'none' })
      } else {
        wx.showToast({ title: '申请已提交', icon: 'success' })
      }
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
      this.applyProfile(profile)
    } catch (error) {
      const next: Record<string, unknown> = { submitting: false }
      let inviteError = ''
      let onlyInviteError = false
      if (isApiError(error) && error.details !== undefined) {
        const map: Record<string, string> = {}
        for (const detail of error.details) {
          map[detail.field] = detail.reason
          if (detail.field === 'invite_token') {
            inviteError = `${fieldLabel('invite_token')}：${detail.reason}`
          }
        }
        next.fieldErrors = map
        onlyInviteError =
          inviteError !== '' && Object.keys(map).every((field) => field === 'invite_token')
      }
      if (inviteError !== '') {
        next.inviteError = inviteError
        next.inviteConfirmed = false
      }
      const view = describeError(error)
      next.errorMessage = onlyInviteError ? '' : view.message
      next.requestId = view.request_id
      this.setData(next)
    }
  },

  goProfile() {
    wx.switchTab({ url: '/pages/profile/index' })
  },

  goIndex() {
    wx.switchTab({ url: '/pages/index/index' })
  },

  goCategory() {
    wx.switchTab({ url: '/pages/category/index' })
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },
})
