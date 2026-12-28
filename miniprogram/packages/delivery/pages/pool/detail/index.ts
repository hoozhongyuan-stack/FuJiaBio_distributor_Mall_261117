/**
 * 抢单大厅池内只读详情（`GET /delivery-tasks/{task_no}/pool-detail`）。
 *
 * 按 C17 裁决复用任务详情展示字段（任务号、客户公司恒显 + 门店简称条件显、地址、件数、
 * 金额、期望时段、备注等），领取前隐藏客户手机号（后端 `receiver_phone` 固定为 null，
 * 页面不映射不展示）。只读；底部保留「抢单」（幂等键同一次重试复用，409 读顶层
 * `current_status`/`allowed_actions`，缺失时用「手慢了，该单已被抢走」兜底）与「返回」
 * （抢单进行中拦截返回）。抢单接口语义不变。
 */

import {
  downloadPublicImage,
  fetchPoolTaskDetail,
  grabTask,
  PoolTaskDetail,
} from '../../../../../utils/api'
import { resolvePublicFileImage } from '../../../../../utils/catalog'
import { deliveryTaskStatusText, deliveryTaskStatusTone, slotText } from '../../../../../utils/format'
import { fenToYuan } from '../../../../../utils/money'
import { getReduceMotion } from '../../../../../utils/reduceMotion'
import {
  describeError,
  isApiError,
  isSessionTerminated,
  newIdempotencyKey,
} from '../../../../../utils/request'
import { skeletonGateFor, SkeletonHostPage } from '../../../../../utils/skeleton'

interface GoodsView {
  order_item_id: number
  product_name: string
  spec_text: string
  unit_name: string
  qty: number
  image_key: string
  image_path: string
}

interface PoolDetailView {
  task_no: string
  order_no: string
  status_text: string
  status_tone: string
  warehouse_name: string
  customer_company: string
  store_short_name: string
  receiver: string
  receiver_address: string
  delivery_area: string
  route_meta: string
  slot_text: string
  box_text: string
  weight_text: string
  amount_text: string
  is_cod: boolean
  courier_fee_text: string
  show_fee: boolean
  remark_text: string
  items: GoodsView[]
  can_grab: boolean
}

