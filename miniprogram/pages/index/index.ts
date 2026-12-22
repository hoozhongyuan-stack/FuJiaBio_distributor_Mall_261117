/**
 * 入口页：登录态展示 + 功能入口。
 *
 * 未登录给手机号直登（开发期后端 `/auth/mini/login`）；已登录按身份给出
 * 购物车 / 我的订单 / 我的券 / 我的售后，非客户身份额外给「代客下单」。
 */

import { fetchMe, miniLogin } from '../../utils/api'
import { DEV_MOCK_NOTICE, isDevMockSession } from '../../utils/devMock'
import { InputEvent } from '../../utils/events'
import { identityKindText } from '../../utils/format'
import { getReduceMotion } from '../../utils/reduceMotion'
import { describeError } from '../../utils/request'
import { skeletonGateFor, SkeletonHostPage } from '../../utils/skeleton'
import {
  clearActingScope,
  clearDevMockToken,
  clearToken,
  getActingCustomerProfile,
  hasToken,
  setToken,
} from '../../utils/session'

Page({
  data: {
    checking: true,
    loggedIn: false,
    phone: '',
    loggingIn: false,
    identityCode: '',
    identityText: '',
    groupName: '',
    canAssist: false,
    isCourier: false,
    actingCompany: '',
    errorMessage: '',
    requestId: '',
    noticeMessage: '',
    noticeRequestId: '',
    devMock: false,
    devMockNotice: DEV_MOCK_NOTICE,
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
    loaded: false,
  },

  onShow() {
    this.setData({ devMock: isDevMockSession(), reduceMotion: getReduceMotion() })
    void this.refresh()
  },

  /** 有令牌就拉一次 `/auth/me`，令牌失效时请求层会清令牌并回到本页。 */
  async refresh() {
    const profile = getActingCustomerProfile()
    const gate = skeletonGateFor(
      this as unknown as SkeletonHostPage,
      () => {
        this.setData({ checking: false, timedOut: true })
      },
      () => {
        this.setData({ checking: false })
      },
    )
    if (!hasToken()) {
      gate.cancel()
      this.setData({
        checking: false,
        timedOut: false,
        skeletonSlow: false,
        skeletonState: 'done',
        loaded: true,
        loggedIn: false,
        identityCode: '',
        identityText: '',
        groupName: '',
        canAssist: false,
        isCourier: false,
        actingCompany: profile === null ? '' : profile.company_name,
      })
      return
    }

    // 有缓存内容（loaded=true）的 onShow 静默刷新，不闪骨架；最短 300ms 只约束首次真实加载
    const firstLoad = !this.data.loaded
    if (firstLoad) {
      this.setData({ checking: true, timedOut: false, skeletonSlow: false, errorMessage: '', requestId: '' })
      gate.start()
    } else {
      this.setData({ timedOut: false, skeletonSlow: false, errorMessage: '', requestId: '' })
    }
    try {
      const me = await fetchMe()
      if (firstLoad && gate.isTimedOut()) return
      this.setData({
        loaded: true,
        loggedIn: true,
        identityCode: me.identity_code,
        identityText: identityKindText(me.identity_kind),
        groupName: me.group_name === undefined ? '' : me.group_name,
        canAssist: me.identity_kind === 'salesperson' || me.identity_kind === 'staff',
        isCourier: me.identity_kind === 'courier',
        actingCompany: profile === null ? '' : profile.company_name,
        noticeMessage: '',
        noticeRequestId: '',
      })
      if (firstLoad) gate.finish()
    } catch (error) {
      if (firstLoad && gate.isTimedOut()) return
      const view = describeError(error)
      if (firstLoad) {
        this.setData({
          loaded: true,
          loggedIn: false,
          errorMessage: view.message,
          requestId: view.request_id,
        })
        gate.finish()
        return
      }
      // 有缓存内容的 onShow 静默刷新失败：保留身份与内容，顶部提示条给出重试，不切回 E4 登录引导。
      if (this.data.loggedIn) {
        this.setData({ noticeMessage: view.message, noticeRequestId: view.request_id })
        return
      }
      this.setData({ errorMessage: view.message, requestId: view.request_id })
    }
  },

  retryLoad() {
    void this.refresh()
  },

  onPhoneInput(event: InputEvent) {
    this.setData({ phone: event.detail.value })
  },

  async onLogin() {
    if (this.data.loggingIn) return
    const phone = this.data.phone.trim()
    if (!/^\d{6,}$/.test(phone)) {
      wx.showToast({ title: '请输入正确的手机号', icon: 'none' })
      return
    }

    this.setData({ loggingIn: true, errorMessage: '', requestId: '' })
    try {
      const me = await fetchMeAfterLogin(phone)
      this.setData({
        checking: false,
        loaded: true,
        loggingIn: false,
        loggedIn: true,
        phone: '',
        identityCode: me.identity_code,
        identityText: identityKindText(me.identity_kind),
        groupName: me.group_name === undefined ? '' : me.group_name,
        canAssist: me.identity_kind === 'salesperson' || me.identity_kind === 'staff',
        isCourier: me.identity_kind === 'courier',
        actingCompany: '',
        noticeMessage: '',
        noticeRequestId: '',
        devMock: isDevMockSession(),
      })
      wx.showToast({ title: '登录成功', icon: 'success' })
    } catch (error) {
      const view = describeError(error)
      this.setData({ loggingIn: false, errorMessage: view.message, requestId: view.request_id })
    }
  },

  onLogout() {
    clearToken()
    clearActingScope()
    this.setData({
      loaded: true,
      loggedIn: false,
      identityCode: '',
      identityText: '',
      groupName: '',
      canAssist: false,
      isCourier: false,
      actingCompany: '',
      errorMessage: '',
      requestId: '',
      noticeMessage: '',
      noticeRequestId: '',
      devMock: isDevMockSession(),
    })
    wx.showToast({ title: '已退出登录', icon: 'none' })
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },

  goCart() {
    wx.navigateTo({ url: '/pages/cart/index' })
  },

  goOrders() {
    wx.navigateTo({ url: '/pages/order/list/index' })
  },

  goCoupons() {
    wx.navigateTo({ url: '/pages/coupon/list/index' })
  },

  goMarketing() {
    wx.navigateTo({ url: '/pages/marketing/home/index' })
  },

  goNotifications() {
    wx.navigateTo({ url: '/pages/notifications/index' })
  },

  goAfterSales() {
    wx.navigateTo({ url: '/packages/aftersale/pages/home/index' })
  },

  goSalesman() {
    wx.navigateTo({ url: '/packages/salesman/pages/home/index' })
  },

  goDelivery() {
    wx.navigateTo({ url: '/packages/delivery/pages/home/index' })
  },
})

/** 登录后立刻取一次身份快照，避免入口页出现「已登录但不知道是谁」的空窗。 */
async function fetchMeAfterLogin(phone: string) {
  const result = await miniLogin(phone)
  if (!isDevMockSession()) {
    clearDevMockToken()
    setToken(result.token)
  }
  // 换账号后不能沿用上一个客户的代客范围与缓存。
  clearActingScope()
  return fetchMe()
}
