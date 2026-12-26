/**
 * 领券中心（MP-P08 / W-11，接 B3/B-01 `GET /coupons` 与既有 `POST /coupons/{id}/claim`）。
 *
 * 状态口径：
 * - 可领取：`can_claim=true` 且已进入领取窗口；
 * - 未开始：`claim_start_at` 晚于当前时间（后端当前只返回已进入窗口的券，前端仍防御展示）；
 * - 已领取：已达每人限领或 `claimed_count >= per_user_limit`；
 * - 已领完：余量 0 或后端 `unavailable_reason` 含「领完」；
 * - 已结束：领取窗口结束或券有效期已过。
 * 领取幂等键在同一次网络/5xx 重试中复用；409/422 清除并刷新列表。
 */

import { ClaimableCoupon, claimCoupon, fetchClaimableCoupons } from '../../../utils/api'
import { fieldLabel } from '../../../utils/customer'
import { DatasetEvent } from '../../../utils/events'
import { formatDateTime, thresholdText } from '../../../utils/format'
import { fenToYuan } from '../../../utils/money'
import { getReduceMotion } from '../../../utils/reduceMotion'
import { describeError, isApiError, newIdempotencyKey } from '../../../utils/request'
import { skeletonGateFor, SkeletonHostPage } from '../../../utils/skeleton'

type CouponActionState = 'claimable' | 'claimed' | 'sold_out' | 'not_started' | 'ended' | 'unavailable'

interface ClaimableCouponView {
  coupon_id: number
  name: string
  face_text: string
  threshold_text: string
  valid_text: string
  window_text: string
  remaining_text: string
  per_user_limit: number
  claimed_count: number
  state: CouponActionState
  action_text: string
  disabled: boolean
  reason: string
}

interface ClaimState {
  state: CouponActionState
  actionText: string
  disabled: boolean
  reason: string
}

interface CenterData {
  loading: boolean
  loaded: boolean
  items: ClaimableCouponView[]
  forbidden: boolean
  errorMessage: string
  requestId: string
  errorKind: string
  claimError: string
  claimRequestId: string
  claimingId: number
  claimKey: string
  claimCouponId: number
  claimConflictStatus: string
  claimAllowedActions: string[]
  reduceMotion: boolean
  skeletonState: string
  skeletonSlow: boolean
  timedOut: boolean
}

function isOfflineError(error: unknown): boolean {
  return (
    error !== null &&
    typeof error === 'object' &&
    (error as { status?: unknown }).status === 0
  )
}

function couponActivityStatusText(status: string): string {
  switch (status) {
    case 'active':
      return '进行中'
    case 'paused':
      return '已暂停'
    case 'ended':
      return '已结束'
    case 'draft':
      return '未开始'
    default:
      return status
  }
}

function parseTimestamp(value: string | null): number | null {
  if (value === null || value === '') return null
  const ms = Date.parse(value)
  return Number.isNaN(ms) ? null : ms
}

/** 由契约字段推导可领券状态（纯函数，便于单测锚定状态口径）。 */
function deriveCouponState(item: ClaimableCoupon, now: number): ClaimState {
  const start = parseTimestamp(item.claim_start_at)
  const end = parseTimestamp(item.claim_end_at)
  const validTo = parseTimestamp(item.valid_to)
  if (start !== null && now < start) {
    return {
      state: 'not_started',
      actionText: '未开始',
      disabled: true,
      reason: `${formatDateTime(item.claim_start_at)} 开始领取`,
    }
  }
  if ((end !== null && now >= end) || (validTo !== null && now >= validTo)) {
    return { state: 'ended', actionText: '已结束', disabled: true, reason: '领取时间已结束' }
  }
  if (item.can_claim) {
    return { state: 'claimable', actionText: '立即领取', disabled: false, reason: '' }
  }
  if (item.claimed_count >= item.per_user_limit) {
    return { state: 'claimed', actionText: '已领取', disabled: true, reason: '已达每人限领' }
  }
  const serverReason = item.unavailable_reason === null ? '' : item.unavailable_reason
  if (item.remaining_qty <= 0 || serverReason.indexOf('领完') >= 0) {
    return { state: 'sold_out', actionText: '已领完', disabled: true, reason: serverReason || '优惠券已领完' }
  }
  if (serverReason.indexOf('限领') >= 0) {
    return { state: 'claimed', actionText: '已领取', disabled: true, reason: serverReason }
  }
  if (serverReason !== '') {
    return { state: 'unavailable', actionText: '不可领取', disabled: true, reason: serverReason }
  }
  return { state: 'sold_out', actionText: '已领完', disabled: true, reason: '优惠券暂不可领取' }
}

function windowText(item: ClaimableCoupon): string {
  if (item.claim_start_at === null && item.claim_end_at === null) return '领取时间不限'
  if (item.claim_start_at === null) return `领取截止 ${formatDateTime(item.claim_end_at)}`
  if (item.claim_end_at === null) return `${formatDateTime(item.claim_start_at)} 起可领`
  return `${formatDateTime(item.claim_start_at)} 至 ${formatDateTime(item.claim_end_at)}`
}

function toView(item: ClaimableCoupon, now: number): ClaimableCouponView {
  const derived = deriveCouponState(item, now)
  return {
    coupon_id: item.coupon_id,
    name: item.name,
    face_text: fenToYuan(item.face_cent),
    threshold_text: item.kind === 'no_threshold' ? '无门槛' : thresholdText(item.threshold_cent),
    valid_text: formatDateTime(item.valid_to),
    window_text: windowText(item),
    remaining_text: `剩余 ${item.remaining_qty} 张`,
    per_user_limit: item.per_user_limit,
    claimed_count: item.claimed_count,
    state: derived.state,
    action_text: derived.actionText,
    disabled: derived.disabled,
    reason: derived.reason,
  }
}

