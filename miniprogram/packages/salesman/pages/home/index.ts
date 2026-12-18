/**
 * 业务员工作台：代客下单入口。
 *
 * 代客链路：选客户（`/admin/customers`）→ 写入 `X-Acting-Customer-Id` → 代客购物车 → 复用主包结算页。
 */

import { fetchMe } from '../../../../utils/api'
import { describeError } from '../../../../utils/request'
import { getActingCustomerProfile } from '../../../../utils/session'

Page({
  data: {
    canAssist: false,
    identityCode: '',
    groupName: '',
    actingCompany: '',
    errorMessage: '',
    requestId: '',
  },

  onShow() {
    void this.loadProfile()
  },

  async loadProfile() {
    const profile = getActingCustomerProfile()
    this.setData({ actingCompany: profile === null ? '' : profile.company_name })
    try {
      const me = await fetchMe()
      this.setData({
        canAssist: me.identity_kind !== 'customer',
        identityCode: me.identity_code,
        groupName: me.group_name === undefined ? '' : me.group_name,
        errorMessage: '',
        requestId: '',
      })
    } catch (error) {
      const view = describeError(error)
      this.setData({ errorMessage: view.message, requestId: view.request_id })
    }
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },

  goAssistCustomers() {
    if (!this.data.canAssist) {
      wx.showToast({ title: '当前身份不能代客下单', icon: 'none' })
      return
    }
    wx.navigateTo({ url: '/packages/salesman/pages/assist/customers/index' })
  },

  goOrders() {
    wx.navigateTo({ url: '/pages/order/list/index' })
  },
})
