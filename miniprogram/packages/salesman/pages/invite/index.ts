/**
 * 邀请客户（MP-P21 / W-15）：`POST /sales/invites` 生成邀请 token / 分享参数。
 *
 * 口径：后端仅返回 `token` 与 `sun_code_payload` 文本，不含小程序码图片；
 * 邀请海报（MP-P21 / N-03）与小程序码图片（B-11）未接入，页面按占位展示、不伪造可扫码图片。
 *
 * token 缓存（P1 修复）：后端每次调用都会 INSERT 一条新 invite（expires_at=now()+30d），
 * 下拉刷新若再调一次会凭空多一条有效 token。因此把最近一次有效 invite 落到本地缓存：
 * 拉取前先读缓存，未过期直接复用（不发请求）；只有「无缓存 / 已过期 / 已显式重新生成」才创建。
 * 后端无「按业务员查有效 invite」端点，前端无独立校验通道，所以有效性只按 expires_at 判断。
 */

import { createSalesInvite, SalesInvite } from '../../../../utils/api'
import { formatDateTime } from '../../../../utils/format'
import { getReduceMotion } from '../../../../utils/reduceMotion'
import { describeError, isApiError } from '../../../../utils/request'
import { readScopedCache, writeScopedCache } from '../../../../utils/session'
import { skeletonGateFor, SkeletonHostPage } from '../../../../utils/skeleton'

/** 本地缓存的最近一次有效邀请；与业务员账号绑定（scoped cache，切身份自动隔离）。 */
const INVITE_CACHE_KEY = 'sales_invite'
/** 到期前 1 分钟即视为过期：避免边界上展示一个马上失效的 token。 */
const INVITE_EXPIRE_SKEW_MS = 60 * 1000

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
  /** 本次是否命中缓存（防重复断言用）；null=尚未判断。 */
  cacheHit: boolean | null
}

/** 缓存的 invite 是否仍有效：缺字段/解析失败/已过期都视为失效。 */
function validCachedInvite(): SalesInvite | null {
  let cached: unknown = null
  try {
    cached = readScopedCache<SalesInvite>(INVITE_CACHE_KEY)
  } catch {
    return null
  }
  if (cached === null || typeof cached !== 'object') return null
  const invite = cached as SalesInvite
  if (typeof invite.token !== 'string' || invite.token === '') return null
  if (typeof invite.expires_at !== 'string' || invite.expires_at === '') return null
  const expires = new Date(invite.expires_at).getTime()
  if (Number.isNaN(expires)) return null
  if (expires - Date.now() < INVITE_EXPIRE_SKEW_MS) return null
  return invite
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

function patchFromInvite(invite: SalesInvite) {
  return {
    invite,
    tokenText: invite.token,
    payloadText: invite.sun_code_payload,
    shareTargetText: shareTargetText(invite.share_target),
    expiresText: formatDateTime(invite.expires_at),
  }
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
    cacheHit: null,
  } as InviteData,

  onLoad() {
    void this.load()
  },

  onShow() {
    this.setData({ reduceMotion: getReduceMotion() })
    this.syncShareMenu()
  },

  /** 仅 token 就绪（加载成功且无错误/403/超时）时开放转发菜单，否则隐藏。 */
  syncShareMenu() {
    const ready =
      this.data.loaded &&
      !this.data.loading &&
      !this.data.forbidden &&
      !this.data.timedOut &&
      this.data.errorMessage === '' &&
      this.data.tokenText !== ''
    if (ready) {
      if (typeof wx.showShareMenu === 'function') {
        wx.showShareMenu({ withShareTicket: false, menus: ['shareAppMessage'] })
      }
      return
    }
    if (typeof wx.hideShareMenu === 'function') {
      wx.hideShareMenu()
    }
  },

  /** 分享给客户：仅 token 就绪时携带 invite token 落到注册页。 */
  onShareAppMessage() {
    const token = this.data.tokenText
    return {
      title: '邀请您申请采购资格',
      path:
        token === ''
          ? '/pages/index/index'
          : `/pages/register/index?invite_token=${encodeURIComponent(token)}`,
    }
  },

  onPullDownRefresh() {
    void this.load().then(() => wx.stopPullDownRefresh())
  },

  async load(forceCreate = false) {
    const showSkeleton = !this.data.loaded
    const gate = skeletonGateFor(
      this as unknown as SkeletonHostPage,
      () => {
        this.setData({ loading: false, timedOut: true })
        this.syncShareMenu()
      },
      () => {
        if (this.data.errorMessage === '' && !this.data.timedOut && !this.data.forbidden) {
          this.setData({ loading: false, loaded: true })
        } else {
          this.setData({ loading: false })
        }
        this.syncShareMenu()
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
      cacheHit: null,
    })
    this.syncShareMenu()

    // 下拉刷新优先复用未过期的有效 token：命中则不发创建请求，避免重复落库。
    // 冷启动（showSkeleton）命中缓存时必须 gate.cancel()，否则骨架 8s 定时器悬挂、
    // 到点触发 timedOut 回调污染已渲染的有效数据。
    if (!forceCreate) {
      const cached = validCachedInvite()
      if (cached !== null) {
        gate.cancel()
        this.setData({
          ...patchFromInvite(cached),
          loading: false,
          loaded: true,
          cacheHit: true,
        })
        this.syncShareMenu()
        return
      }
    }

    try {
      const invite = await createSalesInvite({ share_target: 'home' })
      // 先写缓存再判超时：服务端已成功建 token，即使骨架 8s 超时早退，
      // 也必须把 invite 落缓存，否则用户重试会再建一条（重复落库）。
      writeScopedCache(INVITE_CACHE_KEY, invite)
      if (showSkeleton && gate.isTimedOut()) return
      const patch = { ...patchFromInvite(invite), cacheHit: false }
      if (showSkeleton) {
        this.setData(patch)
        gate.finish()
      } else {
        this.setData({ ...patch, loading: false, loaded: true })
      }
      this.syncShareMenu()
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
        this.syncShareMenu()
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
      this.syncShareMenu()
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

  /** 重新生成是显式动作：绕过缓存强制创建新 token（旧 token 自然过期）。 */
  onRegenerate() {
    if (this.data.loading) return
    void this.load(true)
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
