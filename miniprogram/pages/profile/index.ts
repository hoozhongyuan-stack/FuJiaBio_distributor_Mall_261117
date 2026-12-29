/**
 * 我的（MP-P06 / W-06）：客户档案头部 + 我的订单快捷 + 单一功能区列表
 * （券/地址/发票/售后/活动首页/消息中心/客服/协议）+ 客服中心（`GET /shop-info` 公开配置）
 * + 协议预览（MP-M10）+ 退出登录。
 *
 * 状态：
 * - 未登录：E4 引导（立即登录）；
 * - `GET /customers/me` 404 或 pending/rejected/disabled：展示对应状态与注册页入口；
 * - 非客户身份 403：E3，按身份给工作台入口；
 * - 我的发票入口进入 `pages/invoice/list`（MP-B2 / W-08）。
 */

import {
  AgreementCode,
  CustomerProfile,
  fetchAgreement,
  fetchCustomerProfile,
  fetchShopInfo,
  ShopInfo,
} from '../../utils/api'
import { DEV_MOCK_NOTICE, isDevMockSession } from '../../utils/devMock'
import { customerProfileStatusText, identityKindText } from '../../utils/format'
import { getReduceMotion } from '../../utils/reduceMotion'
import { describeError, isApiError } from '../../utils/request'
import {
  clearActingScope,
  clearToken,
  getActingCustomerId,
  getIdentityKind,
  hasToken,
} from '../../utils/session'
import { skeletonGateFor, SkeletonHostPage } from '../../utils/skeleton'
import { setCartBadge, syncTabBar } from '../../utils/tabbar'

type ProfileData = {
  loading: boolean
  loaded: boolean
  timedOut: boolean
  skeletonState: string
  skeletonSlow: boolean
  reduceMotion: boolean
  loggedIn: boolean
  devMock: boolean
  devMockNotice: string
  errorMessage: string
  noticeMessage: string
  requestId: string
  forbidden: boolean
  forbiddenKind: string
  forbiddenKindText: string
  noProfile: boolean
  profile: CustomerProfile | null
  approved: boolean
  acting: boolean
  companyName: string
  contactName: string
  phone: string
  levelText: string
  statusText: string
  rejectReason: string
  serviceVisible: boolean
  serviceLoading: boolean
  serviceError: string
  serviceShopName: string
  serviceBusinessHours: string
  servicePhone: string
  serviceServiceNote: string
  serviceCanCall: boolean
  agreementVisible: boolean
  agreementCode: AgreementCode
  agreementTitle: string
  agreementContent: string
  agreementLoading: boolean
  agreementError: string
}

const initialData: ProfileData = {
  loading: true,
  loaded: false,
  timedOut: false,
  skeletonState: 'loading',
  skeletonSlow: false,
  reduceMotion: false,
  loggedIn: true,
  devMock: false,
  devMockNotice: DEV_MOCK_NOTICE,
  errorMessage: '',
  noticeMessage: '',
  requestId: '',
  forbidden: false,
  forbiddenKind: '',
  forbiddenKindText: '',
  noProfile: false,
  profile: null,
  approved: false,
  acting: false,
  companyName: '',
  contactName: '',
  phone: '',
  levelText: '',
  statusText: '',
  rejectReason: '',
  serviceVisible: false,
  serviceLoading: false,
  serviceError: '',
  serviceShopName: '',
  serviceBusinessHours: '',
  servicePhone: '',
  serviceServiceNote: '',
  serviceCanCall: false,
  agreementVisible: false,
  agreementCode: 'register',
  agreementTitle: '采购注册协议',
  agreementContent: '',
  agreementLoading: false,
  agreementError: '',
}

function trimField(value: unknown): string {
  return typeof value === 'string' ? value.trim() : ''
}

/** 仅判断接口返回的号码是否可拨打；拨打号码一律取接口值，前端不内置任何电话。 */
function isDialablePhone(phone: string): boolean {
  if (phone === '') return false
  if (!/^[0-9+\-() ]+$/.test(phone)) return false
  return phone.replace(/[^0-9]/g, '').length >= 3
}

let serviceLoadSeq = 0

