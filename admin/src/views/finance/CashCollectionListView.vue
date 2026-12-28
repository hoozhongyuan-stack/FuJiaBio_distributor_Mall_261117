<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue'
import { ElMessage } from 'element-plus'

import { fetchCashCollections } from '@/api/finance'
import { ApiError } from '@/api/http'
import type { CashCollectionSummary } from '@/api/types'
import PageHeader from '@/components/layout/PageHeader.vue'
import CollectConfirmDialog from '@/components/finance/CollectConfirmDialog.vue'
import TableSkeleton from '@/components/TableSkeleton.vue'
import { formatCent } from '@/utils/money'
import { collectionStatusLabel, collectionStatusType } from '@/utils/status'
import { describeReceiptError } from './paperReceipts'

const PAGE_SIZE = 20

const skeletonColumns = [
  { span: 170, bar: 72 },
  { span: 170, bar: 70 },
  { span: 110, bar: 58 },
  { span: 170, bar: 68 },
  { span: 110, bar: 55 },
  { span: 120, bar: 55 },
  { span: 110, bar: 55 },
  { span: 110, bar: 52 },
  { span: 120, bar: 48 },
]
const filters = reactive({
  courierId: '',
  status: '',
  dateRange: [] as string[],
})
const page = ref(1)
const total = ref(0)
const outstandingTotalCent = ref(0)
const items = ref<CashCollectionSummary[]>([])
const loading = ref(false)
const hasActiveFilters = computed(
  () => Boolean(filters.courierId || filters.status || filters.dateRange.length > 0),
)
const error = ref<ApiError | null>(null)
const forbiddenText = ref('')
const dialogVisible = ref(false)
const activeRow = ref<CashCollectionSummary | null>(null)

function positiveInt(raw: string): number | undefined {
  if (!raw.trim()) return undefined
  const value = Number(raw)
  return Number.isInteger(value) && value > 0 ? value : undefined
}

function formatTime(value: string | null): string {
  if (!value) return '—'
  return new Date(value).toLocaleString('zh-CN', { hour12: false })
}

async function load(): Promise<void> {
  loading.value = true
  error.value = null
  forbiddenText.value = ''
  try {
    const data = await fetchCashCollections({
      courier_id: positiveInt(filters.courierId),
      status: filters.status || undefined,
      from: filters.dateRange[0] || undefined,
      to: filters.dateRange[1] || undefined,
      page: page.value,
      page_size: PAGE_SIZE,
    })
    items.value = data.items
    total.value = data.meta.total
    outstandingTotalCent.value = data.outstanding_total_cent
  } catch (caught) {
    const failure = describeReceiptError(caught)
    if (failure.kind === 'forbidden') {
      forbiddenText.value = '无代收交款权限'
      items.value = []
      total.value = 0
      outstandingTotalCent.value = 0
      return
    }
    if (caught instanceof ApiError) {
      error.value = caught
      items.value = []
      total.value = 0
      outstandingTotalCent.value = 0
      return
    }
    throw caught
  } finally {
    loading.value = false
  }
}

async function search(): Promise<void> {
  page.value = 1
  await load()
}

async function resetFilters(): Promise<void> {
  filters.courierId = ''
  filters.status = ''
  filters.dateRange = []
  page.value = 1
  await load()
}

async function changePage(next: number): Promise<void> {
  page.value = next
  await load()
}

function openConfirm(row: CashCollectionSummary): void {
  activeRow.value = row
  dialogVisible.value = true
}

async function copyRequestId(requestId: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(requestId)
    ElMessage.success('request_id 已复制')
  } catch {
    ElMessage.warning(`复制失败，请手工记录：${requestId}`)
  }
}

onMounted(load)
</script>

