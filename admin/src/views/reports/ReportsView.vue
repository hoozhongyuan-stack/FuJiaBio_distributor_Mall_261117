<script setup lang="ts">
/**
 * 经营报表与异步导出（M5-04）。
 *
 * - 报表查询（`report.view`）：S16 口径维持现状，只做日订单/日库存（不做商品/客户维度）；成本字段按
 *   `cost.view` + 权限组 `can_view_cost` 双条件返回（缺一为 null，页面隐藏成本列）；
 * - 重算与快照确认（`report.manage`）：已确认期间不可变（409 平铺 current_status 提示后刷新）；
 * - 导出任务（独立授权 `export.execute`）：创建 pending 任务，后台 worker 异步生成 CSV 私有文件；
 *   仅本人任务可见，下载按创建人 + `export.execute` 鉴权；失败任务可重试且不重复产物。
 */
import { computed, onUnmounted, reactive, ref, watch } from 'vue'
import { ElMessage } from 'element-plus'
import { useRoute, useRouter } from 'vue-router'

import {
  confirmReportSnapshot,
  createExportJob,
  downloadExportFile,
  fetchDailyOrders,
  fetchDailyStock,
  fetchExportJobs,
  fetchReportSnapshots,
  rebuildReport,
  retryExportJob,
} from '@/api/endpoints'
import { ApiError, newIdempotencyKey } from '@/api/http'
import type {
  DailyOrderReportRow,
  DailyStockReportRow,
  ExportJob,
  ExportJobFilters,
  ReportSnapshot,
} from '@/api/types'
import TableSkeleton from '@/components/TableSkeleton.vue'
import PageHeader from '@/components/layout/PageHeader.vue'
import { useQueryTab } from '@/composables/useQueryTab'
import { hasPermission } from '@/stores/session'
import { saveBlob } from '@/utils/download'
import { formatCent } from '@/utils/money'
import {
  DAILY_REPORT_TYPE_LABELS,
  decimalYuanText,
  describeExportError,
  describeReportError,
  exportCanDownload,
  exportCanRetry,
  exportStatusLabel,
  exportStatusTagType,
  reportTypeLabel,
  validateDateRange,
} from './reports'
import { REPORT_TYPE_LABELS } from './reports'
import type { DailyReportType, ReportType } from './reports'

type Tab = 'reports' | 'snapshots' | 'exports'

const REPORT_TAB_KEYS: readonly Tab[] = ['reports', 'snapshots', 'exports']
const route = useRoute()
const router = useRouter()
const activeTab = useQueryTab<Tab>(REPORT_TAB_KEYS, 'reports')

const orderSkeletonColumns = [
  { span: 120, bar: 58 },
  { span: 130, bar: 64 },
  { span: 160, bar: 74 },
  { span: 90, bar: 48 },
  { span: 120, bar: 55 },
  { span: 120, bar: 55 },
  { span: 120, bar: 55 },
  { span: 120, bar: 55 },
  { span: 140, bar: 55 },
  { span: 130, bar: 55 },
]

const stockSkeletonColumns = [
  { span: 120, bar: 58 },
  { span: 130, bar: 64 },
  { span: 160, bar: 74 },
  { span: 100, bar: 50 },
  { span: 100, bar: 50 },
  { span: 100, bar: 50 },
  { span: 100, bar: 50 },
  { span: 160, bar: 58 },
]

const snapshotSkeletonColumns = [
  { span: 90, bar: 46 },
  { span: 100, bar: 52 },
  { span: 200, bar: 76 },
  { span: 90, bar: 46 },
  { span: 80, bar: 44 },
  { span: 120, bar: 55 },
  { span: 140, bar: 55 },
  { span: 120, bar: 55 },
  { span: 180, bar: 68 },
]

const exportSkeletonColumns = [
  { span: 170, bar: 72 },
  { span: 90, bar: 48 },
  { span: 190, bar: 74 },
  { span: 100, bar: 52 },
  { span: 80, bar: 44 },
  { span: 90, bar: 48 },
  { span: 160, bar: 68 },
  { span: 160, bar: 48 },
]