Page({
  data: {
    loading: true,
    loaded: false,
    items: [],
    forbidden: false,
    errorMessage: '',
    requestId: '',
    errorKind: '',
    claimError: '',
    claimRequestId: '',
    claimingId: 0,
    claimKey: '',
    claimCouponId: 0,
    claimConflictStatus: '',
    claimAllowedActions: [],
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
  } as CenterData,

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
      errorKind: '',
    })
    try {
      const response = await fetchClaimableCoupons()
      if (showSkeleton && gate.isTimedOut()) return
      const now = Date.now()
      const items = (response.items === undefined ? [] : response.items).map((item) => toView(item, now))
      if (showSkeleton) {
        this.setData({ items })
        gate.finish()
      } else {
        this.setData({ items, loading: false, loaded: true })
      }
    } catch (error) {
      if (showSkeleton && gate.isTimedOut()) return
      if (isApiError(error) && error.status === 403) {
        if (showSkeleton) gate.cancel()
        this.setData({
          forbidden: true,
          loading: false,
          loaded: false,
          items: [],
          skeletonState: showSkeleton ? 'done' : this.data.skeletonState,
        })
        return
      }
      const view = describeError(error)
      const errorKind = isOfflineError(error) ? 'offline' : 'failed'
      if (showSkeleton) {
        gate.cancel()
        this.setData({
          loading: false,
          loaded: false,
          skeletonState: 'done',
          errorKind,
          errorMessage: view.message,
          requestId: view.request_id,
        })
      } else {
        this.setData({
          loading: false,
          loaded: true,
          errorKind,
          errorMessage: view.message,
          requestId: view.request_id,
        })
      }
    }
  },

  async onClaim(event: DatasetEvent<{ id: number }>) {
    const couponId = Number(event.currentTarget.dataset.id)
    if (couponId <= 0 || this.data.claimingId !== 0) return
    const target = this.data.items.find((item) => item.coupon_id === couponId)
    if (target === undefined || target.disabled) return
    const key =
      this.data.claimKey !== '' && this.data.claimCouponId === couponId
        ? this.data.claimKey
        : newIdempotencyKey('coupon')
    this.setData({
      claimingId: couponId,
      claimCouponId: couponId,
      claimKey: key,
      claimError: '',
      claimRequestId: '',
      claimConflictStatus: '',
      claimAllowedActions: [],
    })
    try {
      await claimCoupon(couponId, key)
      this.setData({ claimingId: 0, claimKey: '', claimCouponId: 0 })
      wx.showToast({ title: '领取成功', icon: 'success' })
      await this.load()
    } catch (error) {
      if (isApiError(error) && error.status === 409) {
        // 409 读取顶层 current_status / allowed_actions，不猜状态；清键并刷新列表。
        const current = error.current_status === undefined ? '' : error.current_status
        const allowed = error.allowed_actions === undefined ? [] : error.allowed_actions
        const baseMessage =
          error.message !== ''
            ? error.message
            : current === ''
              ? '该券暂不可领取'
              : `优惠券状态已变为「${couponActivityStatusText(current)}」`
        const message =
          current === '' ? baseMessage : `${baseMessage}（当前状态：${couponActivityStatusText(current)}）`
        this.setData({
          claimingId: 0,
          claimKey: '',
          claimCouponId: 0,
          claimConflictStatus: current,
          claimAllowedActions: allowed,
          claimError: message,
          claimRequestId: error.request_id,
        })
        wx.showToast({ title: message, icon: 'none' })
        await this.load()
        return
      }
      if (isApiError(error) && error.status === 422) {
        const details = error.details === undefined ? [] : error.details
        const first = details[0]
        const message =
          first === undefined ? error.message : `${fieldLabel(first.field)}：${first.reason}`
        this.setData({
          claimingId: 0,
          claimKey: '',
          claimCouponId: 0,
          claimConflictStatus: '',
          claimAllowedActions: [],
          claimError: message,
          claimRequestId: error.request_id,
        })
        wx.showToast({ title: message, icon: 'none' })
        return
      }
      if (isApiError(error) && error.status === 403) {
        this.setData({
          claimingId: 0,
          claimKey: '',
          claimCouponId: 0,
          claimError: error.message === '' ? '当前不能领取优惠券' : error.message,
          claimRequestId: error.request_id,
        })
        wx.showToast({ title: '当前不能领取优惠券', icon: 'none' })
        return
      }
      // 网络/5xx：保留幂等键，重试同一张券复用同一把键。
      const view = describeError(error)
      this.setData({
        claimingId: 0,
        claimError: view.message,
        claimRequestId: view.request_id,
      })
      wx.showToast({ title: view.message, icon: 'none' })
    }
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },

  copyClaimRequestId() {
    if (this.data.claimRequestId === '') return
    wx.setClipboardData({ data: this.data.claimRequestId })
  },

  retry() {
    void this.load()
  },

  goCategory() {
    wx.switchTab({ url: '/pages/category/index' })
  },

  goMyCoupons() {
    wx.navigateTo({ url: '/pages/coupon/list/index' })
  },

  goHome() {
    wx.switchTab({ url: '/pages/index/index' })
  },
})
