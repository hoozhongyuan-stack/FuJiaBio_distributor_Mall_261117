<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { ElMessage, ElMessageBox } from 'element-plus'

import { cancelOrder, createExportJob, fetchAdminOrders } from '@/api/endpoints'
import { ApiError, newIdempotencyKey } from '@/api/http'
import { REFUND_AND_CLOSE_ACTION } from '@/api/m4'
import type { OrderSummary } from '@/api/types'
import PageHeader from '@/components/layout/PageHeader.vue'
import AmountCell from '@/components/orders/AmountCell.vue'
import OrderFilterBar from '@/components/orders/OrderFilterBar.vue'
import OrderStatusTag from '@/components/orders/OrderStatusTag.vue'
import TableSkeleton from '@/components/TableSkeleton.vue'
import { hasPermission } from '@/stores/session'
import { describeConflict } from '@/utils/errors'
import { formatCent } from '@/utils/money'
import { channelLabel, paymentMethodLabel } from '@/utils/status'
import type { OrderFilters } from '@/views/orders/filters'
import { emptyFilters, fromQuery, toQuery, toRouteQuery } from '@/views/orders/filters'

const route = useRoute()
const router = useRouter()

const PAGE_SIZE = 20

const skeletonColumns = [
  { span: 170, bar: 72 },
  { span: 170, bar: 68 },
  { span: 160, bar: 80 },
  { span: 100, bar: 50 },
  { span: 90, bar: 48 },
  { span: 110, bar: 62 },
  { span: 110, bar: 55 },
  { span: 100, bar: 50 },
  { span: 110, bar: 55 },
  { span: 100, bar: 50 },
  { span: 140, bar: 60 },
  { span: 100, bar: 55 },
  { span: 170, bar: 50 },
]

const filters = ref<OrderFilters>(emptyFilters())
const page = ref(1)
const total = ref(0)
const items = ref<OrderSummary[]>([])
const loading = ref(false)
const error = ref<ApiError | null>(null)

const canCancel = hasPermission('order.edit')
const canRefundAndClose = hasPermission('refund.execute')
const hasActiveFilters = computed(() => {
  const f = filters.value
  return Boolean(
    f.orderNo.trim() ||
      f.dateRange.length > 0 ||
      f.company.trim() ||
      f.phone.trim() ||
      f.salespersonId.trim() ||
      f.warehouseId.trim() ||
      f.paymentMethod ||
      f.status ||
      f.printStatus ||
      f.codOverdue,
  )
})
/** 最近一次 409 的顶层动作集（按订单号记）：出库 / 取消被拒时由后端给出。 */
const conflictActions = ref<Record<string, string[]>>({})

/** 「导出所选行」跨页累积选择（row-key = order_no；reserve-selection 保留跨页勾选）。 */
const MAX_SELECTED_EXPORT = 200
/** 跨页累积：key=order_no，value=整行数据。 */
const selectedMap = ref<Map<string, OrderSummary>>(new Map())
const selectedRows = computed<OrderSummary[]>(() => Array.from(selectedMap.value.values()))
/**
 * P1-1：el-table 实例 ref——reserve-selection 模式下勾选态由 Element Plus 内部按 row-key
 * 保留，清空必须调表格实例的 clearSelection()，否则 checkbox 复位不了、内部集会回吐计数。
 */
const orderTableRef = ref<{ clearSelection: () => void } | null>(null)

function onSelectionChange(rows: OrderSummary[]): void {
  // 当前页可见行的勾选集；与跨页累积集合并（reserve-selection 模式下 element 会把本页全量已选行回吐）
  const visibleNos = new Set(rows.map((r) => r.order_no))
  // 本页已取消勾选的行：从累积集剔除
  for (const [no] of selectedMap.value) {
    const onThisPage = items.value.some((r) => r.order_no === no)
    if (onThisPage && !visibleNos.has(no)) {
      selectedMap.value.delete(no)
    }
  }
  // 合并新勾选
  for (const row of rows) {
    selectedMap.value.set(row.order_no, row)
  }
  // 触发响应式（Map 原地改）
  selectedMap.value = new Map(selectedMap.value)
}