<template>
  <div class="cash-collections">
    <PageHeader title="代收交款" description="按配送员与签收日期核对代收金额，登记交款不改订单状态" />

    <el-card shadow="never" class="summary-card">
      <div class="summary">
        <span>待上交合计</span>
        <strong class="summary-amount">{{ formatCent(outstandingTotalCent) }} 元</strong>
        <span class="hint">口径 = Σ 应收 − Σ 已确认</span>
      </div>
    </el-card>

    <el-card shadow="never" class="list-card">
      <div class="card-toolbar">
        <el-form :model="filters" inline>
          <el-form-item label="配送员 id">
            <el-input v-model="filters.courierId" clearable style="width: 100px" />
          </el-form-item>
          <el-form-item label="交款状态">
            <el-select v-model="filters.status" clearable placeholder="全部" style="width: 130px">
              <el-option label="待代收" value="pending" />
              <el-option label="部分上交" value="partial" />
              <el-option label="已交清" value="cleared" />
            </el-select>
          </el-form-item>
          <el-form-item label="签收日期">
            <el-date-picker
              v-model="filters.dateRange"
              type="daterange"
              value-format="YYYY-MM-DD"
              start-placeholder="开始"
              end-placeholder="结束"
              style="width: 240px"
            />
          </el-form-item>
          <el-form-item>
            <el-button type="primary" :loading="loading" @click="search">查询</el-button>
            <el-button @click="resetFilters">清空筛选</el-button>
          </el-form-item>
        </el-form>
      </div>

      <div class="blockhead">
        <span class="blockhead__title">代收交款</span>
        <span class="blockhead__hint">三轴独立：登记交款不改订单状态、不新增支付单</span>
      </div>

      <TableSkeleton v-if="loading && items.length === 0" :rows="8" :columns="skeletonColumns" />

      <el-alert v-else-if="forbiddenText" type="error" :closable="false" show-icon :title="forbiddenText" />

      <el-alert v-else-if="error" type="error" :closable="false" show-icon :title="error.message">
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
          <p>{{ hasActiveFilters ? '暂无待交款记录' : '还没有待交款记录' }}</p>
          <p class="el-empty__desc">
            {{
              hasActiveFilters
                ? '签收后的代收记录会显示在这里，可先清空筛选查看全部'
                : '签收并产生代收后会显示在这里'
            }}
          </p>
        </template>
        <el-button v-if="hasActiveFilters" type="primary" @click="resetFilters">清空筛选</el-button>
        <el-button v-else type="primary" :loading="loading" @click="load">刷新</el-button>
      </el-empty>

      <template v-else>
        <el-table :data="items" v-loading="loading" row-key="task_no">
          <el-table-column prop="task_no" label="任务号" width="170" />
          <el-table-column prop="order_no" label="订单号" width="170" />
          <el-table-column label="配送员" width="110">
            <template #default="{ row }">{{ row.courier_name ?? '—' }}</template>
          </el-table-column>
          <el-table-column label="签收时间" width="170">
            <template #default="{ row }">{{ formatTime(row.signed_at) }}</template>
          </el-table-column>
          <el-table-column label="原应收" width="110" align="right">
            <template #default="{ row }">{{ formatCent(row.receivable_cent) }}</template>
          </el-table-column>
          <el-table-column label="已确认上交" width="120" align="right">
            <template #default="{ row }">{{ formatCent(row.confirmed_cent) }}</template>
          </el-table-column>
          <el-table-column label="待上交" width="110" align="right">
            <template #default="{ row }">
              <strong>{{ formatCent(row.outstanding_cent) }}</strong>
            </template>
          </el-table-column>
          <el-table-column label="状态" width="110">
            <template #default="{ row }">
              <el-tag :type="collectionStatusType(row.status)" size="small" disable-transitions>
                {{ collectionStatusLabel(row.status) }}
              </el-tag>
            </template>
          </el-table-column>
          <el-table-column label="操作" width="120" fixed="right">
            <template #default="{ row }">
              <el-button
                link
                type="primary"
                size="small"
                :disabled="row.outstanding_cent <= 0"
                @click="openConfirm(row)"
              >
                登记交款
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

    <CollectConfirmDialog v-model="dialogVisible" :collection="activeRow" @updated="load" />
  </div>
</template>

<style scoped>
.cash-collections {
  display: flex;
  flex-direction: column;
  gap: var(--layout-section-gap);
}

.summary-card {
  background: var(--color-bg-header);
}

.summary {
  display: flex;
  gap: 14px;
  align-items: baseline;
}

.summary-amount {
  color: var(--color-text-primary);
  font-size: var(--font-money-size);
  font-weight: var(--font-money-weight);
  line-height: var(--font-money-line-height);
}

.hint {
  color: var(--color-text-tertiary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.error-body {
  display: flex;
  gap: 12px;
  align-items: center;
  font-size: var(--font-caption-size);
}
</style>
