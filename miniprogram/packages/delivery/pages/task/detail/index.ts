/**
 * 配送任务详情（`GET /delivery-tasks/{task_no}`）。
 *
 * 展示任务概要、路线、收货信息、交接历史（空态「等待派单」）与签收明细；
 * 操作按钮按后端 `allowed_actions` 渲染（开始配送 / 转单 / 异常 / 签收）。
 * 开始配送带幂等键（重试复用同一把），409 读顶层 `current_status` / `allowed_actions` 刷新。
 */

import {
  CourierTaskDetail,
  downloadPublicImage,
  fetchCourierTask,
  rejectTransfer,
  startTask,
} from '../../../../../utils/api'
import { resolvePublicFileImage } from '../../../../../utils/catalog'
import { DatasetEvent } from '../../../../../utils/events'
import {
  deliveryTaskStatusText,
  deliveryTaskStatusTone,
  formatDateTime,
  slotText,
  transferStatusText,
} from '../../../../../utils/format'
import { fenToYuan } from '../../../../../utils/money'
import { getReduceMotion } from '../../../../../utils/reduceMotion'
import {
  describeError,
  isApiError,
  isSessionTerminated,
  newIdempotencyKey,
} from '../../../../../utils/request'
import { skeletonGateFor, SkeletonHostPage } from '../../../../../utils/skeleton'

interface TransferView {
  request_id: number
  text: string
  time_text: string
  /** 仅本人发起且仍 pending 的申请才有「撤回转单」入口（后端同端点 reject）。 */
  can_withdraw: boolean
  /** 凭证图片公开 file_id（0031）；0 = 无凭证。 */
  proof_file_id: number
  /** 凭证图片回显路径（resolvePublicFileImage 异步填充，空串=加载中/无）。 */
  proof_image_path: string
}

interface SignView {
  signer_name: string
  signed_at_text: string
  actual_collected_text: string
  recovery_text: string
  items_text: string
}

interface GoodsView {
  order_item_id: number
  product_name: string
  spec_text: string
  unit_name: string
  qty: number
  image_key: string
  image_path: string
}

interface HistoryView {
  key: string
  at_text: string
  event_text: string
  result_text: string
  operator_text: string
}

interface DetailView {
  task_no: string
  order_no: string
  status_text: string
  status_tone: string
  warehouse_name: string
  customer_company: string
  store_short_name: string
  receiver: string
  receiver_phone: string
  receiver_address: string
  delivery_area: string
  route_meta: string
  slot_text: string
  box_text: string
  weight_text: string
  courier_fee_text: string
  show_fee: boolean
  receivable_text: string
  is_cod: boolean
  abnormal_reason: string
  remark_text: string
  started_text: string
  signed_text: string
  items: GoodsView[]
  history: HistoryView[]
  transfers: TransferView[]
  sign: SignView | null
  can_start: boolean
  can_transfer: boolean
  can_reject: boolean
  can_sign: boolean
}

function historyEventText(event: string): string {
  switch (event) {
    case 'grab_published':
      return '发布抢单'
    case 'grab_withdrawn':
      return '撤回抢单'
    case 'delivery_assigned':
      return '指派配送'
    case 'delivery_started':
      return '开始配送'
    case 'signed':
      return '签收完成'
    case 'rejected':
      return '拒收 / 异常'
    default:
      return event
  }
}

interface DetailData {
  taskNo: string
  loading: boolean
  detail: DetailView | null
  starting: boolean
  startKey: string
  errorMessage: string
  requestId: string
  loadError: string
  noticeMessage: string
  errorKind: string
  forbidden: boolean
  /** 交接历史骨架数组：空数组=单行占位（等待派单），1 项=单条历史，N 项=N 条历史。 */
  historySkeletonRows: number[]
  showFee: boolean
  reduceMotion: boolean
  skeletonState: string
  skeletonSlow: boolean
  timedOut: boolean
  /** 正在撤回的转单申请 id；0 表示空闲（与 detail 解耦，刷新不清空撤回中的键）。 */
  withdrawingRequestId: number
  withdrawKey: string
}

function isOfflineError(error: unknown): boolean {
  return (
    error !== null &&
    typeof error === 'object' &&
    (error as { status?: unknown }).status === 0
  )
}

