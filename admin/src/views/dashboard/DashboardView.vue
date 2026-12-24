<script setup lang="ts">
/**
 * 工作台（M5-05）：只读聚合摘要。卡片按模块权限裁剪、按订单去重；
 * 成本/毛利按 `cost.view` + 权限组 `can_view_cost` 双条件返回（缺一为 null / 隐藏）。
 * 第一批接线：统计周期切换（今日/昨日/本月，区间走日订单报表）与最新订单列表 + 详情跳转。
 */
import { computed, onMounted, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import { ElMessage } from 'element-plus'

import { fetchAdminOrders, fetchDailyOrders, fetchDashboard } from '@/api/endpoints'
import { ApiError } from '@/api/http'
import PageHeader from '@/components/layout/PageHeader.vue'
import OrderStatusTag from '@/components/orders/OrderStatusTag.vue'
import TableSkeleton from '@/components/TableSkeleton.vue'
import type { DailyOrderReportRow, DashboardSummary, OrderSummary } from '@/api/types'
import { hasPermission } from '@/stores/session'
import { formatCent } from '@/utils/money'
import {
  DASHBOARD_PERIOD_OPTIONS,
  aggregateDailyOrders,
  dashboardPeriodLabel,
  dashboardPeriodRange,
  dashboardYuanText,
  describeDashboardError,
  describeDashboardPeriodError,
  scopeText,
} from './dashboard'
import type { DashboardPeriod, DashboardPeriodMetrics } from './dashboard'

const router = useRouter()

const loading = ref(false)
const forbidden = ref(false)
const errorMessage = ref('')
const summary = ref<DashboardSummary | null>(null)

const period = ref<DashboardPeriod>('today')
const periodLoading = ref(false)
const periodError = ref('')
const periodMetrics = ref<DashboardPeriodMetrics | null>(null)
const periodCostVisible = ref(false)
let periodRequestSeq = 0

const canViewOrders = hasPermission('order.view')
const canViewReports = hasPermission('report.view')
const visiblePeriodOptions = computed(() =>
  DASHBOARD_PERIOD_OPTIONS.filter((option) => option.value === 'today' || canViewReports),
)
const latestOrders = ref<OrderSummary[]>([])
const ordersLoading = ref(false)
const ordersError = ref('')

const orderSkeletonColumns = [
  { span: 160, bar: 72 },
  { span: 160, bar: 76 },
  { span: 180, bar: 82 },
  { span: 120, bar: 60 },
  { span: 100, bar: 55 },
  { span: 80, bar: 44 },
]

const activePeriodLabel = computed(() => dashboardPeriodLabel(period.value))
const activeMetrics = computed<DashboardPeriodMetrics | null>(() => {
  if (period.value === 'today') {
    const metrics = summary.value?.metrics
    if (!metrics) return null
    return {
      orderCount: metrics.today_order_count,
      netReceivedCent: metrics.today_net_received_cent,
      saleCost: metrics.today_sale_cost,
      grossProfit: metrics.today_gross_profit,
    }
  }
  return periodMetrics.value
})
const activeCostVisible = computed(() =>
  period.value === 'today'
    ? Boolean(summary.value?.cost_visible)
    : periodCostVisible.value,
)

async function load(): Promise<void> {
  loading.value = true
  errorMessage.value = ''
  try {
    summary.value = await fetchDashboard()
    forbidden.value = false
  } catch (caught) {
    const text = describeDashboardError(caught)
    errorMessage.value = text
    if (caught instanceof ApiError && caught.status === 403) forbidden.value = true
    ElMessage.error(text)
  } finally {
    loading.value = false
  }
}

async function loadPeriodMetrics(target: DashboardPeriod): Promise<void> {
  if (!summary.value || target === 'today') return
  const seq = ++periodRequestSeq
  periodLoading.value = true
  periodError.value = ''
  periodMetrics.value = null
  try {
    const { from, to } = dashboardPeriodRange(target, summary.value.as_of)
    const rows: DailyOrderReportRow[] = []
    let page = 1
    let costVisible = false
    while (page <= 50) {
      const res = await fetchDailyOrders({
        date_from: from,
        date_to: to,
        page,
        page_size: 200,
      })
      if (seq !== periodRequestSeq) return
      rows.push(...res.items)
      costVisible = res.cost_visible
      if (rows.length >= res.page.total || res.items.length === 0) break
      page += 1
    }
    if (seq !== periodRequestSeq || period.value !== target) return
    periodCostVisible.value = costVisible
    periodMetrics.value = aggregateDailyOrders(rows, costVisible)
  } catch (caught) {
    if (seq !== periodRequestSeq || period.value !== target) return
    const text = describeDashboardPeriodError(caught)
    periodError.value = text
    periodMetrics.value = null
    ElMessage.error(text)
  } finally {
    if (seq === periodRequestSeq) periodLoading.value = false
  }
}

async function loadLatestOrders(): Promise<void> {
  if (!canViewOrders) return
  ordersLoading.value = true
  ordersError.value = ''
  try {
    const data = await fetchAdminOrders({ page: 1, page_size: 5 })
    latestOrders.value = data.items
  } catch (caught) {
    ordersError.value = describeDashboardError(caught)
    latestOrders.value = []
  } finally {
    ordersLoading.value = false
  }
}

async function refresh(): Promise<void> {
  await Promise.all([
    load(),
    canViewOrders ? loadLatestOrders() : Promise.resolve(),
  ])
  if (period.value !== 'today') await loadPeriodMetrics(period.value)
}

function openOrder(orderNo: string): void {
  void router.push({ name: 'order-detail', params: { orderNo } })
}

function openOrders(): void {
  void router.push({ name: 'orders' })
}

function formatTime(value: string | null | undefined): string {
  if (!value) return '—'
  return new Date(value).toLocaleString('zh-CN', { hour12: false })
}

watch(period, (next) => {
  if (next === 'today') {
    periodRequestSeq += 1
    periodLoading.value = false
    periodError.value = ''
    periodMetrics.value = null
    return
  }
  void loadPeriodMetrics(next)
})

onMounted(() => {
  void load()
  if (canViewOrders) void loadLatestOrders()
})
</script>

<template>
  <div class="dashboard-view">
    <PageHeader title="工作台" description="按模块权限裁剪、四维范围与成本双条件；只读">
      <template #actions>
        <el-button :loading="loading || periodLoading" data-test="dashboard-refresh" @click="refresh">
          刷新
        </el-button>
      </template>
    </PageHeader>

    <el-alert
      v-if="forbidden"
      type="error"
      :closable="false"
      show-icon
      title="无权限访问工作台（仅登录员工可用）"
      data-test="dashboard-forbidden"
    />
    <el-alert
      v-if="errorMessage && !forbidden && summary"
      type="error"
      :closable="false"
      show-icon
      :title="errorMessage"
      data-test="dashboard-error"
    >
      <div class="error-actions">
        <el-button link type="primary" :loading="loading" @click="load">重新加载</el-button>
      </div>
    </el-alert>
    <el-empty v-else-if="errorMessage && !forbidden && !summary">
      <template #description>
        <p>内容没加载出来</p>
        <p class="el-empty__desc">{{ errorMessage }}</p>
      </template>
      <el-button type="primary" :loading="loading" @click="load">重新加载</el-button>
    </el-empty>

    <div
      v-if="loading && !summary && !errorMessage && !forbidden"
      class="summary"
    >
      <div class="skeleton-scope">
        <span class="skeleton skeleton-line-sm" />
      </div>
      <div class="cards">
        <div v-for="n in 4" :key="n" class="metric-card skeleton-metric">
          <span class="skeleton skeleton-label" />
          <span class="skeleton skeleton-count" />
        </div>
      </div>
    </div>

    <div v-if="summary" class="summary" data-test="dashboard-summary">
      <div class="scope" data-test="dashboard-scope">
        数据范围：{{ scopeText(summary.scope) }} · 统计业务日：{{ summary.as_of }}
      </div>

      <div v-if="summary.cards.length > 0" class="cards" data-test="dashboard-cards">
        <el-card
          v-for="card in summary.cards"
          :key="card.key"
          shadow="never"
          class="metric-card"
          data-test="dashboard-card"
          :data-key="card.key"
        >
          <div class="card-label">{{ card.label }}</div>
          <div class="card-count num">{{ card.count }}</div>
        </el-card>
      </div>
      <el-empty v-else data-test="dashboard-no-cards">
        <template #description>
          <p>当前账号无可用的工作台待办模块权限</p>
          <p class="el-empty__desc">如需开通待办模块权限，请联系管理员</p>
        </template>
        <el-button type="primary" :loading="loading" @click="load">刷新</el-button>
      </el-empty>

      <el-card
        v-if="summary.metrics"
        v-loading="periodLoading"
        shadow="never"
        class="metrics"
        data-test="dashboard-metrics"
      >
        <template #header>
          <div class="metrics-head">
            <span>经营指标</span>
            <el-radio-group v-model="period" size="small" data-test="dashboard-period">
              <el-radio-button
                v-for="option in visiblePeriodOptions"
                :key="option.value"
                :value="option.value"
                :data-test="`dashboard-period-${option.value}`"
              >
                {{ option.label }}
              </el-radio-button>
            </el-radio-group>
          </div>
        </template>
        <el-alert
          v-if="periodError"
          type="error"
          :closable="false"
          show-icon
          :title="periodError"
          data-test="dashboard-period-error"
          class="metrics-alert"
        />
        <div v-if="activeMetrics" class="metric-row" data-test="dashboard-metric-row">
          <span>{{ activePeriodLabel }}订单数：<span class="num">{{ activeMetrics.orderCount }}</span></span>
          <span>{{ activePeriodLabel }}净收：<span class="num">{{ formatCent(activeMetrics.netReceivedCent) }}</span> 元</span>
          <span v-if="activeCostVisible && activeMetrics.saleCost !== null">
            {{ activePeriodLabel }}销售成本：<span class="num">{{ dashboardYuanText(activeMetrics.saleCost) }}</span> 元
          </span>
          <span v-if="activeCostVisible && activeMetrics.grossProfit !== null">
            {{ activePeriodLabel }}毛利：<span class="num">{{ dashboardYuanText(activeMetrics.grossProfit) }}</span> 元
          </span>
        </div>
        <el-alert
          v-if="!activeCostVisible && !periodError"
          type="info"
          :closable="false"
          title="成本字段已隐藏（需同时具备 cost.view 授权与权限组 can_view_cost）"
          data-test="dashboard-cost-hidden"
          class="metrics-alert"
        />
      </el-card>
      <el-alert
        v-else
        type="info"
        :closable="false"
        title="无 order.view 权限：不返回今日经营指标"
        data-test="dashboard-no-metrics"
      />

      <el-card
        v-if="canViewOrders"
        shadow="never"
        class="list-card"
        data-test="dashboard-latest-orders"
      >
        <div class="blockhead">
          <span class="blockhead__title">最新订单</span>
          <span class="blockhead__hint">按下单时间倒序，最多 5 条</span>
        </div>
        <TableSkeleton
          v-if="ordersLoading && latestOrders.length === 0"
          :rows="6"
          :columns="orderSkeletonColumns"
        />
        <div v-else-if="ordersError" class="card-pad">
          <el-alert type="error" :closable="false" show-icon :title="ordersError" />
        </div>
        <div v-else-if="latestOrders.length === 0" class="card-pad">
          <el-empty data-test="dashboard-orders-empty">
            <template #description>
              <p>暂无最新订单</p>
              <p class="el-empty__desc">有新订单时会显示在这里，可刷新查看</p>
            </template>
            <el-button type="primary" :loading="ordersLoading" @click="loadLatestOrders">
              刷新
            </el-button>
          </el-empty>
        </div>
        <template v-else>
          <el-table :data="latestOrders" row-key="order_no" data-test="dashboard-orders-table">
            <el-table-column prop="order_no" label="订单号" min-width="170" />
            <el-table-column label="下单时间" min-width="170">
              <template #default="{ row }">{{ formatTime(row.placed_at) }}</template>
            </el-table-column>
            <el-table-column prop="company_name" label="客户公司" min-width="180" show-overflow-tooltip />
            <el-table-column label="状态" min-width="140">
              <template #default="{ row }">
                <OrderStatusTag :status="row.status" :cod-overdue="row.cod_overdue" />
              </template>
            </el-table-column>
            <el-table-column label="应付" min-width="110" align="right">
              <template #default="{ row }">
                <span class="num">{{ formatCent(row.payable_cent) }}</span>
              </template>
            </el-table-column>
            <el-table-column label="操作" width="90" fixed="right">
              <template #default="{ row }">
                <el-button
                  link
                  type="primary"
                  size="small"
                  data-test="dashboard-order-detail"
                  @click="openOrder(row.order_no)"
                >
                  详情
                </el-button>
              </template>
            </el-table-column>
          </el-table>
          <div class="list-pager">
            <el-button link type="primary" data-test="dashboard-orders-all" @click="openOrders">
              查看全部订单
            </el-button>
          </div>
        </template>
      </el-card>
    </div>
  </div>
</template>

<style scoped>
.dashboard-view {
  display: flex;
  flex-direction: column;
  gap: var(--layout-section-gap);
}

.summary {
  display: flex;
  flex-direction: column;
  gap: 16px;
}

.scope {
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.cards {
  display: grid;
  grid-template-columns: repeat(4, minmax(0, 1fr));
  gap: var(--layout-grid-gap);
}

.metric-card {
  min-width: 0;
}

.card-label {
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.card-count {
  margin-top: 8px;
  color: var(--color-text-primary);
  font-size: var(--font-metric-size);
  font-weight: var(--font-metric-weight);
  line-height: var(--font-metric-line-height);
}

.metrics-alert {
  margin-top: 8px;
}

.metrics-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
}

.error-actions {
  margin-top: 4px;
}

.metric-row {
  display: flex;
  flex-wrap: wrap;
  gap: 16px 24px;
  color: var(--color-text-primary);
  font-size: var(--font-body-size);
  line-height: var(--font-body-line-height);
}

.skeleton-scope {
  margin-bottom: 0;
}

.skeleton-line-sm {
  display: block;
  width: 280px;
  height: 14px;
}

.skeleton-metric {
  display: flex;
  flex-direction: column;
  gap: 8px;
  height: 100px;
  box-sizing: border-box;
  padding: var(--layout-card-padding);
  background: var(--color-bg-container);
  border: 1px solid var(--color-border-default);
  border-radius: var(--radius-card);
}

.skeleton-label {
  display: block;
  width: 48%;
  height: 18px;
}

.skeleton-count {
  display: block;
  width: 64%;
  height: 32px;
}

@media (max-width: 1100px) {
  .cards {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
}
</style>
