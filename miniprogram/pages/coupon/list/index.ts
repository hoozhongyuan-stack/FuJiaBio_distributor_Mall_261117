/**
 * 我的优惠券：可用 / 已使用 / 已过期三个 Tab。
 *
 * 券列表按客户作用域缓存首屏（切客户时由 `clearActingScope` 整片清掉），
 * 接口失败显示错误态与 `request_id`，不拿缓存冒充最新结果。
 */

import { CouponInstanceItem, CouponListStatus, fetchCoupons } from '../../../utils/api'
import { DatasetEvent } from '../../../utils/events'
import { couponStatusText, formatDateTime, thresholdText } from '../../../utils/format'
import { fenToYuan } from '../../../utils/money'
import { describeError } from '../../../utils/request'
import { readScopedCache, writeScopedCache } from '../../../utils/session'

interface CouponView {
  coupon_instance_id: number
  name: string
  face_text: string
  threshold_text: string
  expires_text: string
  status_text: string
  source_text: string
  unavailable_reason: string
}

type CouponListData = {
  tabs: Array<{ key: CouponListStatus; label: string }>
  activeIndex: number
  lists: Record<string, CouponView[]>
  loaded: Record<string, boolean>
  items: CouponView[]
  loading: boolean
  errorMessage: string
  requestId: string
  emptyText: string
}

const TABS: Array<{ key: CouponListStatus; label: string }> = [
  { key: 'available', label: '可用' },
  { key: 'used', label: '已使用' },
  { key: 'expired', label: '已过期' },
]

function toView(item: CouponInstanceItem): CouponView {
  return {
    coupon_instance_id: item.coupon_instance_id,
    name: item.name,
    face_text: fenToYuan(item.face_cent),
    threshold_text: thresholdText(item.threshold_cent),
    expires_text: formatDateTime(item.expires_at),
    status_text: couponStatusText(item.status),
    source_text: item.source === 'directed' ? '定向发放' : '自主领取',
    unavailable_reason: item.unavailable_reason === null ? '' : item.unavailable_reason,
  }
}

function cacheKey(status: CouponListStatus): string {
  return `coupons:${status}`
}

Page({
  data: {
    tabs: TABS,
    activeIndex: 0,
    lists: { available: [], used: [], expired: [] },
    loaded: { available: false, used: false, expired: false },
    items: [],
    loading: false,
    errorMessage: '',
    requestId: '',
    emptyText: '暂无可用券',
  } as CouponListData,

  onLoad() {
    void this.loadTab(0)
  },

  onPullDownRefresh() {
    void this.loadTab(this.data.activeIndex, true).then(() => wx.stopPullDownRefresh())
  },

  onTabTap(event: DatasetEvent<{ index: number }>) {
    const index = event.currentTarget.dataset.index
    const tab = this.data.tabs[index]
    if (tab === undefined || index === this.data.activeIndex) return
    this.setData({
      activeIndex: index,
      items: this.data.lists[tab.key],
      emptyText: `暂无${tab.label}券`,
      errorMessage: '',
      requestId: '',
    })
    if (!this.data.loaded[tab.key]) {
      void this.loadTab(index)
    }
  },

  async loadTab(index: number, force?: boolean) {
    const tab = this.data.tabs[index]
    if (tab === undefined) return
    if (this.data.loading) return

    if (force !== true) {
      const cached = readScopedCache<CouponView[]>(cacheKey(tab.key))
      if (cached !== null) {
        const lists = { ...this.data.lists, [tab.key]: cached }
        this.setData({ lists, items: this.data.activeIndex === index ? cached : this.data.items })
      }
    }

    this.setData({ loading: true, errorMessage: '', requestId: '' })
    try {
      const response = await fetchCoupons(tab.key)
      const views = response.items.map(toView)
      writeScopedCache(cacheKey(tab.key), views)
      this.setData({
        lists: { ...this.data.lists, [tab.key]: views },
        loaded: { ...this.data.loaded, [tab.key]: true },
        items: this.data.activeIndex === index ? views : this.data.items,
        loading: false,
      })
    } catch (error) {
      const view = describeError(error)
      this.setData({ loading: false, errorMessage: view.message, requestId: view.request_id })
    }
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },

  retry() {
    void this.loadTab(this.data.activeIndex, true)
  },
})
