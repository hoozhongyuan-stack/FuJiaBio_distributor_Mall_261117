/**
 * 消息中心（M5-03）：通知列表/标记已读 + 9 节点订阅意向开关。
 *
 * 仅展示本人站内通知；已读与订阅写入均携带幂等键；接口失败展示可重试提示。
 */

import {
  fetchNotifications,
  fetchSubscriptionPreferences,
  markNotificationRead,
  NotificationCenterItem,
  NotificationPreference,
  updateSubscriptionPreference,
} from '../../utils/api'
import { describeError } from '../../utils/request'
import { newIdempotencyKey } from '../../utils/request'

const NODE_LABELS: Record<string, string> = {
  order_submitted: '订单提交',
  payment_succeeded: '支付成功',
  outbound_created: '订单出库',
  delivery_assigned: '订单派单',
  delivery_started: '开始配送',
  order_signed: '订单签收',
  after_sale_updated: '售后进度',
  refund_result: '退款结果',
  coupon_arrived: '优惠券到账',
}

Page({
  data: {
    loading: false,
    errorMessage: '',
    requestId: '',
    items: [] as NotificationCenterItem[],
    unread: 0,
    preferences: [] as Array<NotificationPreference & { label: string }>,
  },

  onLoad() {
    void this.load()
  },

  onPullDownRefresh() {
    void this.load().then(() => wx.stopPullDownRefresh())
  },

  async load() {
    this.setData({ loading: true, errorMessage: '', requestId: '' })
    try {
      const [center, prefs] = await Promise.all([
        fetchNotifications(1, 50),
        fetchSubscriptionPreferences(),
      ])
      this.setData({
        loading: false,
        items: center.items,
        unread: center.page.unread,
        preferences: prefs.items.map((item) => ({
          ...item,
          label: NODE_LABELS[item.node] ?? item.node,
        })),
      })
    } catch (error) {
      const view = describeError(error)
      this.setData({
        loading: false,
        errorMessage: view.message,
        requestId: view.request_id,
      })
    }
  },

  async markRead(event: { currentTarget: { dataset: { id?: number } } }) {
    const id = event.currentTarget.dataset.id
    if (id === undefined) return
    try {
      const updated = await markNotificationRead(id, newIdempotencyKey('notify-read'))
      const items = this.data.items.map((item) =>
        item.notification_id === id ? updated : item,
      )
      const unread = items.filter((item) => !item.is_read).length
      this.setData({ items, unread })
      wx.showToast({ title: '已标记已读', icon: 'none' })
    } catch (error) {
      const view = describeError(error)
      this.setData({ errorMessage: view.message, requestId: view.request_id })
      wx.showToast({ title: view.message, icon: 'none' })
    }
  },

  async togglePreference(event: { currentTarget: { dataset: { node?: string; subscribed?: boolean } } }) {
    const { node, subscribed } = event.currentTarget.dataset
    if (node === undefined) return
    const target = !subscribed
    try {
      const updated = await updateSubscriptionPreference(
        node,
        target,
        newIdempotencyKey('notify-pref'),
      )
      const preferences = this.data.preferences.map((item) =>
        item.node === node ? { ...updated, label: item.label } : item,
      )
      this.setData({ preferences })
      wx.showToast({ title: target ? '已订阅' : '已取消订阅', icon: 'none' })
    } catch (error) {
      const view = describeError(error)
      this.setData({ errorMessage: view.message, requestId: view.request_id })
      wx.showToast({ title: view.message, icon: 'none' })
    }
  },
})