function clearSelection(): void {
  // P1-1：先清表格内部勾选（reserve-selection 按 row-key 保留），再清业务 Map。
  // 只清 Map 会让 checkbox 亮着、内部集回吐导致计数条复活。
  orderTableRef.value?.clearSelection()
  selectedMap.value = new Map()
}

/** 接近 200 时提示（≥180）；超 200 时禁用导出按钮。 */
const selectedNearLimit = computed(() => selectedRows.value.length >= 180 && selectedRows.value.length <= MAX_SELECTED_EXPORT)
const selectedOverLimit = computed(() => selectedRows.value.length > MAX_SELECTED_EXPORT)

/** 创建 order_selected 导出任务；超限前端先拦，不拼 CSV。 */
async function exportSelected(): Promise<void> {
  if (selectedRows.value.length === 0) {
    ElMessage.warning('请先勾选要导出的订单行')
    return
  }
  if (selectedRows.value.length > MAX_SELECTED_EXPORT) {
    ElMessage.warning(`一次最多导出 ${MAX_SELECTED_EXPORT} 行，当前已选 ${selectedRows.value.length} 行，请先清空部分选择`)
    return
  }
  try {
    await createExportJob(
      {
        export_type: 'order_selected',
        filters: { ids: selectedRows.value.map((row) => row.order_no) },
      },
      newIdempotencyKey('export-selected'),
    )
    ElMessage.success(`已创建导出任务（${selectedRows.value.length} 行），请到「数据 → 导出任务」页签下载`)
  } catch (caught) {
    if (caught instanceof ApiError) {
      ElMessage.error(`${caught.message}（${caught.code}）`)
      return
    }
    throw caught
  }
}

/**
 * 行渲染动作集：该单最近一次 409 顶层 `allowed_actions` 优先（被拒的动作不再渲染），
 * 否则用行内 `allowed_actions`；前端不本地推断状态机。
 */
function rowActions(row: OrderSummary): string[] {
  return conflictActions.value[row.order_no] ?? row.allowed_actions ?? []
}

/**
 * 「退款并关单」是否可点：动作集含该动作。
 *
 * M4-09 复评 P1-1：未出库订单发生任何退款后出库与取消都返回 409 并指向本动作。
 */
function rowRefundAndCloseEnabled(row: OrderSummary): boolean {
  return canRefundAndClose && rowActions(row).includes(REFUND_AND_CLOSE_ACTION)
}

function openRefundAndClose(row: OrderSummary): void {
  void router.push({
    name: 'aftersales',
    query: { order_no: row.order_no, action: REFUND_AND_CLOSE_ACTION },
  })
}

/** 拉当前页；失败时保留旧数据并把错误交给页面渲染（不静默）。 */
async function load(): Promise<void> {
  loading.value = true
  error.value = null
  try {
    const data = await fetchAdminOrders(toQuery(filters.value, page.value, PAGE_SIZE))
    items.value = data.items
    total.value = data.page.total
  } catch (caught) {
    if (caught instanceof ApiError) {
      if (caught.status === 403) {
        await router.replace({
          name: 'forbidden',
          query: caught.requestId ? { request_id: caught.requestId } : {},
        })
        return
      }
      error.value = caught
      items.value = []
      total.value = 0
    } else {
      throw caught
    }
  } finally {
    loading.value = false
  }
}

async function search(): Promise<void> {
  page.value = 1
  // P2-h：筛选条件变化后结果集已变，保留旧勾选会与屏幕行不符——查询/重置时清空选择。
  clearSelection()
  await router.replace({ query: toRouteQuery(filters.value, page.value) })
  await load()
}

async function changePage(next: number): Promise<void> {
  page.value = next
  await router.replace({ query: toRouteQuery(filters.value, page.value) })
  await load()
}

async function resetFilters(): Promise<void> {
  filters.value = emptyFilters()
  page.value = 1
  // P2-h：重置筛选后同样清空选择（避免跨筛选保留的歧义）。
  clearSelection()
  await router.replace({ query: {} })
  await load()
}

async function copyRequestId(requestId: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(requestId)
    ElMessage.success('request_id 已复制')
  } catch {
    ElMessage.warning(`复制失败，请手工记录：${requestId}`)
  }
}