const reportType = ref<DailyReportType>('daily_orders')
const filters = reactive({ dateFrom: '', dateTo: '', warehouseId: '' })
const reportLoading = ref(false)
const actionLoading = ref(false)
const reportForbidden = ref('')
const reportError = ref('')
const reportNotice = ref('')
const orderRows = ref<DailyOrderReportRow[]>([])
const stockRows = ref<DailyStockReportRow[]>([])
const costVisible = ref(false)
const reportPage = reactive({ page: 1, pageSize: 20, total: 0 })

const snapshotLoading = ref(false)
const snapshotForbidden = ref('')
const snapshotError = ref('')
const snapshots = ref<ReportSnapshot[]>([])
const snapshotTotal = ref(0)

const exportLoading = ref(false)
const exportForbidden = ref('')
const exportError = ref('')
const exportNotice = ref('')
const exportJobs = ref<ExportJob[]>([])
const exportDownloading = ref('')
const exportPage = reactive({ page: 1, pageSize: 20, total: 0 })
const exportForm = reactive<{
  exportType: ReportType
  dateFrom: string
  dateTo: string
  warehouseId: string
}>({
  exportType: 'daily_orders',
  dateFrom: '',
  dateTo: '',
  warehouseId: '',
})

function canManageReports(): boolean {
  return hasPermission('report.manage')
}

function positiveInt(raw: string): number | undefined {
  const text = raw.trim()
  if (!text) return undefined
  const value = Number(text)
  return Number.isInteger(value) && value > 0 ? value : undefined
}

function warehouseInputError(raw: string): string {
  if (!raw.trim()) return ''
  return positiveInt(raw) === undefined ? '仓库 ID 必须为正整数' : ''
}

async function loadReports(targetPage = reportPage.page): Promise<void> {
  reportLoading.value = true
  reportError.value = ''
  try {
    const query = {
      date_from: filters.dateFrom.trim() || undefined,
      date_to: filters.dateTo.trim() || undefined,
      warehouse_id: positiveInt(filters.warehouseId),
      page: targetPage,
      page_size: reportPage.pageSize,
    }
    if (reportType.value === 'daily_orders') {
      const res = await fetchDailyOrders(query)
      orderRows.value = res.items
      stockRows.value = []
      costVisible.value = res.cost_visible
      Object.assign(reportPage, res.page)
    } else {
      const res = await fetchDailyStock(query)
      stockRows.value = res.items
      orderRows.value = []
      costVisible.value = res.cost_visible
      Object.assign(reportPage, res.page)
    }
    reportForbidden.value = ''
  } catch (caught) {
    const text = describeReportError(caught)
    reportError.value = text
    if (caught instanceof ApiError && caught.status === 403) {
      reportForbidden.value = text
      orderRows.value = []
      stockRows.value = []
    }
    ElMessage.error(text)
  } finally {
    reportLoading.value = false
  }
}

function searchReports(): void {
  reportNotice.value = ''
  reportPage.page = 1
  void loadReports(1)
}

function goReportPage(target: number): void {
  if (target < 1) return
  if ((target - 1) * reportPage.pageSize >= reportPage.total) return
  reportPage.page = target
  void loadReports(target)
}

async function rebuildReportNow(): Promise<void> {
  reportNotice.value = ''
  reportError.value = ''
  const dateError = validateDateRange(filters.dateFrom, filters.dateTo)
  if (dateError) {
    reportError.value = dateError
    ElMessage.error(dateError)
    return
  }
  actionLoading.value = true
  try {
    const result = await rebuildReport(
      {
        report_type: reportType.value,
        date_from: filters.dateFrom.trim(),
        date_to: filters.dateTo.trim(),
      },
      newIdempotencyKey('report-rebuild'),
    )
    reportNotice.value = `重算完成（${reportTypeLabel(result.report_type)}）：${result.row_count} 行`
    ElMessage.success(reportNotice.value)
    await loadReports(1)
  } catch (caught) {
    const text = describeReportError(caught)
    reportError.value = text
    ElMessage.error(text)
    if (caught instanceof ApiError && caught.status === 409) {
      await loadReports(reportPage.page)
      reportError.value = text
    }
  } finally {
    actionLoading.value = false
  }
}

