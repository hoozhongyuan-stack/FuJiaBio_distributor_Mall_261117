/**
 * 抢单大厅：`GET /delivery-tasks?scope=pool`。
 *
 * 按 N1 口径：大厅列表与池内只读详情领取前均隐藏客户手机号（后端 `receiver_phone` 固定 null，
 * 卡片显示「领取后可见」）；点卡片「详情」进入池内只读详情
 * （`GET /delivery-tasks/{task_no}/pool-detail`）；抢单后进入本人任务/详情才可见手机号。
 * 抢单幂等键在同一次重试中复用，409 读响应体顶层 `current_status` / `allowed_actions` 刷新列表（不猜状态）。
 * 停用身份由请求层统一提示「配送身份已停用」并退出任务页。
 *
 * 仓库筛选、4 种排序（综合/距离近/配送费高/送达早）、关键词搜索与可抢单计数行
 * 均在前端基于已加载分页数据完成；`courier_fee_cent` 为配送员收益快照，null 显示「—」。
 */

import { DeliveryTask, fetchDeliveryTasks, grabTask } from '../../../../utils/api'
import {
  filterByKeyword,
  filterByWarehouse,
  POOL_SORT_OPTIONS,
  PoolSortOption,
  sortPoolItems,
  warehouseOptionsOf,
} from '../../../../utils/delivery'
import { DatasetEvent, InputEvent } from '../../../../utils/events'
import { deliveryTaskStatusText, slotText } from '../../../../utils/format'
import { fenToYuan } from '../../../../utils/money'
import { getReduceMotion } from '../../../../utils/reduceMotion'
import { describeError, isApiError, isSessionTerminated, newIdempotencyKey } from '../../../../utils/request'
import { skeletonGateFor, SkeletonHostPage } from '../../../../utils/skeleton'

interface PoolTaskView {
  task_no: string
  order_no: string
  customer_company: string
  warehouse_name: string
  receiver: string
  receiver_address: string
  delivery_area: string
  slot_text: string
  box_text: string
  weight_text: string
  distance_text: string
  courier_fee_text: string
  receivable_text: string
  is_cod: boolean
  search_text: string
  distance_km: number | null
  eta_minutes: number | null
  courier_fee_cent: number | null
  expected_slot: string | null
}

interface PoolData {
  allItems: PoolTaskView[]
  items: PoolTaskView[]
  keyword: string
  warehouseOptions: string[]
  warehouseIndex: number
  sortOptions: PoolSortOption[]
  sortIndex: number
  showFee: boolean
  loading: boolean
  loaded: boolean
  page: number
  total: number
  hasMore: boolean
  loadingMore: boolean
  grabbingTaskNo: string
  grabKey: string
  grabKeyTaskNo: string
  errorMessage: string
  requestId: string
  loadError: string
  noticeMessage: string
  errorKind: string
  reduceMotion: boolean
  skeletonState: string
  skeletonSlow: boolean
  timedOut: boolean
  /** 是否处于筛选态（仓库/关键词/排序非默认）。 */
  isFiltered: boolean
}

function isOfflineError(error: unknown): boolean {
  return (
    error !== null &&
    typeof error === 'object' &&
    (error as { status?: unknown }).status === 0
  )
}

function sortOptionsFor(hasFee: boolean): PoolSortOption[] {
  return POOL_SORT_OPTIONS.filter((option) => option.key !== 'fee' || hasFee)
}

const PAGE_SIZE = 20

