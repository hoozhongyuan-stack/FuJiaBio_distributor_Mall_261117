<script setup lang="ts">
/**
 * B5-1 销售收款流水（S12，finance.receipt.view）：只读列表 + 详情抽屉，
 * 无任何写按钮；金额统一走 utils/money.ts 的 formatCent。
 */
import { onMounted, ref } from 'vue'
import { ElMessage } from 'element-plus'
import PageHeader from '@/components/layout/PageHeader.vue'
import TableSkeleton from '@/components/TableSkeleton.vue'
import { fetchSalesReceipt, fetchSalesReceipts } from '@/api/endpoints'
import { ApiError } from '@/api/http'
import type { SalesReceiptRow } from '@/api/types'
import { formatCent } from '@/utils/money'
import { describeActionError } from '@/views/m4/common'
import {
  receiptAmountText,
  receiptKindLabel,
  receiptMethodLabel,
  salesReceiptsEmptyText,
  salesReceiptsForbiddenText,
} from './finance'

const PAGE_SIZE = 20

const financeSkeletonColumns = [
  { span: 170, bar: 72 },
  { span: 110, bar: 55 },
  { span: 80, bar: 48 },
  { span: 130, bar: 60 },
  { span: 120, bar: 58 },
  { span: 170, bar: 64 },
  { span: 150, bar: 56 },
  { span: 130, bar: 52 },
  { span: 110, bar: 48 },
]
const detailSkeletonColumns = [
  { span: 220, bar: 72 },
  { span: 260, bar: 64 },
]

const loading = ref(false)
const forbidden = ref('')
const error = ref('')
const rows = ref<SalesReceiptRow[]>([])
const total = ref(0)
const page = ref(1)

const detailVisible = ref(false)
const detailLoading = ref(false)
const detail = ref<SalesReceiptRow | null>(null)

async function load(): Promise<void> {
  loading.value = true
  forbidden.value = ''
  error.value = ''
  try {
    const data = await fetchSalesReceipts({ page: page.value, page_size: PAGE_SIZE })
    rows.value = data.items
    total.value = data.meta.total
  } catch (caught) {
    const failure = describeActionError(caught, salesReceiptsForbiddenText())
    rows.value = []
    total.value = 0
    if (failure.kind === 'forbidden') {
      forbidden.value = failure.message
    } else if (caught instanceof ApiError) {
      error.value = `${failure.message}（request_id：${caught.requestId}）`
    } else {
      error.value = failure.message
    }
  } finally {
    loading.value = false
  }
}

async function changePage(next: number): Promise<void> {
  page.value = next
  await load()
}

async function openDetail(row: SalesReceiptRow): Promise<void> {
  detailVisible.value = true
  detailLoading.value = true
  detail.value = null
  try {
    detail.value = await fetchSalesReceipt(row.entry_id)
  } catch (caught) {
    ElMessage.warning(describeActionError(caught, salesReceiptsForbiddenText()).message)
    detailVisible.value = false
  } finally {
    detailLoading.value = false
  }
}

onMounted(load)
</script>