async function confirmSnapshotNow(): Promise<void> {
  reportNotice.value = ''
  reportError.value = ''
  const dateError = validateDateRange(filters.dateFrom, filters.dateTo, '期间开始', '期间结束')
  if (dateError) {
    reportError.value = dateError
    ElMessage.error(dateError)
    return
  }
  const warehouseError = warehouseInputError(filters.warehouseId)
  if (warehouseError) {
    reportError.value = warehouseError
    ElMessage.error(warehouseError)
    return
  }
  actionLoading.value = true
  try {
    const snapshot = await confirmReportSnapshot(
      {
        report_type: reportType.value,
        period_start: filters.dateFrom.trim(),
        period_end: filters.dateTo.trim(),
        warehouse_id: positiveInt(filters.warehouseId) ?? null,
      },
      newIdempotencyKey('report-snapshot'),
    )
    reportNotice.value = `快照已确认：#${snapshot.snapshot_id}（${snapshot.row_count} 行）`
    ElMessage.success(reportNotice.value)
  } catch (caught) {
    const text = describeReportError(caught)
    reportError.value = text
    ElMessage.error(text)
  } finally {
    actionLoading.value = false
  }
}

async function loadSnapshots(): Promise<void> {
  snapshotLoading.value = true
  snapshotError.value = ''
  try {
    const res = await fetchReportSnapshots({ page: 1, page_size: 50 })
    snapshots.value = res.items
    snapshotTotal.value = res.page.total
    snapshotForbidden.value = ''
  } catch (caught) {
    const text = describeReportError(caught)
    snapshotError.value = text
    if (caught instanceof ApiError && caught.status === 403) {
      snapshotForbidden.value = text
      snapshots.value = []
    }
    ElMessage.error(text)
  } finally {
    snapshotLoading.value = false
  }
}

/** 哪些类型需要必填日期区间：只有 daily_orders/daily_stock（openapi ExportJobFilters 必填）。 */
const needsDateRange = computed(() => exportForm.exportType === 'daily_orders' || exportForm.exportType === 'daily_stock')

/**
 * P1-2：loadExports 支持 silent（轮询用）——
 * 静默刷新不置 loading（避免遮罩每 4s 闪一次、截获行内下载/重试指针）、
 * 失败不重复 toast（只静默留 exportError 或吞掉，轮询失败不该每 4s 弹一次）。
 */
async function loadExports(options: { silent?: boolean } = {}): Promise<void> {
  const silent = options.silent ?? false
  if (!silent) exportLoading.value = true
  if (!silent) exportError.value = ''
  try {
    const res = await fetchExportJobs({ page: exportPage.page, page_size: exportPage.pageSize })
    exportJobs.value = res.items
    Object.assign(exportPage, res.page)
    exportForbidden.value = ''
  } catch (caught) {
    const text = describeExportError(caught)
    if (!silent) exportError.value = text
    if (caught instanceof ApiError && caught.status === 403) {
      exportForbidden.value = text
      exportJobs.value = []
    }
    // 轮询（silent）失败不弹 toast——否则每 4s 一次错误提示刷屏。
    if (!silent) ElMessage.error(text)
  } finally {
    if (!silent) exportLoading.value = false
  }
}