Page({
  data: initialData as ProfileData,

  onShow() {
    this.setData({
      reduceMotion: getReduceMotion(),
      devMock: isDevMockSession(),
      acting: getActingCustomerId() !== null,
    })
    syncTabBar(this, 3)
    void this.load()
  },

  async onPullDownRefresh() {
    await this.load()
    wx.stopPullDownRefresh()
  },

  async load() {
    if (!hasToken()) {
      this.setData({
        loading: false,
        loaded: true,
        loggedIn: false,
        skeletonState: 'done',
        timedOut: false,
        skeletonSlow: false,
        errorMessage: '',
        noticeMessage: '',
        forbidden: false,
        noProfile: false,
        approved: false,
        profile: null,
      })
      return
    }
    const showSkeleton = !this.data.loaded
    const gate = skeletonGateFor(
      this as unknown as SkeletonHostPage,
      () => {
        this.setData({ loading: false, timedOut: true })
      },
      () => {
        this.setData({ loading: false, loaded: true })
      },
    )
    if (showSkeleton) gate.start()
    this.setData({
      loading: true,
      loggedIn: true,
      timedOut: false,
      skeletonSlow: false,
      errorMessage: '',
      noticeMessage: '',
      requestId: '',
      forbidden: false,
      noProfile: false,
    })
    try {
      const profile = await fetchCustomerProfile()
      if (showSkeleton && gate.isTimedOut()) return
      this.applyProfile(profile)
      if (showSkeleton) {
        gate.finish()
      } else {
        this.setData({ loading: false, loaded: true })
      }
    } catch (error) {
      if (showSkeleton && gate.isTimedOut()) return
      if (isApiError(error) && error.status === 404) {
        this.setData({ noProfile: true, profile: null, approved: false, loading: false, loaded: true })
        if (showSkeleton) gate.finish()
        return
      }
      if (isApiError(error) && error.status === 403) {
        const kind = getIdentityKind()
        this.setData({
          forbidden: true,
          forbiddenKind: kind,
          forbiddenKindText: kind === '' ? '当前' : identityKindText(kind),
          profile: null,
          approved: false,
          loading: false,
          loaded: true,
        })
        if (showSkeleton) gate.finish()
        return
      }
      const view = describeError(error)
      if (showSkeleton) {
        this.setData({ errorMessage: view.message, requestId: view.request_id })
        gate.finish()
      } else {
        this.setData({ loading: false, loaded: true, noticeMessage: view.message })
      }
    }
  },

  applyProfile(profile: CustomerProfile) {
    const rejectReason = profile.reject_reason === null ? '' : profile.reject_reason
    this.setData({
      profile,
      approved: profile.status === 'approved',
      companyName: profile.company_name,
      contactName: profile.contact_name,
      phone: profile.phone,
      levelText:
        profile.level_name === null || profile.level_name === ''
          ? '未定级'
          : profile.level_name,
      statusText: customerProfileStatusText(profile.status),
      rejectReason,
    })
  },

  retry() {
    void this.load()
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },

  goLogin() {
    wx.switchTab({ url: '/pages/index/index' })
  },

  goRegister() {
    wx.navigateTo({ url: '/pages/register/index' })
  },

  goOrders(event?: { currentTarget?: { dataset?: { status?: string } } }) {
    const status =
      event !== undefined && event.currentTarget !== undefined && event.currentTarget.dataset !== undefined
        ? event.currentTarget.dataset.status
        : ''
    const suffix = status === undefined || status === '' ? '' : `?status=${status}`
    wx.navigateTo({ url: `/pages/order/list/index${suffix}` })
  },

  goCoupons() {
    wx.navigateTo({ url: '/pages/coupon/list/index' })
  },

  goAddressList() {
    wx.navigateTo({ url: '/pages/address/list/index' })
  },

  goAfterSales() {
    wx.navigateTo({ url: '/packages/aftersale/pages/home/index' })
  },

  goMarketing() {
    wx.navigateTo({ url: '/pages/marketing/home/index' })
  },

  goNotifications() {
    wx.navigateTo({ url: '/pages/notifications/index' })
  },

  goInvoice() {
    wx.navigateTo({ url: '/pages/invoice/list/index' })
  },

  onServiceTap() {
    this.setData({ serviceVisible: true })
    void this.loadShopInfo()
  },

  retryShopInfo() {
    void this.loadShopInfo()
  },

  async loadShopInfo() {
    serviceLoadSeq += 1
    const seq = serviceLoadSeq
    this.setData({ serviceLoading: true, serviceError: '' })
    try {
      const info = await fetchShopInfo()
      if (seq !== serviceLoadSeq) return
      this.applyShopInfo(info)
      this.setData({ serviceLoading: false, serviceError: '' })
    } catch (error) {
      if (seq !== serviceLoadSeq) return
      const view = describeError(error)
      this.setData({
        serviceLoading: false,
        serviceError: view.message,
        serviceShopName: '',
        serviceBusinessHours: '',
        servicePhone: '',
        serviceServiceNote: '',
        serviceCanCall: false,
      })
    }
  },

  applyShopInfo(info: ShopInfo) {
    const phone = trimField(info.service_phone)
    this.setData({
      serviceShopName: trimField(info.shop_name),
      serviceBusinessHours: trimField(info.business_hours),
      servicePhone: phone,
      serviceServiceNote: trimField(info.service_note),
      serviceCanCall: isDialablePhone(phone),
    })
  },

  onCallService() {
    const phoneNumber = this.data.servicePhone
    if (!this.data.serviceCanCall || phoneNumber === '') return
    wx.makePhoneCall({
      phoneNumber,
      fail: (error) => {
        const message = typeof error.errMsg === 'string' ? error.errMsg : ''
        if (message.includes('cancel')) {
          wx.showToast({ title: '已取消拨号', icon: 'none' })
          return
        }
        wx.showToast({ title: '拨号失败，请稍后重试', icon: 'none' })
      },
    })
  },

  closeService() {
    this.setData({ serviceVisible: false })
  },

  openAgreement(event: { currentTarget: { dataset: { code?: string } } }) {
    const code: AgreementCode = event.currentTarget.dataset.code === 'privacy' ? 'privacy' : 'register'
    this.setData({
      agreementVisible: true,
      agreementCode: code,
      agreementTitle: code === 'privacy' ? '隐私协议' : '采购注册协议',
      agreementContent: '',
      agreementError: '',
      agreementLoading: true,
    })
    void this.loadAgreement(code)
  },

  switchAgreement(event: { currentTarget: { dataset: { code?: string } } }) {
    const code: AgreementCode = event.currentTarget.dataset.code === 'privacy' ? 'privacy' : 'register'
    if (code === this.data.agreementCode && this.data.agreementContent !== '') return
    this.setData({
      agreementCode: code,
      agreementTitle: code === 'privacy' ? '隐私协议' : '采购注册协议',
      agreementContent: '',
      agreementError: '',
      agreementLoading: true,
    })
    void this.loadAgreement(code)
  },

  async loadAgreement(code: AgreementCode) {
    try {
      const agreement = await fetchAgreement(code)
      if (code !== this.data.agreementCode) return
      this.setData({
        agreementLoading: false,
        agreementTitle: agreement.title,
        agreementContent: agreement.content_html,
      })
    } catch (error) {
      if (code !== this.data.agreementCode) return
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

  /** 工作台身份引导：采购客户不能直接切换工作台，说明需管理员开通并引导联系客服。 */
  onWorkbenchEntryTap() {
    wx.showModal({
      title: '申请 / 切换工作台身份',
      content: '当前身份为采购客户，业务员/配送员工作台身份需由管理员开通。如需开通或切换，请联系客服。',
      confirmText: '联系客服',
      cancelText: '我知道了',
      success: (res) => {
        if (res.confirm) this.onServiceTap()
      },
    })
  },

  goSalesman() {
    wx.navigateTo({ url: '/packages/salesman/pages/home/index' })
  },

  goDelivery() {
    wx.navigateTo({ url: '/packages/delivery/pages/home/index' })
  },

  onLogout() {
    clearToken()
    clearActingScope()
    setCartBadge(0)
    this.setData({
      loggedIn: false,
      profile: null,
      approved: false,
      acting: false,
      forbidden: false,
      noProfile: false,
      errorMessage: '',
      noticeMessage: '',
      requestId: '',
    })
    wx.showToast({ title: '已退出登录', icon: 'none' })
    wx.reLaunch({ url: '/pages/index/index' })
  },
})