<template>
  <div class="m4-page">
    <PageHeader title="销售收款流水" description="收款 / 上缴 / 退款冲抵的只读台账；金额单位为元，按发生时间倒序" />

    <el-card shadow="never" class="list-card">
      <div class="blockhead">
        <span class="blockhead__title">收款流水</span>
        <span class="blockhead__hint">只读：本页不提供登记或调整入口</span>
      </div>

      <TableSkeleton v-if="loading && rows.length === 0" :rows="8" :columns="financeSkeletonColumns" />
      <el-alert v-else-if="forbidden" type="error" :closable="false" show-icon :title="forbidden" />
      <el-alert v-else-if="error" type="error" :closable="false" show-icon :title="error">
        <el-button size="small" type="primary" plain :loading="loading" data-test="retry" @click="load">重新加载</el-button>
      </el-alert>
      <el-empty v-else-if="rows.length === 0" :description="salesReceiptsEmptyText()">
        <el-button type="primary" :loading="loading" data-test="refresh" @click="load">刷新</el-button>
      </el-empty>
      <template v-else>
        <el-table :data="rows" v-loading="loading" row-key="entry_id" data-test="sales-receipts-table">
          <el-table-column label="发生时间" width="170">
            <template #default="{ row }">{{ row.occurred_at?.replace('T', ' ').slice(0, 16) || '—' }}</template>
          </el-table-column>
          <el-table-column label="类型" width="110">
            <template #default="{ row }">
              <el-tag size="small" disable-transitions>{{ receiptKindLabel(row.kind) }}</el-tag>
            </template>
          </el-table-column>
          <el-table-column label="方向" width="80">
            <template #default="{ row }">{{ row.direction === 'in' ? '收入' : '付出' }}</template>
          </el-table-column>
          <el-table-column label="金额" width="130" align="right">
            <template #default="{ row }">
              <strong :class="row.amount_cent < 0 ? 'amount-negative' : ''">{{ receiptAmountText(row) }}</strong>
            </template>
          </el-table-column>
          <el-table-column label="方式" width="120">
            <template #default="{ row }">{{ receiptMethodLabel(row.method) }}</template>
          </el-table-column>
          <el-table-column prop="order_no" label="订单号" width="170" show-overflow-tooltip>
            <template #default="{ row }">{{ row.order_no || '—' }}</template>
          </el-table-column>
          <el-table-column prop="customer_name" label="客户" min-width="150" show-overflow-tooltip>
            <template #default="{ row }">{{ row.customer_name || '—' }}</template>
          </el-table-column>
          <el-table-column prop="source_type" label="来源" width="130" show-overflow-tooltip />
          <el-table-column label="操作" width="110" fixed="right">
            <template #default="{ row }">
              <el-button link type="primary" size="small" data-test="open-receipt" @click="openDetail(row)">详情</el-button>
            </template>
          </el-table-column>
        </el-table>
        <div class="list-pager">
          <el-pagination
            :current-page="page"
            :page-size="PAGE_SIZE"
            :total="total"
            layout="total, prev, pager, next"
            @current-change="changePage"
          />
        </div>
      </template>
    </el-card>

    <el-drawer v-model="detailVisible" title="销售收款流水详情" size="520px">
      <TableSkeleton v-if="detailLoading" :rows="10" :columns="detailSkeletonColumns" />
      <el-descriptions v-else-if="detail" :column="1" border size="small" data-test="receipt-detail">
        <el-descriptions-item label="流水号">{{ detail.entry_id }}</el-descriptions-item>
        <el-descriptions-item label="发生时间">{{ detail.occurred_at?.replace('T', ' ') || '—' }}</el-descriptions-item>
        <el-descriptions-item label="类型">{{ receiptKindLabel(detail.kind) }}</el-descriptions-item>
        <el-descriptions-item label="方向">{{ detail.direction === 'in' ? '收入' : '付出' }}</el-descriptions-item>
        <el-descriptions-item label="金额">
          <strong>{{ formatCent(detail.amount_cent) }}</strong>
        </el-descriptions-item>
        <el-descriptions-item label="方式">{{ receiptMethodLabel(detail.method) }}</el-descriptions-item>
        <el-descriptions-item label="订单号">{{ detail.order_no || '—' }}</el-descriptions-item>
        <el-descriptions-item label="客户">{{ detail.customer_name || '—' }}</el-descriptions-item>
        <el-descriptions-item label="任务编号">{{ detail.task_no || '—' }}</el-descriptions-item>
        <el-descriptions-item label="来源类型">{{ detail.source_type }}</el-descriptions-item>
        <el-descriptions-item label="来源单号">{{ detail.source_no || '—' }}</el-descriptions-item>
        <el-descriptions-item label="备注">{{ detail.note || '—' }}</el-descriptions-item>
      </el-descriptions>
    </el-drawer>
  </div>
</template>

<style scoped>
.amount-negative {
  color: var(--color-text-danger);
}
</style>
