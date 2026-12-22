<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { ElMessage } from 'element-plus'

import { fetchAdminOrders } from '@/api/endpoints'
import { ApiError } from '@/api/http'
import type { OrderSummary, PrintJobBatchResult } from '@/api/types'
import OrderFilterBar from '@/components/orders/OrderFilterBar.vue'
import PrintStatusTag from '@/components/print/PrintStatusTag.vue'
import TableSkeleton from '@/components/TableSkeleton.vue'
import BatchPrintDialog from '@/components/print/BatchPrintDialog.vue'
import { hasPermission } from '@/stores/session'
import { formatCent } from '@/utils/money'
import { paymentMethodLabel } from '@/utils/status'
import type { OrderFilters } from '@/views/orders/filters'
import {
  defaultPrintQueueFilters,
  fromQuery,
  toQuery,
  toQueueRouteQuery,
} from '@/views/orders/filters'
import {
  describePrintQueueError,
  summarizeBatchResult,
} from './printQueue'

const route = useRoute()
const router = useRouter()

const PAGE_SIZE = 20
const canPrint = hasPermission('print.execute')

const skeletonColumns = [
  { span: 170, bar: 72 },
  { span: 150, bar: 78 },
  { span: 110, bar: 60 },
  { span: 130, bar: 66 },
  { span: 110, bar: 54 },
  { span: 100, bar: 52 },
  { span: 100, bar: 58 },
  { span: 80, bar: 44 },
  { span: 170, bar: 68 },
  { span: 90, bar: 46 },
  { span: 160, bar: 48 },
]

const filters = ref<OrderFilters>(defaultPrintQueueFilters())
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
      f.status !== 'pending_print' ||
      f.printStatus ||
      f.codOverdue,
  )
})
const page = ref(1)
const total = ref(0)
const items = ref<OrderSummary[]>([])
const selected = ref<OrderSummary[]>([])
const loading = ref(false)
const error = ref<ApiError | null>(null)
const forbiddenText = ref('')
const batchVisible = ref(false)

function formatTime(value: string | null | undefined): string {
  if (!value) return '—'
  return new Date(value).toLocaleString('zh-CN', { hour12: false })
}

async function load(): Promise<void> {
  loading.value = true
  error.value = null
  forbiddenText.value = ''
  try {
    const data = await fetchAdminOrders(toQuery(filters.value, page.value, PAGE_SIZE))
    items.value = data.items
    total.value = data.page.total
  } catch (caught) {
    const failure = describePrintQueueError(caught)
    if (failure.kind === 'forbidden') {
      forbiddenText.value = failure.message
      items.value = []
      total.value = 0
      return
    }
    if (failure.kind === 'conflict') {
      ElMessage.warning(`${failure.message}，已刷新列表`)
      await load()
      return
    }
    if (caught instanceof ApiError) {
      error.value = caught
      items.value = []
      total.value = 0
      return
    }
    throw caught
  } finally {
    loading.value = false
  }
}

async function search(): Promise<void> {
  page.value = 1
  await router.replace({ query: toQueueRouteQuery(filters.value, page.value) })
  await load()
}

async function changePage(next: number): Promise<void> {
  page.value = next
  await router.replace({ query: toQueueRouteQuery(filters.value, page.value) })
  await load()
}

async function resetFilters(): Promise<void> {
  filters.value = defaultPrintQueueFilters()
  page.value = 1
  await router.replace({ query: toQueueRouteQuery(filters.value, page.value) })
  await load()
}

function openDetail(row: OrderSummary): void {
  void router.push({ name: 'order-detail', params: { orderNo: row.order_no } })
}

function openWorkbench(row: OrderSummary): void {
  void router.push({ name: 'print-workbench', query: { order_no: row.order_no } })
}

function onSelectionChange(rows: OrderSummary[]): void {
  selected.value = rows
}

async function onBatchDone(result: PrintJobBatchResult): Promise<void> {
  const summary = summarizeBatchResult(result)
  if (summary.failed > 0) {
    ElMessage.warning(`有 ${summary.failed} 单生成失败，详见结果列表`)
  }
  for (const item of result.results) {
    if (item.job_id !== null && !item.skipped && !item.error) {
      window.open(
        router.resolve({ name: 'print-workbench', query: { job: String(item.job_id) } }).href,
        '_blank',
      )
    }
  }
  await load()
}

function copyRequestId(requestId: string): void {
  void navigator.clipboard?.writeText(requestId)
  ElMessage.success('request_id 已复制')
}

onMounted(async () => {
  const restored = fromQuery(route.query as Record<string, string | string[] | undefined>)
  filters.value = restored.filters.status ? restored.filters : defaultPrintQueueFilters()
  page.value = restored.page
  await load()
})
</script>

