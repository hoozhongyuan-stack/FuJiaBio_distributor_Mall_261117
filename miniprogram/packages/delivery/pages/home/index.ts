/**
 * 配送工作台（今日/待办入口）。
 *
 * 未开通配送身份（当前激活身份不是 `courier`）显示「联系商家开通」；
 * 已开通拉 `GET /delivery-tasks?scope=mine` 与本月 `GET /couriers/me/delivery-fees`，
 * 汇总今日签收与待办数量，并给出抢单大厅 / 我的配送 / 我的配送费入口。
 */

import { fetchDeliveryFees, fetchDeliveryTasks, fetchMe } from '../../../../utils/api'
import { describeError, isSessionTerminated } from '../../../../utils/request'

interface HomeData {
  checking: boolean
  notCourier: boolean
  pendingDelivery: number
  delivering: number
  completed: number
  todaySigned: number
  errorMessage: string
  requestId: string
}

function currentMonth(): string {
  const now = new Date()
  const month = (now.getMonth() + 1).toString().padStart(2, '0')
  return `${now.getFullYear()}-${month}`
}

/** 店铺时区固定北京时间（契约 §2.3「全部北京时间」），不跟随设备本地时区。 */
const SHOP_TZ_OFFSET_MINUTES = 8 * 60

function shopBusinessDate(date: Date): string {
  const shifted = new Date(date.getTime() + SHOP_TZ_OFFSET_MINUTES * 60 * 1000)
  return shifted.toISOString().slice(0, 10)
}

function isTodayInShopTz(value: string | null, now: Date): boolean {
  if (value === null || value === '') return false
  const date = new Date(value)
  if (Number.isNaN(date.getTime())) return false
  return shopBusinessDate(date) === shopBusinessDate(now)
}

Page({
  data: {
    checking: true,
    notCourier: false,
    pendingDelivery: 0,
    delivering: 0,
    completed: 0,
    todaySigned: 0,
    errorMessage: '',
    requestId: '',
  } as HomeData,

  onShow() {
    void this.load()
  },

  onPullDownRefresh() {
    void this.load().then(() => wx.stopPullDownRefresh())
  },

  async load() {
    this.setData({ checking: true, errorMessage: '', requestId: '' })
    try {
      const me = await fetchMe()
      if (me.identity_kind !== 'courier') {
        this.setData({ checking: false, notCourier: true })
        return
      }
      const [tasks, fees] = await Promise.all([
        fetchDeliveryTasks({ scope: 'mine' }),
        fetchDeliveryFees(currentMonth()),
      ])
      const now = new Date()
      this.setData({
        checking: false,
        notCourier: false,
        pendingDelivery: tasks.filter((task) => task.status === 'pending_delivery').length,
        delivering: tasks.filter((task) => task.status === 'delivering').length,
        completed: tasks.filter((task) => task.status === 'completed').length,
        todaySigned: fees.items.filter((item) => isTodayInShopTz(item.signed_at, now)).length,
      })
    } catch (error) {
      if (isSessionTerminated(error)) return
      const view = describeError(error)
      this.setData({ checking: false, errorMessage: view.message, requestId: view.request_id })
    }
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },

  retry() {
    void this.load()
  },

  goPool() {
    wx.navigateTo({ url: '/packages/delivery/pages/pool/index' })
  },

  goTasks() {
    wx.navigateTo({ url: '/packages/delivery/pages/tasks/index' })
  },

  goFees() {
    wx.navigateTo({ url: '/packages/delivery/pages/fees/index' })
  },

  goBack() {
    wx.reLaunch({ url: '/pages/index/index' })
  },
})