async function createExportNow(): Promise<void> {
  exportNotice.value = ''
  exportError.value = ''
  if (needsDateRange.value) {
    const dateError = validateDateRange(exportForm.dateFrom, exportForm.dateTo, '导出开始日期', '导出结束日期')
    if (dateError) {
      exportError.value = dateError
      ElMessage.error(dateError)
      return
    }
  }
  const warehouseError = warehouseInputError(exportForm.warehouseId)
  if (warehouseError) {
    exportError.value = warehouseError
    ElMessage.error(warehouseError)
    return
  }
  const filtersPayload: ExportJobFilters = {}
  if (needsDateRange.value) {
    filtersPayload.date_from = exportForm.dateFrom.trim()
    filtersPayload.date_to = exportForm.dateTo.trim()
  }
  const warehouseId = positiveInt(exportForm.warehouseId)
  if (warehouseId !== undefined) filtersPayload.warehouse_id = warehouseId
  exportLoading.value = true
  try {
    const job = await createExportJob(
      { export_type: exportForm.exportType, filters: filtersPayload },
      newIdempotencyKey('export-create'),
    )
    exportNotice.value = `导出任务已创建：${job.job_no}（后台异步生成，完成后可下载）`
    // P2-2：创建/重试只留卡内 alert，不再重复弹 toast（避免双提示）
    // 创建后切到导出任务页签（route.query.tab）；若已在 exports 页签则 watch 不触发，
    // 必须显式 loadExports() 拉服务端最新列表（P1-2：服务端权威覆盖本地）。
    // 注：router.replace 与 loadExports 解耦——即使 replace 失败（如测试无 router），
    // 列表刷新仍执行。
    try {
      await router.replace({ query: { ...route.query, tab: 'exports' } })
    } catch (caught) {
      // 无 router 环境（单测桩）下 replace 抛错，忽略；列表刷新仍走下方 loadExports。
      // P2：不能静默吞——导航守卫异常（如鉴权/跳转失败）至少留一行 warn 便于排查。
      console.warn('ReportsView: 切到导出任务页签失败（列表仍会刷新）', caught)
    }
    await loadExports()
  } catch (caught) {
    const text = describeExportError(caught)
    exportError.value = text
    ElMessage.error(text)
  } finally {
    exportLoading.value = false
  }
}

async function retryJobNow(job: ExportJob): Promise<void> {
  exportNotice.value = ''
  exportError.value = ''
  try {
    const retried = await retryExportJob(job.job_no, newIdempotencyKey('export-retry'))
    exportNotice.value = `已重置为等待执行：${retried.job_no}`
    await loadExports()
  } catch (caught) {
    const text = describeExportError(caught)
    exportError.value = text
    ElMessage.error(text)
    if (caught instanceof ApiError && caught.status === 409) {
      await loadExports()
      exportError.value = text
    }
  }
}

async function downloadJobNow(job: ExportJob): Promise<void> {
  if (job.file_id === null) return
  exportError.value = ''
  exportDownloading.value = job.job_no
  try {
    const file = await downloadExportFile(job.file_id)
    saveBlob(file.blob, `export-${job.job_no}.csv`)
    exportNotice.value = `已开始下载：${job.job_no}`
  } catch (caught) {
    const text = describeExportError(caught)
    exportError.value = text
    ElMessage.error(text)
  } finally {
    exportDownloading.value = ''
  }
}

watch(
  activeTab,
  (tab) => {
    if (tab === 'reports') void loadReports(reportPage.page)
    else if (tab === 'snapshots') void loadSnapshots()
    else void loadExports()
  },
  { immediate: true },
)

// P2-3：有未完成任务（pending/running）时每 4s 轮询刷新导出列表
let exportPollTimer: ReturnType<typeof setInterval> | null = null
function startExportPolling(): void {
  stopExportPolling()
  exportPollTimer = setInterval(() => {
    const hasPending = exportJobs.value.some((job) => job.status === 'pending' || job.status === 'running')
    if (hasPending && activeTab.value === 'exports') {
      // P1-2：轮询走静默刷新——不置 loading（遮罩不闪、不截获指针）、失败不弹 toast。
      void loadExports({ silent: true })
    }
  }, 4000)
}
function stopExportPolling(): void {
  if (exportPollTimer !== null) {
    clearInterval(exportPollTimer)
    exportPollTimer = null
  }
}
startExportPolling()
// P1-2：离开页面必须清 interval，否则反复进出会累积定时器。
onUnmounted(stopExportPolling)
</script>