<template>
  <div class="print-queue">
    <div class="page-head">
      <div>
        <h1 class="page-title">待打印队列</h1>
        <p class="page-desc">仅人工确认出纸才算已打印；已打印订单默认跳过</p>
      </div>
    </div>

    <OrderFilterBar v-model="filters" :loading="loading" @search="search" @reset="resetFilters" />

    <el-card shadow="never" class="card">
      <template #header>
        <div class="card-header">
          <span>待打印订单</span>
          <span class="hint">共 {{ total }} 条 · 仅人工确认出纸才算已打印</span>
        </div>
      </template>

      <el-alert
        v-if="!canPrint"
        type="info"
        :closable="false"
        show-icon
        title="当前账号没有 print.execute 权限：可查看列表，但不能打印或批量打印。"
        class="notice"
      />

      <TableSkeleton v-if="loading && items.length === 0" :rows="8" :columns="skeletonColumns" />

      <el-alert v-else-if="forbiddenText" type="error" :closable="false" show-icon :title="forbiddenText" />

      <el-alert
        v-else-if="error"
        type="error"
        :closable="false"
        show-icon
        :title="error.message"
      >
        <div class="error-body">
          <span>{{ error.code }}</span>
          <span v-if="error.requestId">
            request_id：{{ error.requestId }}
            <el-button link type="primary" size="small" @click="copyRequestId(error.requestId)">
              复制
            </el-button>
          </span>
        </div>
      </el-alert>

      <el-empty v-else-if="items.length === 0">
        <template #description>
          <template v-if="hasActiveFilters">
            <p>没有符合条件的订单</p>
            <p class="el-empty__desc">试试调整订单状态或日期范围</p>
          </template>
          <template v-else>
            <p>还没有待打印订单</p>
            <p class="el-empty__desc">订单出库前会进入待打印队列</p>
          </template>
        </template>
        <el-button v-if="hasActiveFilters" type="primary" @click="resetFilters">清空筛选条件</el-button>
        <el-button v-else type="primary" :loading="loading" @click="load">刷新</el-button>
      </el-empty>

      <template v-else>
        <div v-if="canPrint" class="toolbar">
          <el-button
            type="primary"
            :disabled="selected.length === 0"
            @click="batchVisible = true"
          >
            批量打印（{{ selected.length }}）
          </el-button>
          <span class="hint">已打印订单默认跳过；服务端生成任务后逐单打开打印窗口</span>
        </div>

        <el-table
          :data="items"
          v-loading="loading"
          row-key="order_no"
          @selection-change="onSelectionChange"
        >
          <el-table-column v-if="canPrint" type="selection" width="46" />
          <el-table-column prop="order_no" label="订单号" width="170" />
          <el-table-column prop="company_name" label="客户公司" min-width="150" show-overflow-tooltip />
          <el-table-column prop="warehouse_name" label="仓库" width="110" show-overflow-tooltip />
          <el-table-column label="商品种数/总件数" width="130" align="right">
            <template #default="{ row }">
              {{ row.item_kind_count ?? '—' }} 种 / {{ row.total_qty ?? '—' }} 件
            </template>
          </el-table-column>
          <el-table-column label="应付" width="110" align="right">
            <template #default="{ row }">
              <strong>{{ formatCent(row.payable_cent) }}</strong>
            </template>
          </el-table-column>
          <el-table-column label="支付方式" width="100">
            <template #default="{ row }">{{ paymentMethodLabel(row.payment_method) }}</template>
          </el-table-column>
          <el-table-column label="打印状态" width="100">
            <template #default="{ row }">
              <PrintStatusTag :status="row.print_status" />
            </template>
          </el-table-column>
          <el-table-column label="版次" width="80" align="right">
            <template #default="{ row }">
              {{ row.version_no ? `V${row.version_no}` : '—' }}
            </template>
          </el-table-column>
          <el-table-column label="最近打印时间" width="170">
            <template #default="{ row }">{{ formatTime(row.last_printed_at) }}</template>
          </el-table-column>
          <el-table-column label="补打次数" width="90" align="right">
            <template #default="{ row }">{{ Math.max((row.print_count ?? 0) - 1, 0) }}</template>
          </el-table-column>
          <el-table-column label="操作" width="160" fixed="right">
            <template #default="{ row }">
              <el-button link type="primary" size="small" @click.stop="openDetail(row)">详情</el-button>
              <el-button
                v-if="canPrint"
                link
                type="primary"
                size="small"
                @click.stop="openWorkbench(row)"
              >
                打印
              </el-button>
            </template>
          </el-table-column>
        </el-table>

        <div class="pager">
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

    <BatchPrintDialog
      v-model="batchVisible"
      :order-nos="selected.map((item) => item.order_no)"
      @done="onBatchDone"
      @conflict="load"
    />
  </div>
</template>

<style scoped>
.print-queue {
  display: flex;
  flex-direction: column;
  gap: var(--layout-section-gap);
}

.card-header {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
}

.hint {
  color: var(--color-text-tertiary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.notice {
  margin-bottom: 12px;
}

.toolbar {
  display: flex;
  gap: 12px;
  align-items: center;
  margin-bottom: 12px;
}

.error-body {
  display: flex;
  gap: 12px;
  align-items: center;
  font-size: var(--font-caption-size);
}

.pager {
  display: flex;
  justify-content: flex-end;
  align-items: center;
  min-height: var(--table-pagination-height);
  margin-top: 12px;
}
</style>
