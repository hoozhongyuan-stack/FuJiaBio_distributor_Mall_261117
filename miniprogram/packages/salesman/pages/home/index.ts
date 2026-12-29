/**
 * 业务员工作台：代客下单入口。
 *
 * 代客链路：选客户（`/admin/customers`）→ 写入 `X-Acting-Customer-Id` → 代客购物车 → 复用主包结算页。
 */

import { fetchMe, fetchSalesmanPerformance } from '../../../../utils/api'
import { fenToYuan } from '../../../../utils/money'
import { getReduceMotion } from '../../../../utils/reduceMotion'
import { describeError, isApiError } from '../../../../utils/request'
import { clearActingScope, clearDevMockToken, clearToken, getActingCustomerProfile } from '../../../../utils/session'
import { skeletonGateFor, SkeletonHostPage } from '../../../../utils/skeleton'
import { setCartBadge } from '../../../../utils/tabbar'

Page({
  data: {
    canAssist: false,
    isSalesman: false,
    identityCode: '',
    groupName: '',
    actingCompany: '',
    perfAvailable: false,
    perfMonth: '',
    monthSalesText: '¥0.00',
    todaySalesText: '¥0.00',
    monthOrderCount: 0,
    todayOrderCount: 0,
    monthNewCustomerCount: 0,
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
      if (me.identity_kind === 'salesperson') {
        try {
          const perf = await fetchSalesmanPerformance()
          if (showSkeleton && gate.isTimedOut()) return
          this.setData({
            perfAvailable: true,
            perfMonth: perf.month,
            monthSalesText: `¥${fenToYuan(perf.month_sales_cent)}`,
            todaySalesText: `¥${fenToYuan(perf.today_sales_cent)}`,
            monthOrderCount: perf.month_order_count,
            todayOrderCount: perf.today_order_count,
            monthNewCustomerCount: perf.month_new_customer_count,
          })
        } catch {
          // 业绩汇总（B3/B-02）不可用时不阻断工作台入口，占位显示而非伪造真实业绩。
          if (showSkeleton && gate.isTimedOut()) return
          this.setData({ perfAvailable: false })
        }
      }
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

  /** 结束代客：清理代客范围与客户作用域缓存，刷新回工作台。 */
  onEndActing() {
    clearActingScope()
    wx.reLaunch({ url: '/packages/salesman/pages/home/index' })
  },

  /** 退出登录：二次确认后清理真实/开发期令牌与代客范围，回首页。 */
  onLogout() {
    wx.showModal({
      title: '退出登录',
      content: '退出后需要重新登录才能使用工作台',
      confirmText: '退出',
      cancelText: '取消',
      success: (res) => {
        if (!res.confirm) return
        clearToken()
        clearDevMockToken()
        clearActingScope()
        setCartBadge(0)
        wx.showToast({ title: '已退出登录', icon: 'none' })
        wx.reLaunch({ url: '/pages/index/index' })
      },
    })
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

  goCustomers() {
    if (!this.data.canAssist) {
      wx.showToast({ title: '当前身份不能查看客户', icon: 'none' })
      return
    }
    wx.navigateTo({ url: '/packages/salesman/pages/assist/customers/index' })
  },

  goVisit() {
    if (!this.data.isSalesman) {
      wx.showToast({ title: '仅业务员可拜访打卡', icon: 'none' })
      return
    }
    wx.navigateTo({ url: '/packages/salesman/pages/visit/index' })
  },

  goFollowUp() {
    if (!this.data.isSalesman) {
      wx.showToast({ title: '仅业务员可记录跟进', icon: 'none' })
      return
    }
    wx.navigateTo({ url: '/packages/salesman/pages/follow-up/index' })
  },

  goInvite() {
    if (!this.data.isSalesman) {
      wx.showToast({ title: '仅业务员可邀请客户', icon: 'none' })
      return
    }
    wx.navigateTo({ url: '/packages/salesman/pages/invite/index' })
  },

  goPerformance() {
    if (!this.data.isSalesman) {
      wx.showToast({ title: '仅业务员可查看销售业绩', icon: 'none' })
      return
    }
    wx.navigateTo({ url: '/packages/salesman/pages/performance/index' })
  },

  goOrders() {
    // D1：业务员工作台入口文案为「客户订单」，订单列表页头标注「名下客户订单」；
    // 入口位置（工作台卡片）与权限判定不变，仅带 staff=1 让列表页切换页头文案。
    wx.navigateTo({ url: '/pages/order/list/index?staff=1' })
  },
})
