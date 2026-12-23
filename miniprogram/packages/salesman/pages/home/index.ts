/**
 * 业务员工作台：代客下单入口。
 *
 * 代客链路：选客户（`/admin/customers`）→ 写入 `X-Acting-Customer-Id` → 代客购物车 → 复用主包结算页。
 */

import { fetchMe } from '../../../../utils/api'
import { getReduceMotion } from '../../../../utils/reduceMotion'
import { describeError, isApiError } from '../../../../utils/request'
import { getActingCustomerProfile } from '../../../../utils/session'
import { skeletonGateFor, SkeletonHostPage } from '../../../../utils/skeleton'

Page({
  data: {
    canAssist: false,
    isSalesman: false,
    identityCode: '',
    groupName: '',
    actingCompany: '',
    errorMessage: '',
    requestId: '',
    loading: false,
    loaded: false,
    forbidden: false,
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
  },

  onShow() {
    this.setData({ reduceMotion: getReduceMotion() })
    void this.loadProfile()
  },

  onPullDownRefresh() {
    void this.loadProfile().then(() => wx.stopPullDownRefresh())
  },

  async loadProfile() {
    const profile = getActingCustomerProfile()
    this.setData({ actingCompany: profile === null ? '' : profile.company_name })
    const showSkeleton = !this.data.loaded
    const gate = skeletonGateFor(
      this as unknown as SkeletonHostPage,
      () => {
        this.setData({ loading: false, timedOut: true })
      },
      () => {
        // 仅成功退场才置 loaded：失败后保持 E6，重试时重新进入骨架。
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
      requestId: '',
    })
    try {
      const me = await fetchMe()
      if (showSkeleton && gate.isTimedOut()) return
      this.setData({
        canAssist: me.identity_kind !== 'customer',
        isSalesman: me.identity_kind === 'salesperson',
        identityCode: me.identity_code,
        groupName: me.group_name === undefined ? '' : me.group_name,
      })
      if (showSkeleton) {
        gate.finish()
      } else {
        this.setData({ loading: false, loaded: true })
      }
    } catch (error) {
      if (showSkeleton && gate.isTimedOut()) return
      if (isApiError(error) && error.status === 403) {
        // 身份停用 / 无代客权限：整页 E3。
        if (showSkeleton) gate.cancel()
        this.setData({
          forbidden: true,
          loading: false,
          errorMessage: '',
          requestId: '',
          skeletonState: showSkeleton ? 'done' : this.data.skeletonState,
        })
        return
      }
      const view = describeError(error)
      if (showSkeleton) {
        gate.cancel()
        this.setData({
          loading: false,
          skeletonState: 'done',
          errorMessage: view.message,
          requestId: view.request_id,
        })
      } else {
        // 有缓存内容时静默刷新失败：保留内容 + 顶部提示条。
        this.setData({ loading: false, errorMessage: view.message, requestId: view.request_id })
      }
    }
  },

  retryLoad() {
    void this.loadProfile()
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },

  goIndex() {
    wx.reLaunch({ url: '/pages/index/index' })
  },

  goAssistCustomers() {
    if (!this.data.canAssist) {
      wx.showToast({ title: '当前身份不能代客下单', icon: 'none' })
      return
    }
    wx.navigateTo({ url: '/packages/salesman/pages/assist/customers/index' })
  },

  goCommission() {
    if (!this.data.isSalesman) {
      wx.showToast({ title: '仅业务员可查看我的提成', icon: 'none' })
      return
    }
    wx.navigateTo({ url: '/packages/salesman/pages/commission/index' })
  },

  goOrders() {
    wx.navigateTo({ url: '/pages/order/list/index' })
  },
})