function toView(task: CourierTaskDetail): DetailView {
  const actions = task.allowed_actions
  const productNames: Record<number, string> = {}
  task.items.forEach((item) => {
    productNames[item.order_item_id] = item.product_name
  })
  const sign: SignView | null =
    task.sign === null
      ? null
      : {
          signer_name: task.sign.signer_name,
          signed_at_text: formatDateTime(task.sign.signed_at),
          actual_collected_text: `¥${fenToYuan(task.sign.actual_collected_cent)}`,
          recovery_text:
            task.sign.recovery_items.length === 0
              ? '无'
              : task.sign.recovery_items
                  .map(
                    (item) =>
                      `${item.product_name} × ${item.qty}（¥${fenToYuan(item.amount_cent)}）`,
                  )
                  .join('、'),
          items_text:
            task.sign.items.length === 0
              ? '—'
              : task.sign.items
                  .map(
                    (item) =>
                      `${productNames[item.order_item_id] ?? `#${item.order_item_id}`} 实收 ${item.qty_received}`,
                  )
                  .join('、'),
        }
  const routeParts: string[] = []
  if (task.distance_km !== null) routeParts.push(`约 ${task.distance_km} km`)
  if (task.eta_minutes !== null) routeParts.push(`${task.eta_minutes} 分钟`)
  return {
    task_no: task.task_no,
    order_no: task.order_no,
    status_text: deliveryTaskStatusText(task.status),
    status_tone: deliveryTaskStatusTone(task.status),
    warehouse_name: task.warehouse_name,
    customer_company: task.customer_company,
    store_short_name: task.store_short_name === undefined ? '' : task.store_short_name,
    receiver: task.receiver,
    receiver_phone: task.receiver_phone === null ? '' : task.receiver_phone,
    receiver_address: task.receiver_address,
    delivery_area: task.delivery_area === null ? '—' : task.delivery_area,
    route_meta: routeParts.join(' · '),
    slot_text: slotText(task.expected_slot),
    box_text: `${task.box_count} 件`,
    weight_text: task.estimated_weight_kg === null ? '—' : `${task.estimated_weight_kg} kg`,
    courier_fee_text:
      task.courier_fee_cent === null ? '—' : `¥${fenToYuan(task.courier_fee_cent)}`,
    show_fee: task.courier_fee_cent !== null,
    receivable_text:
      task.receivable_cent > 0 ? `¥${fenToYuan(task.receivable_cent)}` : '在线已付',
    is_cod: task.receivable_cent > 0,
    abnormal_reason: task.abnormal_reason === null ? '' : task.abnormal_reason,
    remark_text:
      task.remark === undefined || task.remark === null || task.remark.trim() === ''
        ? '—'
        : task.remark,
    started_text: formatDateTime(task.started_at),
    signed_text: formatDateTime(task.signed_at),
    items: (task.items === undefined ? [] : task.items).map((item) => ({
      order_item_id: item.order_item_id,
      product_name: item.product_name,
      spec_text: item.spec_text,
      unit_name: item.unit_name,
      qty: item.qty,
      image_key: item.image_key === undefined || item.image_key === null ? '' : item.image_key,
      image_path: '',
    })),
    history: (task.history === undefined ? [] : task.history).map((entry, index) => ({
      key: `h-${index}`,
      at_text: formatDateTime(entry.at),
      event_text: historyEventText(entry.event),
      result_text: entry.result,
      operator_text: entry.operator === null || entry.operator === '' ? '系统' : entry.operator,
    })),
    transfers: task.transfers.map((item) => ({
      request_id: item.request_id,
      text: `${item.initiated_by === 'staff' ? '后台强制' : '配送员申请'} · ${transferStatusText(item.status)} · ${item.reason}`,
      time_text: `创建 ${formatDateTime(item.created_at)}${
        item.decided_at === null ? '' : ` · 决定 ${formatDateTime(item.decided_at)}`
      }`,
      // 后端同一 `POST /transfer-requests/{id}/reject` 端点按操作者落终态：
      // 申请人撤回 → withdrawn，接收方拒绝 → rejected；只有 pending 且由本人发起才给入口。
      can_withdraw: item.status === 'pending' && item.from_courier_id === (task.courier_id ?? 0),
      // 0031：转单申请凭证图片；null/undefined → 0（WXML 按 proof_file_id>0 判断显隐）。
      proof_file_id: item.proof_file_id === null || item.proof_file_id === undefined ? 0 : item.proof_file_id,
      proof_image_path: '',
    })),
    sign,
    can_start: actions.indexOf('start') >= 0,
    // pending 转出期间（本人已有 pending 申请）隐藏底部「转单」入口：再建一条必吃 409，
    // 用户应通过行内「撤回转单」处理旧申请。撤回入口在 transfers[] 行内，不受此限制。
    can_transfer:
      actions.indexOf('transfer') >= 0 &&
      !task.transfers.some(
        (item) => item.status === 'pending' && item.from_courier_id === (task.courier_id ?? 0),
      ),
    can_reject: actions.indexOf('reject') >= 0,
    can_sign: actions.indexOf('sign') >= 0,
  }
}