/** 取消订单：必须带幂等键；409 读顶层 `current_status` + `allowed_actions` 后只刷新当前页。 */
async function onCancel(row: OrderSummary): Promise<void> {
  let reason = ''
  try {
    const result = await ElMessageBox.prompt('请填写取消原因（客户可见）', '取消订单', {
      inputPlaceholder: '例如：客户改单',
      inputValidator: (value: string) => (value.trim() ? true : '取消原因不能为空'),
    })
    reason = result.value.trim()
  } catch {
    return
  }
  try {
    await cancelOrder(row.order_no, reason, newIdempotencyKey('admin-cancel'))
    ElMessage.success('订单已取消')
    await load()
  } catch (caught) {
    if (caught instanceof ApiError && caught.status === 409) {
      const info = describeConflict(caught)
      conflictActions.value = {
        ...conflictActions.value,
        [row.order_no]: info?.allowedActions ?? [],
      }
      ElMessage.warning(`${info?.message ?? '状态已变更'}，已刷新列表`)
      await load()
      return
    }
    if (caught instanceof ApiError) {
      ElMessage.error(`${caught.message}（${caught.code}）`)
      return
    }
    throw caught
  }
}

function openDetail(row: OrderSummary): void {
  void router.push({ name: 'order-detail', params: { orderNo: row.order_no } })
}

function formatTime(value: string | null): string {
  if (!value) return '—'
  return new Date(value).toLocaleString('zh-CN', { hour12: false })
}

onMounted(async () => {
  const restored = fromQuery(route.query as Record<string, string | string[] | undefined>)
  filters.value = restored.filters
  page.value = restored.page
  await load()
})
</script>