function toView(task: DeliveryTask): PoolTaskView {
  const feeCent = task.courier_fee_cent
  const feeText = feeCent === null ? '—' : `¥${fenToYuan(feeCent)}`
  const distanceParts: string[] = []
  if (task.distance_km !== null) distanceParts.push(`约 ${task.distance_km} km`)
  if (task.eta_minutes !== null) distanceParts.push(`${task.eta_minutes} 分钟`)
  const distanceText = distanceParts.length === 0 ? '距离未知' : distanceParts.join(' · ')
  const slot = task.expected_slot
  return {
    task_no: task.task_no,
    order_no: task.order_no,
    customer_company: task.customer_company,
    warehouse_name: task.warehouse_name,
    receiver: task.receiver,
    receiver_address: task.receiver_address,
    delivery_area: task.delivery_area === null ? '' : task.delivery_area,
    slot_text: slotText(task.expected_slot),
    box_text: `${task.box_count} 件`,
    weight_text: task.estimated_weight_kg === null ? '—' : `${task.estimated_weight_kg} kg`,
    distance_text: distanceText,
    courier_fee_text: feeText,
    receivable_text:
      task.receivable_cent > 0 ? `¥${fenToYuan(task.receivable_cent)}` : '在线已付',
    is_cod: task.receivable_cent > 0,
    search_text: [
      task.task_no,
      task.order_no,
      task.customer_company,
      task.warehouse_name,
      task.receiver,
      task.receiver_address,
      task.delivery_area === null ? '' : task.delivery_area,
    ].join(' '),
    distance_km: task.distance_km,
    eta_minutes: task.eta_minutes,
    courier_fee_cent: feeCent,
    expected_slot: slot,
  }
}