Page({
  data: {
    taskNo: '',
    loading: true,
    detail: null,
    starting: false,
    startKey: '',
    errorMessage: '',
    requestId: '',
    loadError: '',
    noticeMessage: '',
    errorKind: '',
    forbidden: false,
    historySkeletonRows: [],
    showFee: false,
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
    withdrawingRequestId: 0,
    withdrawKey: '',
  } as DetailData,

  onLoad(query: Record<string, string | undefined>) {
    const taskNo = query.task_no === undefined ? '' : decodeURIComponent(query.task_no)
    this.setData({ taskNo, reduceMotion: getReduceMotion() })
    if (taskNo === '') {
      this.setData({ loading: false, loadError: '缺少任务号' })
      return
    }
    void this.load()
  },

  onShow() {
    this.setData({ reduceMotion: getReduceMotion() })
    if (this.data.taskNo !== '' && this.data.detail !== null) {
      void this.load()
    }
  },

  onPullDownRefresh() {
    void this.load().then(() => wx.stopPullDownRefresh())
  },

  async load(keepError = false) {
    const showSkeleton = this.data.detail === null
    const gate = skeletonGateFor(
      this as unknown as SkeletonHostPage,
      () => {
        this.setData({ loading: false, timedOut: true })
      },
      () => {
        this.setData({ loading: false })
      },
    )
    if (showSkeleton) {
      gate.start()
    } else {
      gate.cancel()
      this.setData({ skeletonState: 'done' })
    }
    this.setData(
      keepError
        ? {
            loading: true,
            timedOut: false,
            skeletonSlow: false,
            loadError: '',
            noticeMessage: '',
            errorKind: '',
            forbidden: false,
          }
        : {
            loading: true,
            timedOut: false,
            skeletonSlow: false,
            loadError: '',
            noticeMessage: '',
            errorKind: '',
            forbidden: false,
            errorMessage: '',
            requestId: '',
          },
    )
    try {
      const task = await fetchCourierTask(this.data.taskNo)
      if (showSkeleton && gate.isTimedOut()) return
      const view = toView(task)
      const historySkeletonRows = Array.from({ length: view.transfers.length }, (_, index) => index + 1)
      if (showSkeleton) {
        this.setData({
          detail: view,
          historySkeletonRows,
          showFee: view.show_fee,
          loadError: '',
          noticeMessage: '',
          forbidden: false,
        })
        gate.finish()
      } else {
        this.setData({
          detail: view,
          historySkeletonRows,
          showFee: view.show_fee,
          loading: false,
          loadError: '',
          noticeMessage: '',
          forbidden: false,
        })
      }
      this.loadItemImages(view)
      void this.loadTransferProofImages(view)
    } catch (error) {
      if (isSessionTerminated(error)) return
      if (showSkeleton && gate.isTimedOut()) return
      if (isApiError(error) && (error.status === 403 || error.status === 404)) {
        // 越权/不存在统一 E3，不暴露「任务不存在」。
        if (showSkeleton) gate.cancel()
        this.setData({
          forbidden: true,
          detail: null,
          loading: false,
          loadError: '',
          noticeMessage: '',
          errorMessage: '',
          requestId: '',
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
          skeletonState: 'done',
          errorKind,
          loadError: view.message,
          requestId: view.request_id,
        })
      } else {
        // 有缓存内容时静默刷新失败：保留内容 + 顶部提示条。
        this.setData({
          loading: false,
          errorKind,
          noticeMessage: view.message,
          requestId: view.request_id,
        })
      }
    }
  },

  async loadItemImages(view: DetailView) {
    if (view.items.every((item) => item.image_key === '')) return
    const detail = this.data.detail
    if (detail === null || detail.task_no !== view.task_no) return
    const items = await Promise.all(
      view.items.map(async (item) => ({
        ...item,
        image_path: await resolvePublicFileImage(item.image_key, downloadPublicImage, true),
      })),
    )
    const current = this.data.detail
    if (current === null || current.task_no !== view.task_no) return
    this.setData({ detail: { ...current, items } })
  },

  /** 0031：回显转单申请凭证图片（沿用公开 file id 与 /api/v1/files/<id>）。 */
  async loadTransferProofImages(view: DetailView) {
    if (view.transfers.every((item) => item.proof_file_id === 0)) return
    const detail = this.data.detail
    if (detail === null || detail.task_no !== view.task_no) return
    const transfers = await Promise.all(
      view.transfers.map(async (item) => ({
        ...item,
        proof_image_path:
          item.proof_file_id === 0
            ? ''
            : await resolvePublicFileImage(String(item.proof_file_id), downloadPublicImage, true),
      })),
    )
    const current = this.data.detail
    if (current === null || current.task_no !== view.task_no) return
    this.setData({ detail: { ...current, transfers } })
  },

  goFees() {
    wx.navigateTo({ url: '/packages/delivery/pages/fees/index' })
  },

  /** 0031：预览转单申请凭证图片。 */
  onPreviewTransferProof(event: DatasetEvent<{ src: string }>) {
    const src = event.currentTarget.dataset.src
    if (src === '') return
    wx.previewImage({ current: src, urls: [src] })
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },

  retry() {
    void this.load()
  },

  async onStart() {
    if (this.data.starting || this.data.taskNo === '') return
    const key = this.data.startKey !== '' ? this.data.startKey : newIdempotencyKey('start')
    this.setData({ starting: true, startKey: key, errorMessage: '', requestId: '' })
    try {
      await startTask(this.data.taskNo, key)
      this.setData({ starting: false, startKey: '' })
      wx.showToast({ title: '已开始配送', icon: 'success' })
      await this.load()
    } catch (error) {
      if (isApiError(error) && error.status === 409) {
        const current = error.current_status === undefined ? '' : error.current_status
        const allowed = error.allowed_actions === undefined ? [] : error.allowed_actions
        const retryable = allowed.indexOf('start') >= 0
        this.setData({ starting: false, startKey: '' })
        wx.showToast({
          title: retryable
            ? '状态已刷新，请重试'
            : `任务状态已变为「${deliveryTaskStatusText(current)}」`,
          icon: 'none',
        })
        await this.load()
        return
      }
      if (isSessionTerminated(error)) return
      if (isApiError(error) && error.status === 422) {
        this.setData({ starting: false, startKey: '' })
      } else {
        // 网络/5xx 保留幂等键，重试复用同一把键。
        this.setData({ starting: false })
      }
      const view = describeError(error)
      this.setData({ errorMessage: view.message, requestId: view.request_id })
      if (isApiError(error) && error.status === 403) {
        // 业务 403 留在页面提示并刷新任务（不登出）。
        this.setData({ startKey: '' })
        void this.load(true)
      }
    }
  },

  goTransfer() {
    wx.navigateTo({
      url: `/packages/delivery/pages/transfer/index?task_no=${encodeURIComponent(this.data.taskNo)}`,
    })
  },

  /**
   * 撤回转单：申请人对本人发起的 pending 申请调用 `POST /transfer-requests/{id}/reject`，
   * 后端按操作者落终态 `withdrawn`；成功后刷新任务详情（申请行随之变「已撤回」）。
   * 409 读顶层 `current_status` / `allowed_actions` 后同样刷新（与开始配送同口径）。
   */
  async onWithdrawTransfer(event: DatasetEvent<{ requestId: number }>) {
    if (this.data.withdrawingRequestId !== 0) return
    const requestId = event.currentTarget.dataset.requestId
    const key =
      this.data.withdrawKey !== '' ? this.data.withdrawKey : newIdempotencyKey('transfer-reject')
    this.setData({ withdrawingRequestId: requestId, withdrawKey: key, errorMessage: '', requestId: '' })
    try {
      await rejectTransfer(requestId, key)
      this.setData({ withdrawingRequestId: 0, withdrawKey: '' })
      wx.showToast({ title: '已撤回转单', icon: 'success' })
      await this.load()
    } catch (error) {
      if (isApiError(error) && error.status === 409) {
        const current = error.current_status === undefined ? '' : error.current_status
        this.setData({ withdrawingRequestId: 0, withdrawKey: '' })
        wx.showToast({
          title: current === '' ? '转单状态已变更，请刷新' : `任务状态已变为「${deliveryTaskStatusText(current)}」`,
          icon: 'none',
        })
        await this.load()
        return
      }
      if (isSessionTerminated(error)) return
      if (isApiError(error) && error.status === 422) {
        this.setData({ withdrawingRequestId: 0, withdrawKey: '' })
      } else {
        this.setData({ withdrawingRequestId: 0 })
      }
      const view = describeError(error)
      this.setData({ errorMessage: view.message, requestId: view.request_id })
      if (isApiError(error) && error.status === 403) {
        this.setData({ withdrawKey: '' })
        void this.load(true)
      }
    }
  },

  goReject() {
    wx.navigateTo({
      url: `/packages/delivery/pages/reject/index?task_no=${encodeURIComponent(this.data.taskNo)}`,
    })
  },

  goSign() {
    wx.navigateTo({
      url: `/packages/delivery/pages/sign/index?task_no=${encodeURIComponent(this.data.taskNo)}`,
    })
  },

  /** E3 出口：回到配送员工作台。 */
  goWorkbench() {
    wx.reLaunch({ url: '/packages/delivery/pages/home/index' })
  },
})
