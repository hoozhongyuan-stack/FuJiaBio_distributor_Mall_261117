/**
 * 邀请客户（MP-P21 / W-15）：`POST /sales/invites` 生成邀请 token / 分享参数。
 *
 * 口径：后端仅返回 `token` 与 `sun_code_payload` 文本，不含小程序码图片；
 * 邀请海报（MP-P21 / N-03）与小程序码图片（B-11）未接入，页面按占位展示、不伪造可扫码图片。
 */

import { createSalesInvite, SalesInvite } from '../../../../utils/api'
import { formatDateTime } from '../../../../utils/format'
import { getReduceMotion } from '../../../../utils/reduceMotion'
import { describeError, isApiError } from '../../../../utils/request'
import { skeletonGateFor, SkeletonHostPage } from '../../../../utils/skeleton'

interface InviteData {
  loading: boolean
  loaded: boolean
  forbidden: boolean
  invite: SalesInvite | null
  tokenText: string
  payloadText: string
  shareTargetText: string
  expiresText: string
  errorMessage: string
  requestId: string
  errorKind: string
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

function shareTargetText(target: string): string {
  if (target === 'product') return '商品详情'
  if (target === 'page') return '微页面'
  return '首页'
}

Page({
  data: {
    loading: true,
    loaded: false,
    forbidden: false,
    invite: null,
    tokenText: '',
    payloadText: '',
    shareTargetText: '首页',
    expiresText: '—',
    errorMessage: '',
    requestId: '',
    errorKind: '',
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
  } as InviteData,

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
      const invite = await createSalesInvite({ share_target: 'home' })
      if (showSkeleton && gate.isTimedOut()) return
      const patch = {
        invite,
        tokenText: invite.token,
        payloadText: invite.sun_code_payload,
        shareTargetText: shareTargetText(invite.share_target),
        expiresText: formatDateTime(invite.expires_at),
      }
      if (showSkeleton) {
        this.setData(patch)
        gate.finish()
      } else {
        this.setData({ ...patch, loading: false, loaded: true })
      }
    } catch (error) {
      if (showSkeleton && gate.isTimedOut()) return
      if (isApiError(error) && error.status === 403) {
        if (showSkeleton) gate.cancel()
        this.setData({
          forbidden: true,
          loading: false,
          loaded: false,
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

  copyToken() {
    if (this.data.tokenText === '') return
    wx.setClipboardData({ data: this.data.tokenText })
    wx.showToast({ title: '邀请口令已复制', icon: 'none' })
  },

  copyPayload() {
    if (this.data.payloadText === '') return
    wx.setClipboardData({ data: this.data.payloadText })
    wx.showToast({ title: '分享参数已复制', icon: 'none' })
  },

  onPosterPlaceholder() {
    wx.showToast({ title: '邀请海报将在后续批次开放', icon: 'none' })
  },

  onRegenerate() {
    if (this.data.loading) return
    void this.load()
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },

  retry() {
    void this.load()
  },

  goWorkbench() {
    wx.reLaunch({ url: '/packages/salesman/pages/home/index' })
  },
})