Page({
  data: {
    allItems: [],
    items: [],
    keyword: '',
    warehouseOptions: ['全部仓库'],
    warehouseIndex: 0,
    // 空数据 / 配送员端费用全为 null 时不留「配送费高」无效排序
    sortOptions: sortOptionsFor(false),
    sortIndex: 0,
    showFee: false,
    loading: false,
    loaded: false,
    page: 1,
    total: 0,
    hasMore: false,
    loadingMore: false,
    grabbingTaskNo: '',
    grabKey: '',
    grabKeyTaskNo: '',
    errorMessage: '',
    requestId: '',
    loadError: '',
    noticeMessage: '',
    errorKind: '',
    reduceMotion: false,
    skeletonState: 'loading',
    skeletonSlow: false,
    timedOut: false,
    isFiltered: false,
  } as PoolData,

  onShow() {
    this.setData({ reduceMotion: getReduceMotion() })
    void this.load(true)
  },

  onPullDownRefresh() {
    void this.load(true).then(() => wx.stopPullDownRefresh())
  },

  applyFilters() {
    const options = this.data.warehouseOptions
    const warehouse = this.data.warehouseIndex <= 0 ? '' : options[this.data.warehouseIndex] ?? ''
    const sortKey = this.data.sortOptions[this.data.sortIndex]?.key ?? 'default'
    const rows = sortPoolItems(
      filterByKeyword(filterByWarehouse(this.data.allItems, warehouse), this.data.keyword),
      sortKey,
    )
    // isFiltered 只含 keyword/warehouse，排序不改变筛选态与计数。
    const isFiltered = this.data.keyword !== '' || this.data.warehouseIndex > 0
    this.setData({ items: rows, isFiltered })
  },

  onKeywordInput(event: InputEvent) {
    this.setData({ keyword: event.detail.value })
    this.applyFilters()
  },

  onSearch() {
    this.applyFilters()
  },

  onWarehouseChange(event: WechatMiniprogram.CustomEvent<{ value: string }>) {
    const index = Number(event.detail.value)
    if (!Number.isSafeInteger(index) || index < 0 || index >= this.data.warehouseOptions.length) {
      return
    }
    this.setData({ warehouseIndex: index })
    this.applyFilters()
  },

  onSortTap(event: DatasetEvent<{ index: number }>) {
    const index = event.currentTarget.dataset.index
    if (!Number.isSafeInteger(index) || index < 0 || index >= this.data.sortOptions.length) return
    this.setData({ sortIndex: index })
    this.applyFilters()
  },

  clearFilter() {
    this.setData({ keyword: '', warehouseIndex: 0, sortIndex: 0 })
    this.applyFilters()
  },

  async load(reset: boolean, keepError = false) {
    if (this.data.loading) return
    const showSkeleton = !this.data.loaded
    const gate = skeletonGateFor(
      this as unknown as SkeletonHostPage,
      () => {
        this.setData({ loading: false, timedOut: true })
      },
      () => {
        // 仅成功退场才置 loaded：失败/超时后保持 E6，重试时重新进入骨架。
        if (this.data.loadError === '' && !this.data.timedOut) {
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
    this.setData(
      keepError
        ? { loading: true, timedOut: false, skeletonSlow: false, loadError: '', noticeMessage: '', errorKind: '' }
        : {
            loading: true,
            timedOut: false,
            skeletonSlow: false,
            loadError: '',
            noticeMessage: '',
            errorKind: '',
            errorMessage: '',
            requestId: '',
          },
    )
    try {
      const pageData = await fetchDeliveryTasks({ scope: 'pool', page: 1, page_size: PAGE_SIZE })
      if (showSkeleton && gate.isTimedOut()) return
      const incoming = pageData.items.map(toView)
      const allItems = reset ? incoming : this.data.allItems.concat(incoming)
      const options = warehouseOptionsOf(allItems)
      const warehouseIndex = Math.min(this.data.warehouseIndex, options.length - 1)
      const warehouse = warehouseIndex <= 0 ? '' : options[warehouseIndex]
      const showFee = allItems.some((item) => item.courier_fee_cent !== null)
      const sortOptions = sortOptionsFor(showFee)
      const prevSortKey = this.data.sortOptions[this.data.sortIndex]?.key ?? 'default'
      const matchedIndex = sortOptions.findIndex((option) => option.key === prevSortKey)
      const sortIndex = matchedIndex >= 0 ? matchedIndex : 0
      const sortKey = sortOptions[sortIndex]?.key ?? 'default'
      const rows = sortPoolItems(
        filterByKeyword(filterByWarehouse(allItems, warehouse), this.data.keyword),
        sortKey,
      )
      const patch = {
        allItems,
        items: rows,
        warehouseOptions: options,
        warehouseIndex,
        showFee,
        sortOptions,
        sortIndex,
        page: pageData.meta.page,
        total: pageData.meta.total,
        hasMore: pageData.meta.page * pageData.meta.page_size < pageData.meta.total,
        loadingMore: false,
        loadError: '',
        noticeMessage: '',
      }
      if (showSkeleton) {
        this.setData(patch)
        gate.finish()
      } else {
        this.setData({
          ...patch,
          loading: false,
          loaded: true,
          errorMessage: keepError ? this.data.errorMessage : '',
          requestId: keepError ? this.data.requestId : '',
        })
      }
    } catch (error) {
      if (isSessionTerminated(error)) return
      if (showSkeleton && gate.isTimedOut()) return
      const view = describeError(error)
      const errorKind = isOfflineError(error) ? 'offline' : 'failed'
      if (showSkeleton) {
        gate.cancel()
        this.setData({
          loading: false,
          loaded: false,
          skeletonState: 'done',
          errorKind,
          loadError: view.message,
          requestId: view.request_id,
        })
      } else {
        // 有缓存内容时静默刷新失败：保留列表 + 顶部提示条。
        this.setData({
          loading: false,
          errorKind,
          noticeMessage: view.message,
          requestId: view.request_id,
        })
      }
    }
  },

  async loadMore() {
    if (this.data.loading || this.data.loadingMore || !this.data.hasMore) return
    this.setData({ loadingMore: true, errorMessage: '', requestId: '' })
    try {
      const pageData = await fetchDeliveryTasks({
        scope: 'pool',
        page: this.data.page + 1,
        page_size: PAGE_SIZE,
      })
      const incoming = pageData.items.map(toView)
      const allItems = this.data.allItems.concat(incoming)
      const options = warehouseOptionsOf(allItems)
      const warehouseIndex = Math.min(this.data.warehouseIndex, options.length - 1)
      const warehouse = warehouseIndex <= 0 ? '' : options[warehouseIndex]
      const showFee = allItems.some((item) => item.courier_fee_cent !== null)
      const sortOptions = sortOptionsFor(showFee)
      const prevSortKey = this.data.sortOptions[this.data.sortIndex]?.key ?? 'default'
      const matchedIndex = sortOptions.findIndex((option) => option.key === prevSortKey)
      const sortIndex = matchedIndex >= 0 ? matchedIndex : 0
      const sortKey = sortOptions[sortIndex]?.key ?? 'default'
      const rows = sortPoolItems(
        filterByKeyword(filterByWarehouse(allItems, warehouse), this.data.keyword),
        sortKey,
      )
      this.setData({
        allItems,
        items: rows,
        warehouseOptions: options,
        warehouseIndex,
        showFee,
        sortOptions,
        sortIndex,
        page: pageData.meta.page,
        total: pageData.meta.total,
        hasMore: pageData.meta.page * pageData.meta.page_size < pageData.meta.total,
        loadingMore: false,
      })
    } catch (error) {
      if (isSessionTerminated(error)) return
      const view = describeError(error)
      this.setData({
        loadingMore: false,
        errorMessage: view.message,
        requestId: view.request_id,
      })
    }
  },

  copyRequestId() {
    if (this.data.requestId === '') return
    wx.setClipboardData({ data: this.data.requestId })
  },

  retry() {
    void this.load(true)
  },

  onOpenDetail(event: DatasetEvent<{ taskNo: string }>) {
    if (this.data.grabbingTaskNo !== '') {
      wx.showToast({ title: '抢单处理中，请稍候', icon: 'none' })
      return
    }
    const taskNo = event.currentTarget.dataset.taskNo
    if (taskNo === undefined || taskNo === '') return
    wx.navigateTo({
      url: `/packages/delivery/pages/pool/detail/index?task_no=${encodeURIComponent(taskNo)}`,
    })
  },

  async onGrab(event: DatasetEvent<{ taskNo: string }>) {
    if (this.data.grabbingTaskNo !== '') {
      wx.showToast({ title: '抢单处理中，请稍候', icon: 'none' })
      return
    }
    const taskNo = event.currentTarget.dataset.taskNo
    const key =
      this.data.grabKey !== '' && this.data.grabKeyTaskNo === taskNo
        ? this.data.grabKey
        : newIdempotencyKey('grab')
    this.setData({
      grabbingTaskNo: taskNo,
      grabKey: key,
      grabKeyTaskNo: taskNo,
      errorMessage: '',
      requestId: '',
    })
    try {
      await grabTask(taskNo, key)
      this.setData({ grabbingTaskNo: '', grabKey: '', grabKeyTaskNo: '' })
      wx.showToast({ title: '抢单成功', icon: 'success' })
      wx.navigateTo({
        url: `/packages/delivery/pages/task/detail/index?task_no=${encodeURIComponent(taskNo)}`,
      })
    } catch (error) {
      if (isApiError(error) && error.status === 409) {
        const current = error.current_status === undefined ? '' : error.current_status
        const allowed = error.allowed_actions === undefined ? [] : error.allowed_actions
        const stillGrabbable = allowed.indexOf('grab') >= 0
        this.setData({ grabbingTaskNo: '', grabKey: '', grabKeyTaskNo: '' })
        const title =
          current === ''
            ? '手慢了，该单已被抢走'
            : stillGrabbable
              ? '任务状态已变更，请刷新后重试'
              : `任务状态已变为「${deliveryTaskStatusText(current)}」，已被他人抢走`
        wx.showToast({ title, icon: 'none' })
        void this.load(true)
        return
      }
      if (isSessionTerminated(error)) return
      if (isApiError(error) && error.status === 422) {
        this.setData({ grabbingTaskNo: '', grabKey: '', grabKeyTaskNo: '' })
      } else {
        // 网络/5xx 保留幂等键，重试复用同一把键。
        this.setData({ grabbingTaskNo: '' })
      }
      const view = describeError(error)
      this.setData({ errorMessage: view.message, requestId: view.request_id })
      // 非 409 失败就近提示（toast），不只留在页首错误条。
      wx.showToast({ title: view.message, icon: 'none' })
      if (isApiError(error) && error.status === 403) {
        // 业务 403 留在页面提示并刷新数据（不登出）。
        this.setData({ grabKey: '', grabKeyTaskNo: '' })
        void this.load(true, true)
      }
    }
  },
})