<template>
  <div class="order-list">
    <PageHeader
      title="订单管理"
      description="按状态与渠道筛选订单，行内动作由后端 allowed_actions 决定"
    />

    <el-card shadow="never" class="list-card">
      <div class="card-toolbar">
        <OrderFilterBar v-model="filters" :loading="loading" @search="search" @reset="resetFilters" />
      </div>

      <div class="blockhead">
        <span class="blockhead__title">订单列表</span>
        <span class="blockhead__hint">数据范围由后端注入，条数见分页器</span>
        <el-button
          size="small"
          type="primary"
          plain
          :disabled="selectedRows.length === 0 || selectedOverLimit"
          data-test="export-selected"
          @click="exportSelected"
        >
          导出所选行{{ selectedRows.length > 0 ? `（${selectedRows.length}）` : '' }}
        </el-button>
      </div>

      <!-- 跨页累积选择条（P1-C） -->
      <div v-if="selectedRows.length > 0" class="selection-bar" data-test="selection-bar">
        <span>已选 <span class="num">{{ selectedRows.length }}</span> 行（跨页保留）</span>
        <span v-if="selectedNearLimit" class="selection-bar__warn">接近上限 {{ MAX_SELECTED_EXPORT }} 行</span>
        <span v-if="selectedOverLimit" class="selection-bar__over">已超 {{ MAX_SELECTED_EXPORT }} 行上限，请先清空</span>
        <el-button link type="primary" size="small" data-test="clear-selection" @click="clearSelection">清空</el-button>
      </div>

      <TableSkeleton v-if="loading && items.length === 0" :rows="8" :columns="skeletonColumns" />

      <el-alert
        v-else-if="error"
        type="error"
        :closable="false"
        show-icon
        :title="error.message"
      >
        <div class="error-body">
          <span>{{ error.code }}</span>
          <span v-if="error.requestId" class="request-id">
            request_id：{{ error.requestId }}
            <el-button link type="primary" size="small" @click="copyRequestId(error.requestId)">
              复制
            </el-button>
          </span>
          <el-button size="small" type="primary" plain data-test="reload" @click="load">
            重新加载
          </el-button>
        </div>
      </el-alert>

      <el-empty v-else-if="items.length === 0">
        <template #description>
          <template v-if="hasActiveFilters">
            <p>没有符合条件的订单</p>
            <p class="el-empty__desc">试试调整订单状态或日期范围</p>
          </template>
          <template v-else>
            <p>还没有订单</p>
            <p class="el-empty__desc">新订单提交后会显示在这里</p>
          </template>
        </template>
        <el-button v-if="hasActiveFilters" type="primary" @click="resetFilters">清空筛选条件</el-button>
        <el-button v-else type="primary" :loading="loading" @click="load">刷新</el-button>
      </el-empty>

      <template v-else>
        <el-table
          :ref="orderTableRef"
          :data="items"
          v-loading="loading"
          row-key="order_no"
          @row-click="openDetail"
          @selection-change="onSelectionChange"
        >
          <el-table-column type="selection" width="42" reserve-selection />
          <el-table-column prop="order_no" label="订单号" width="170" />
          <el-table-column label="下单时间" width="170">
            <template #default="{ row }">{{ formatTime(row.placed_at) }}</template>
          </el-table-column>
          <el-table-column prop="company_name" label="客户公司" min-width="160" show-overflow-tooltip />
          <el-table-column label="渠道" width="110">
            <template #default="{ row }">{{ channelLabel(row.channel) }}</template>
          </el-table-column>
          <el-table-column label="业务员" width="90">
            <template #default="{ row }">{{ row.salesperson_id ?? '—' }}</template>
          </el-table-column>
          <el-table-column prop="warehouse_name" label="仓库" width="120" show-overflow-tooltip />
          <el-table-column label="商品合计" width="110" align="right">
            <template #default="{ row }"><AmountCell :cent="row.goods_amount_cent" /></template>
          </el-table-column>
          <el-table-column label="优惠" width="100" align="right">
            <template #default="{ row }"><AmountCell :cent="row.discount_cent" /></template>
          </el-table-column>
          <el-table-column label="应付" width="110" align="right">
            <template #default="{ row }"><strong>{{ formatCent(row.payable_cent) }}</strong></template>
          </el-table-column>
          <el-table-column label="支付方式" width="110">
            <template #default="{ row }">{{ paymentMethodLabel(row.payment_method) }}</template>
          </el-table-column>
          <el-table-column label="状态" width="150">
            <template #default="{ row }">
              <OrderStatusTag :status="row.status" :cod-overdue="row.cod_overdue" />
            </template>
          </el-table-column>
          <el-table-column label="客户侧状态" width="110">
            <template #default="{ row }">
              <OrderStatusTag :status="row.customer_status" kind="customer" />
            </template>
          </el-table-column>
          <el-table-column label="操作" width="190" fixed="right">
            <template #default="{ row }">
              <el-button link type="primary" size="small" @click.stop="openDetail(row)">详情</el-button>
              <el-button
                v-if="canCancel && rowActions(row).includes('cancel')"
                link
                type="danger"
                size="small"
                data-test="row-cancel"
                @click.stop="onCancel(row)"
              >
                取消
              </el-button>
              <el-button
                v-if="rowRefundAndCloseEnabled(row)"
                link
                type="warning"
                size="small"
                data-test="row-refund-and-close"
                @click.stop="openRefundAndClose(row)"
              >
                退款并关单
              </el-button>
            </template>
          </el-table-column>
        </el-table>

        <div class="list-pager">
          <el-pagination
            :current-page="page"
            :page-size="PAGE_SIZE"
            :total="total"
            layout="total, prev, pager, next, jumper"
            @current-change="changePage"
          />
        </div>
      </template>
    </el-card>
  </div>
</template>

<style scoped>
.order-list {
  display: flex;
  flex-direction: column;
  gap: var(--layout-section-gap);
}

.error-body {
  display: flex;
  gap: 12px;
  align-items: center;
  font-size: var(--font-caption-size);
}

.request-id {
  color: var(--color-text-tertiary);
}

/* P2-d：三套选择条样式收敛——浅底用语义 token（--el-color-warning-light-9 / danger-light-9），
   不再硬编码 #f5f7fa/#faad14/#ff4d4f。 */
.selection-bar {
  display: flex;
  align-items: center;
  gap: 12px;
  margin-bottom: 8px;
  padding: 6px 12px;
  background: var(--el-color-info-light-9, #f5f7fa);
  border-radius: 4px;
  font-size: var(--font-caption-size);
}

.selection-bar__warn {
  color: var(--el-color-warning);
}

.selection-bar__over {
  color: var(--el-color-danger);
  font-weight: 600;
}
</style>
