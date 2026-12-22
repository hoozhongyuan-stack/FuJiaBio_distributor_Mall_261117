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
import { getReduceMotion } from '../../utils/reduceMotion'
import { describeError } from '../../utils/request'
import { newIdempotencyKey } from '../../utils/request'
import { skeletonGateFor, SkeletonHostPage } from '../../utils/skeleton'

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

function isOfflineError(error: unknown): boolean {
  return (
    error !== null &&
    typeof error === 'object' &&
    (error as { status?: unknown }).status === 0
  )
}

Page({
  data: {
    loading: false,
    loaded: false,
    errorKind: '',
    errorMessage: '',
    requestId: '',
    items: [] as NotificationCenterItem[],
    unread: 0,
    preferences: [] as Array<NotificationPreference & { label: string }>,
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
  },

  onLoad() {
    void this.load()
  },

  onShow() {
    this.setData({ reduceMotion: getReduceMotion() })
  },

  onPullDownRefresh() {
    void this.load().then(() => wx.stopPullDownRefresh())
  },

  async load() {
    const showSkeleton = !this.data.loaded
    const gate = skeletonGateFor(
      this as unknown as SkeletonHostPage,
      () => {
        this.setData({ loading: false, timedOut: true })
      },
      () => {
        // 仅成功退场才置 loaded：失败/超时后保持 E6/E7，重试时重新进入骨架。
        if (this.data.errorMessage === '' && !this.data.timedOut) {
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
      errorMessage: '',
      requestId: '',
      errorKind: '',
    })
    try {
      const [center, prefs] = await Promise.all([
        fetchNotifications(1, 50),
        fetchSubscriptionPreferences(),
      ])
      if (showSkeleton && gate.isTimedOut()) return
      this.setData({
        loading: false,
        errorKind: '',
        items: center.items,
        unread: center.page.unread,
        preferences: prefs.items.map((item) => ({
          ...item,
          label: NODE_LABELS[item.node] ?? item.node,
        })),
      })
      if (showSkeleton) {
        gate.finish()
      } else {
        this.setData({ loaded: true })
      }
    } catch (error) {
      if (showSkeleton && gate.isTimedOut()) return
      const view = describeError(error)
      const errorKind = isOfflineError(error) ? 'offline' : 'failed'
      if (showSkeleton) {
        gate.cancel()
        this.setData({
          loading: false,
          skeletonState: 'done',
          errorKind,
          errorMessage: view.message,
          requestId: view.request_id,
        })
      } else {
        // 有缓存内容时静默刷新失败：保留内容 + 顶部提示条。
        this.setData({
          loading: false,
          errorKind,
          errorMessage: view.message,
          requestId: view.request_id,
        })
      }
    }
  },

  retry() {
    void this.load()
  },

  openSubscriptions() {
    if (typeof wx.pageScrollTo === 'function') {
      wx.pageScrollTo({ selector: '#subscription-settings', duration: 300 })
      return
    }
    wx.showToast({ title: '请在下方订阅设置中开启对应节点', icon: 'none' })
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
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