<template>
  <div class="reports-view">
    <PageHeader title="经营报表" description="按店铺时区业务日与仓库聚合的报表查询、快照确认与异步导出" />

    <template v-if="activeTab === 'reports'">
        <el-card shadow="never" class="list-card">
          <div class="blockhead">
            <span class="blockhead__title">经营报表</span>
            <span class="blockhead__hint">按店铺时区业务日 + 仓库聚合；金额单位：元</span>
          </div>
          <div class="card-toolbar">
            <!-- P2-b：保留原生 select（el-select 在 happy-dom 下渲染递归，且测试已按原生写）；
                 给 width/max-width 避免超长 option 把控件撑宽。 -->
            <select v-model="reportType" data-test="report-type" class="native-select native-select--fixed" @change="searchReports">
              <option value="daily_orders">{{ DAILY_REPORT_TYPE_LABELS.daily_orders }}</option>
              <option value="daily_stock">{{ DAILY_REPORT_TYPE_LABELS.daily_stock }}</option>
            </select>
            <el-input
              v-model="filters.dateFrom"
              data-test="report-date-from"
              placeholder="开始日期 YYYY-MM-DD"
              style="width: 170px"
            />
            <el-input
              v-model="filters.dateTo"
              data-test="report-date-to"
              placeholder="结束日期 YYYY-MM-DD"
              style="width: 170px"
            />
            <el-input
              v-model="filters.warehouseId"
              data-test="report-warehouse"
              placeholder="仓库 ID（可选）"
              style="width: 150px"
            />
            <el-button type="primary" :loading="reportLoading" data-test="search-report" @click="searchReports">
              查询
            </el-button>
            <el-button
              v-if="canManageReports()"
              data-test="rebuild-report"
              :loading="actionLoading"
              @click="rebuildReportNow"
            >
              重算报表
            </el-button>
            <el-button
              v-if="canManageReports()"
              data-test="confirm-snapshot"
              :loading="actionLoading"
              @click="confirmSnapshotNow"
            >
              确认快照
            </el-button>
            <el-button @click="loadReports(reportPage.page)">刷新</el-button>
          </div>
          <div class="card-pad">
            <el-alert
              v-if="reportForbidden"
              type="error"
              :closable="false"
              show-icon
              :title="reportForbidden"
              data-test="report-forbidden"
            />
            <el-alert
              v-if="reportError"
              type="error"
              :closable="false"
              :title="reportError"
              data-test="report-error"
            />
            <el-alert
              v-if="reportNotice"
              type="success"
              :closable="false"
              :title="reportNotice"
              data-test="report-notice"
            />
            <el-alert
              v-if="!costVisible && (orderRows.length > 0 || stockRows.length > 0)"
              type="info"
              :closable="false"
              title="成本字段已隐藏（需同时具备 cost.view 授权与权限组 can_view_cost）"
              data-test="cost-hidden"
            />
          </div>

          <template v-if="reportType === 'daily_orders'">
            <TableSkeleton
              v-if="reportLoading && orderRows.length === 0"
              :rows="8"
              :columns="orderSkeletonColumns"
            />
            <div v-else-if="orderRows.length === 0 && !reportError" class="card-pad">
              <el-empty>
                <template #description>
                  <p>还没有报表数据</p>
                  <p class="el-empty__desc">调整日期或仓库条件后重新查询</p>
                </template>
                <el-button type="primary" :loading="reportLoading" @click="searchReports">重新查询</el-button>
              </el-empty>
            </div>
            <el-table
              v-else
              v-loading="reportLoading"
              :data="orderRows"
              data-test="daily-orders-table"
            >
            <el-table-column prop="business_date" label="业务日" min-width="120" />
            <el-table-column prop="warehouse_code" label="仓库编码" min-width="130" />
            <el-table-column prop="warehouse_name" label="仓库名称" min-width="160" />
            <el-table-column prop="order_count" label="订单数" min-width="90" />
            <el-table-column label="货款(元)" min-width="120" align="right">
              <template #default="{ row }"><span class="num">{{ formatCent(row.gross_amount_cent) }}</span></template>
            </el-table-column>
            <el-table-column label="优惠(元)" min-width="120" align="right">
              <template #default="{ row }"><span class="num">{{ formatCent(row.discount_cent) }}</span></template>
            </el-table-column>
            <el-table-column label="净收(元)" min-width="120" align="right">
              <template #default="{ row }"><span class="num">{{ formatCent(row.net_received_cent) }}</span></template>
            </el-table-column>
            <el-table-column label="退款(元)" min-width="120" align="right">
              <template #default="{ row }"><span class="num">{{ formatCent(row.refund_cent) }}</span></template>
            </el-table-column>
            <el-table-column v-if="costVisible" label="销售成本(元)" min-width="140" align="right">
              <template #default="{ row }"><span class="num">{{ decimalYuanText(row.sale_cost) }}</span></template>
            </el-table-column>
            <el-table-column v-if="costVisible" label="毛利(元)" min-width="130" align="right">
              <template #default="{ row }"><span class="num">{{ decimalYuanText(row.gross_profit) }}</span></template>
            </el-table-column>
            </el-table>
          </template>

          <template v-else>
            <TableSkeleton
              v-if="reportLoading && stockRows.length === 0"
              :rows="8"
              :columns="stockSkeletonColumns"
            />
            <div v-else-if="stockRows.length === 0 && !reportError" class="card-pad">
              <el-empty>
                <template #description>
                  <p>还没有报表数据</p>
                  <p class="el-empty__desc">调整日期或仓库条件后重新查询</p>
                </template>
                <el-button type="primary" :loading="reportLoading" @click="searchReports">重新查询</el-button>
              </el-empty>
            </div>
            <el-table
              v-else
              v-loading="reportLoading"
              :data="stockRows"
              data-test="daily-stock-table"
            >
            <el-table-column prop="business_date" label="业务日" min-width="120" />
            <el-table-column prop="warehouse_code" label="仓库编码" min-width="130" />
            <el-table-column prop="warehouse_name" label="仓库名称" min-width="160" />
            <el-table-column prop="in_qty" label="入库数量" min-width="100" align="right" />
            <el-table-column prop="out_qty" label="出库数量" min-width="100" align="right" />
            <el-table-column prop="net_qty" label="净变动" min-width="100" align="right" />
            <el-table-column prop="closing_qty" label="期末数量" min-width="100" align="right" />
            <el-table-column v-if="costVisible" label="期末成本金额(元)" min-width="160" align="right">
              <template #default="{ row }"><span class="num">{{ decimalYuanText(row.closing_cost_value) }}</span></template>
            </el-table-column>
            </el-table>
          </template>

          <div v-if="orderRows.length + stockRows.length > 0" class="list-pager">
            <el-pagination
              :current-page="reportPage.page"
              :page-size="reportPage.pageSize"
              :total="reportPage.total"
              layout="total, prev, pager, next"
              @current-change="goReportPage"
            />
          </div>
        </el-card>
    </template>

    <template v-else-if="activeTab === 'snapshots'">
        <el-card shadow="never" class="list-card">
          <div class="blockhead">
            <span class="blockhead__title">已确认报表快照</span>
            <span class="blockhead__hint">只追加；已确认期间不可变</span>
          </div>
          <div class="card-toolbar">
            <el-button :loading="snapshotLoading" @click="loadSnapshots">刷新</el-button>
          </div>
          <div class="card-pad">
            <el-alert
              v-if="snapshotForbidden"
              type="error"
              :closable="false"
              show-icon
              :title="snapshotForbidden"
              data-test="snapshot-forbidden"
            />
            <el-alert
              v-if="snapshotError"
              type="error"
              :closable="false"
              :title="snapshotError"
              data-test="snapshot-error"
            />
          </div>
          <TableSkeleton
            v-if="snapshotLoading && snapshots.length === 0"
            :rows="8"
            :columns="snapshotSkeletonColumns"
          />
          <div v-else-if="snapshots.length === 0 && !snapshotError" class="card-pad">
            <el-empty>
              <template #description>
                <p>还没有报表快照</p>
                <p class="el-empty__desc">确认报表后生成的快照会显示在这里</p>
              </template>
              <el-button type="primary" :loading="snapshotLoading" @click="loadSnapshots">刷新</el-button>
            </el-empty>
          </div>
          <el-table v-else v-loading="snapshotLoading" :data="snapshots" data-test="snapshots-table">
            <el-table-column prop="snapshot_id" label="快照 ID" min-width="90" />
            <el-table-column label="报表类型" min-width="90">
              <template #default="{ row }">{{ reportTypeLabel(row.report_type) }}</template>
            </el-table-column>
            <el-table-column label="期间" min-width="200">
              <template #default="{ row }">{{ row.period_start }} ~ {{ row.period_end }}</template>
            </el-table-column>
            <el-table-column label="仓库" min-width="90">
              <template #default="{ row }">{{ row.warehouse_id ?? '全店' }}</template>
            </el-table-column>
            <el-table-column prop="row_count" label="行数" min-width="80" />
            <el-table-column label="净收(元)" min-width="120" align="right">
              <template #default="{ row }"><span class="num">{{ formatCent(row.total_net_received_cent) }}</span></template>
            </el-table-column>
            <el-table-column label="销售成本(元)" min-width="140" align="right">
              <template #default="{ row }"><span class="num">{{ decimalYuanText(row.total_sale_cost) }}</span></template>
            </el-table-column>
            <el-table-column label="毛利(元)" min-width="120" align="right">
              <template #default="{ row }"><span class="num">{{ decimalYuanText(row.total_gross_profit) }}</span></template>
            </el-table-column>
            <el-table-column prop="created_at" label="确认时间" min-width="180" />
          </el-table>
          <div v-if="snapshots.length > 0" class="list-pager">
            <span class="pager-note">共 {{ snapshotTotal }} 条快照</span>
          </div>
        </el-card>
    </template>

    <template v-else>
        <el-card shadow="never" class="list-card">
          <div class="blockhead">
            <span class="blockhead__title">创建异步导出任务</span>
            <span class="blockhead__hint">CSV 私有文件；仅本人可下载</span>
          </div>
          <div class="card-toolbar">
            <!-- P2-b：保留原生 select；给 width/max-width 避免超长 option 把控件撑宽。 -->
            <select v-model="exportForm.exportType" data-test="export-type" class="native-select native-select--wide">
              <option
                v-for="(label, value) in REPORT_TYPE_LABELS"
                :key="value"
                :value="value"
                :disabled="value === 'order_selected'"
                :title="value === 'order_selected' ? '请从订单列表勾选后导出' : undefined"
              >
                {{ label }}{{ value === 'order_selected' ? '（请从订单列表勾选后导出）' : '' }}
              </option>
            </select>
            <el-input
              v-if="needsDateRange"
              v-model="exportForm.dateFrom"
              data-test="export-date-from"
              placeholder="导出开始日期 YYYY-MM-DD"
              style="width: 190px"
            />
            <el-input
              v-if="needsDateRange"
              v-model="exportForm.dateTo"
              data-test="export-date-to"
              placeholder="导出结束日期 YYYY-MM-DD"
              style="width: 190px"
            />
            <el-input
              v-model="exportForm.warehouseId"
              data-test="export-warehouse"
              placeholder="仓库 ID（可选）"
              style="width: 150px"
            />
            <el-button type="primary" :loading="exportLoading" data-test="create-export" @click="createExportNow">
              创建导出任务
            </el-button>
          </div>
          <div class="card-pad">
            <el-alert
              v-if="exportForbidden"
              type="error"
              :closable="false"
              show-icon
              :title="exportForbidden"
              data-test="export-forbidden"
            />
            <el-alert
              v-if="exportError"
              type="error"
              :closable="false"
              :title="exportError"
              data-test="export-error"
            />
            <el-alert
              v-if="exportNotice"
              type="success"
              :closable="false"
              :title="exportNotice"
              data-test="export-notice"
            />
          </div>
        </el-card>

        <el-card shadow="never" class="list-card">
          <div class="blockhead">
            <span class="blockhead__title">我的导出任务</span>
            <span class="blockhead__hint">仅显示本人创建；失败可重试且不重复产物</span>
          </div>
          <div class="card-toolbar">
            <el-button :loading="exportLoading" @click="loadExports">刷新</el-button>
          </div>
          <TableSkeleton
            v-if="exportLoading && exportJobs.length === 0"
            :rows="8"
            :columns="exportSkeletonColumns"
          />
          <div v-else-if="exportJobs.length === 0 && !exportError" class="card-pad">
            <el-empty>
              <template #description>
                <p>还没有导出任务</p>
                <p class="el-empty__desc">创建异步导出任务后可在这里下载 CSV</p>
              </template>
              <el-button type="primary" :loading="exportLoading" @click="loadExports">刷新</el-button>
            </el-empty>
          </div>
          <el-table v-else v-loading="exportLoading" :data="exportJobs" row-key="job_no" data-test="export-jobs-table">
            <el-table-column prop="job_no" label="任务号" min-width="170" />
            <el-table-column label="类型" min-width="90">
              <template #default="{ row }">{{ reportTypeLabel(row.export_type) }}</template>
            </el-table-column>
            <el-table-column label="筛选期间" min-width="190">
              <template #default="{ row }">
                {{ row.filters.date_from || '—' }} ~ {{ row.filters.date_to || '—' }}
              </template>
            </el-table-column>
            <el-table-column label="状态" min-width="100">
              <template #default="{ row }">
                <el-tag :type="exportStatusTagType(row.status)" size="small">
                  {{ exportStatusLabel(row.status) }}
                </el-tag>
              </template>
            </el-table-column>
            <el-table-column prop="row_count" label="行数" min-width="80" />
            <el-table-column prop="attempts" label="尝试次数" min-width="90" />
            <el-table-column label="错误" min-width="160">
              <template #default="{ row }">{{ row.error ?? '—' }}</template>
            </el-table-column>
            <el-table-column label="操作" width="160" fixed="right">
              <template #default="{ row }">
                <el-button
                  v-if="exportCanDownload(row)"
                  link
                  type="primary"
                  size="small"
                  data-test="download-job"
                  :loading="exportDownloading === row.job_no"
                  @click="downloadJobNow(row)"
                >
                  下载 CSV
                </el-button>
                <el-button
                  v-if="exportCanRetry(row.status)"
                  link
                  type="warning"
                  size="small"
                  data-test="retry-job"
                  @click="retryJobNow(row)"
                >
                  重试
                </el-button>
              </template>
            </el-table-column>
          </el-table>
          <div v-if="exportJobs.length > 0" class="list-pager">
            <span class="pager-note">共 {{ exportPage.total }} 条任务</span>
          </div>
        </el-card>
    </template>
  </div>
</template>

<style scoped>
.reports-view {
  display: flex;
  flex-direction: column;
  gap: var(--layout-section-gap);
}

.native-select {
  height: var(--control-height-md);
  padding: 0 8px;
  border: 1px solid var(--color-border-strong);
  border-radius: var(--radius-input);
  background: var(--color-bg-container);
  color: var(--color-text-primary);
}

/* P2-b：固定宽度变体——避免超长 option 把控件撑宽 */
.native-select--fixed {
  width: 130px;
  max-width: 130px;
}

.native-select--wide {
  width: 240px;
  max-width: 240px;
}

/* 无分页控件的卡底：只承载「共 N 条」口径，位置与带分页的卡底一致 */
.pager-note {
  margin-right: auto;
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}
</style>