interface PoolDetailData {
  taskNo: string
  loading: boolean
  detail: PoolDetailView | null
  grabbing: boolean
  grabKey: string
  errorMessage: string
  requestId: string
  loadError: string
  noticeMessage: string
  errorKind: string
  unavailable: boolean
  unavailableMessage: string
  missingTaskNo: boolean
  unloaded: boolean
  showFee: boolean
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

function toView(task: PoolTaskDetail): PoolDetailView {
  const remark = typeof task.remark === 'string' ? task.remark.trim() : ''
  const address = typeof task.receiver_address === 'string' ? task.receiver_address : ''
  const area = task.delivery_area === null || task.delivery_area === undefined ? '' : task.delivery_area
  const routeParts: string[] = []
  if (area !== '') routeParts.push(area)
  return {
    task_no: task.task_no,
    order_no: task.order_no,
    status_text: deliveryTaskStatusText(task.status),
    status_tone: deliveryTaskStatusTone(task.status),
    warehouse_name: task.warehouse_name,
    customer_company: task.customer_company,
    store_short_name: typeof task.store_short_name === 'string' ? task.store_short_name.trim() : '',
    receiver: task.receiver,
    receiver_address: address,
    delivery_area: area,
    route_meta: routeParts.join(' · '),
    slot_text: slotText(task.expected_slot),
    box_text: `${task.box_count} 件`,
    weight_text:
      task.estimated_weight_kg === null || task.estimated_weight_kg === undefined
        ? '—'
        : `${task.estimated_weight_kg} kg`,
    amount_text:
      task.receivable_cent > 0 ? `¥${fenToYuan(task.receivable_cent)}` : '在线已付',
    is_cod: task.receivable_cent > 0,
    courier_fee_text:
      task.courier_fee_cent === null || task.courier_fee_cent === undefined
        ? '—'
        : `¥${fenToYuan(task.courier_fee_cent)}`,
    show_fee: task.courier_fee_cent !== null && task.courier_fee_cent !== undefined,
    remark_text: remark === '' ? '—' : remark,
    items: (task.items === undefined ? [] : task.items).map((item) => ({
      order_item_id: item.order_item_id,
      product_name: item.product_name,
      spec_text: item.spec_text,
      unit_name: item.unit_name,
      qty: item.qty,
      image_key:
        item.image_key === undefined || item.image_key === null ? '' : item.image_key,
      image_path: '',
    })),
    can_grab: task.allowed_actions.indexOf('grab') >= 0,
  }
}

Page({
  data: {
    taskNo: '',
    loading: true,
    detail: null,
    grabbing: false,
    grabKey: '',
    errorMessage: '',
    requestId: '',
    loadError: '',
    noticeMessage: '',
    errorKind: '',
    unavailable: false,
    unavailableMessage: '',
    missingTaskNo: false,
    unloaded: false,
    showFee: false,
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
  } as PoolDetailData,

  onLoad(query: Record<string, string | undefined>) {
    const taskNo = query.task_no === undefined ? '' : decodeURIComponent(query.task_no)
    this.setData({ taskNo, reduceMotion: getReduceMotion() })
    if (taskNo === '') {
      this.setData({
        loading: false,
        skeletonState: 'done',
        loadError: '缺少任务号',
        missingTaskNo: true,
      })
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

  onUnload() {
    this.setData({ unloaded: true })
  },

  onPullDownRefresh() {
    void this.load().then(() => wx.stopPullDownRefresh())
  },

  async load(keepError = false) {
    if (this.data.taskNo === '') return
    const showSkeleton = this.data.detail === null && !this.data.unavailable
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
            unavailable: false,
            unavailableMessage: '',
          }
        : {
            loading: true,
            timedOut: false,
            skeletonSlow: false,
            loadError: '',
            noticeMessage: '',
            errorKind: '',
            unavailable: false,
            unavailableMessage: '',
            errorMessage: '',
            requestId: '',
          },
    )
    try {
      const task = await fetchPoolTaskDetail(this.data.taskNo)
      if (showSkeleton && gate.isTimedOut()) return
      const view = toView(task)
      if (showSkeleton) {
        this.setData({
          detail: view,
          showFee: view.show_fee,
          loadError: '',
          noticeMessage: '',
          unavailable: false,
          missingTaskNo: false,
          errorMessage: '',
          requestId: '',
        })
        gate.finish()
      } else {
        this.setData({
          detail: view,
          showFee: view.show_fee,
          loading: false,
          loadError: '',
          noticeMessage: '',
          unavailable: false,
          missingTaskNo: false,
          errorMessage: '',
          requestId: '',
        })
      }
      this.loadItemImages(view)
    } catch (error) {
      if (isSessionTerminated(error)) return
      if (showSkeleton && gate.isTimedOut()) return
      if (isApiError(error) && error.status === 409) {
        if (showSkeleton) gate.cancel()
        const current = error.current_status === undefined ? '' : error.current_status
        this.setData({
          detail: null,
          loading: false,
          skeletonState: showSkeleton ? 'done' : this.data.skeletonState,
          unavailable: true,
          unavailableMessage:
            current === ''
              ? '手慢了，该单已被抢走'
              : `任务状态已变更为「${deliveryTaskStatusText(current)}」，当前不可抢`,
          loadError: '',
          noticeMessage: '',
          errorKind: '',
          errorMessage: '',
          requestId: '',
        })
        return
      }
      if (isApiError(error) && (error.status === 403 || error.status === 404)) {
        if (showSkeleton) gate.cancel()
        this.setData({
          detail: null,
          loading: false,
          skeletonState: showSkeleton ? 'done' : this.data.skeletonState,
          unavailable: true,
          unavailableMessage: '任务不存在或当前不可查看',
          loadError: '',
          noticeMessage: '',
          errorKind: '',
          errorMessage: '',
          requestId: '',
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
        this.setData({
          loading: false,
          errorKind,
          noticeMessage: view.message,
          requestId: view.request_id,
        })
      }
    }
  },

  async loadItemImages(view: PoolDetailView) {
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

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },

  retry() {
    void this.load()
  },

  goBack() {
    if (this.data.grabbing) return
    wx.navigateBack({
      delta: 1,
      fail: () => wx.redirectTo({ url: '/packages/delivery/pages/pool/index' }),
    })
  },

  async onGrab() {
    if (this.data.grabbing || this.data.taskNo === '') return
    const taskNo = this.data.taskNo
    const key = this.data.grabKey !== '' ? this.data.grabKey : newIdempotencyKey('grab')
    this.setData({ grabbing: true, grabKey: key, errorMessage: '', requestId: '' })
    try {
      await grabTask(taskNo, key)
      this.setData({ grabbing: false, grabKey: '' })
      // 抢单进行中用户经系统返回离开本页后，回调不得再把大厅替换成任务详情（栈错乱）。
      if (this.data.unloaded) return
      wx.showToast({ title: '抢单成功', icon: 'success' })
      wx.redirectTo({
        url: `/packages/delivery/pages/task/detail/index?task_no=${encodeURIComponent(taskNo)}`,
      })
    } catch (error) {
      // 已卸载（系统返回离开本页）时失败回调不再 toast / 不再刷新 / 不再 setData 错误。
      if (this.data.unloaded) {
        this.setData({ grabbing: false, grabKey: '' })
        return
      }
      if (isApiError(error) && error.status === 409) {
        const current = error.current_status === undefined ? '' : error.current_status
        const allowed = error.allowed_actions === undefined ? [] : error.allowed_actions
        const stillGrabbable = allowed.indexOf('grab') >= 0
        this.setData({ grabbing: false, grabKey: '' })
        const title =
          current === ''
            ? '手慢了，该单已被抢走'
            : stillGrabbable
              ? '任务状态已变更，请刷新后重试'
              : `任务状态已变为「${deliveryTaskStatusText(current)}」，已被他人抢走`
        wx.showToast({ title, icon: 'none' })
        await this.load(true)
        return
      }
      if (isSessionTerminated(error)) return
      if (isApiError(error) && error.status === 422) {
        this.setData({ grabbing: false, grabKey: '' })
      } else {
        this.setData({ grabbing: false })
      }
      const view = describeError(error)
      this.setData({ errorMessage: view.message, requestId: view.request_id })
      if (isApiError(error) && error.status === 403) {
        this.setData({ grabKey: '' })
        void this.load(true)
      }
    }
  },

})
