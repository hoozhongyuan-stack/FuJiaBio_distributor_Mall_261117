<script setup lang="ts">
import { onMounted, reactive, ref } from 'vue'
import { ElMessage } from 'element-plus'

import { fetchPaperReceiptDetail, fetchPaperReceipts } from '@/api/finance'
import { ApiError } from '@/api/http'
import type { PaperReceiptDetail, PaperReceiptPage, PaperReceiptSummary } from '@/api/types'
import ReceiptReceiveDialog from '@/components/finance/ReceiptReceiveDialog.vue'
import TableSkeleton from '@/components/TableSkeleton.vue'
import { formatCent } from '@/utils/money'
import { copyKindLabel, receiptStatusLabel, receiptStatusType } from '@/utils/status'
import {
  describeReceiptError,
  missingPagesText,
  paperReceiptEmptyText,
  receiptProgressText,
} from './paperReceipts'

const PAGE_SIZE = 20

const skeletonColumns = [
  { span: 160, bar: 70 },
  { span: 170, bar: 70 },
  { span: 110, bar: 58 },
  { span: 170, bar: 68 },
  { span: 130, bar: 56 },
  { span: 190, bar: 78 },
  { span: 180, bar: 82 },
  { span: 110, bar: 55 },
  { span: 110, bar: 55 },
  { span: 120, bar: 55 },
  { span: 110, bar: 52 },
  { span: 120, bar: 48 },
]

const detailSkeletonColumns = [
  { span: 100, bar: 58 },
  { span: 80, bar: 45 },
  { span: 140, bar: 64 },
  { span: 100, bar: 52 },
  { span: 170, bar: 68 },
  { span: 120, bar: 58 },
  { span: 110, bar: 48 },
]
const filters = reactive({ courierId: '', status: '', noteNo: '' })
const page = ref(1)
const total = ref(0)
const items = ref<PaperReceiptSummary[]>([])
const loading = ref(false)
const error = ref<ApiError | null>(null)
const forbiddenText = ref('')

const detailVisible = ref(false)
const detailLoading = ref(false)
const detail = ref<PaperReceiptDetail | null>(null)
const receiveVisible = ref(false)
const activePage = ref<PaperReceiptPage | null>(null)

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
    const data = await fetchPaperReceipts({
      courier_id: positiveInt(filters.courierId),
      status: filters.status || undefined,
      note_no: filters.noteNo.trim() || undefined,
      page: page.value,
      page_size: PAGE_SIZE,
    })
    items.value = data.items
    total.value = data.meta.total
  } catch (caught) {
    const failure = describeReceiptError(caught)
    if (failure.kind === 'forbidden') {
      forbiddenText.value = failure.message
      items.value = []
      total.value = 0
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
  await load()
}

async function resetFilters(): Promise<void> {
  filters.courierId = ''
  filters.status = ''
  filters.noteNo = ''
  page.value = 1
  await load()
}

async function changePage(next: number): Promise<void> {
  page.value = next
  await load()
}

async function openDetail(row: PaperReceiptSummary): Promise<void> {
  detailLoading.value = true
  detailVisible.value = true
  detail.value = null
  try {
    detail.value = await fetchPaperReceiptDetail(row.note_no)
  } catch (caught) {
    const failure = describeReceiptError(caught)
    if (failure.kind === 'conflict') {
      ElMessage.warning(`${failure.message}，已刷新`)
      await load()
      return
    }
    if (caught instanceof ApiError) {
      ElMessage.error(`${caught.message}（${caught.code}）`)
      return
    }
    throw caught
  } finally {
    detailLoading.value = false
  }
}

function openReceive(pageRow: PaperReceiptPage): void {
  if (pageRow.status !== 'pending') {
    ElMessage.info('该页不是待交回状态')
    return
  }
  activePage.value = pageRow
  receiveVisible.value = true
}

async function onReceiveUpdated(): Promise<void> {
  await load()
  if (detail.value) {
    try {
      detail.value = await fetchPaperReceiptDetail(detail.value.summary.note_no)
    } catch {
      detailVisible.value = false
    }
  }
}

async function onReceiveConflict(message: string): Promise<void> {
  ElMessage.warning(message)
  await onReceiveUpdated()
}

function copyRequestId(requestId: string): void {
  void navigator.clipboard?.writeText(requestId)
  ElMessage.success('request_id 已复制')
}

onMounted(load)
</script>

<template>
  <div class="paper-receipts">
    <div class="page-head">
      <div>
        <h1 class="page-title">纸质回单核对</h1>
        <p class="page-desc">按送货单聚合两联回单交回情况，缺联与欠款分列</p>
      </div>
    </div>

    <el-card shadow="never" class="filter-card">
      <el-form :model="filters" inline>
        <el-form-item label="单号">
          <el-input v-model="filters.noteNo" clearable placeholder="送货单号" style="width: 170px" />
        </el-form-item>
        <el-form-item label="配送员 id">
          <el-input v-model="filters.courierId" clearable style="width: 100px" />
        </el-form-item>
        <el-form-item label="回单状态">
          <el-select v-model="filters.status" clearable placeholder="全部" style="width: 130px">
            <el-option label="待交回" value="pending" />
            <el-option label="部分交回" value="partial" />
            <el-option label="已收齐" value="received" />
            <el-option label="缺联" value="missing" />
          </el-select>
        </el-form-item>
        <el-form-item>
          <el-button type="primary" :loading="loading" @click="search">查询</el-button>
          <el-button @click="resetFilters">清空筛选</el-button>
        </el-form-item>
      </el-form>
    </el-card>

    <el-card shadow="never">
      <template #header>
        <div class="card-header">
          <span>纸质回单核对</span>
          <span class="hint">
            按送货单聚合：应交页数 = active 版本页数 × 2 联，客户联不计应交；缺联与欠款分列
          </span>
        </div>
      </template>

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
          <p>{{ paperReceiptEmptyText() }}</p>
          <p class="el-empty__desc">签收后的纸质回单待交回时会显示在这里</p>
        </template>
        <el-button type="primary" @click="resetFilters">清空筛选</el-button>
      </el-empty>

      <template v-else>
        <el-table :data="items" v-loading="loading" row-key="note_no">
          <el-table-column prop="note_no" label="送货单号" width="160" />
          <el-table-column prop="order_no" label="订单号" width="170" />
          <el-table-column label="配送员" width="110">
            <template #default="{ row }">{{ row.courier_name ?? '—' }}</template>
          </el-table-column>
          <el-table-column label="签收时间" width="170">
            <template #default="{ row }">{{ formatTime(row.signed_at) }}</template>
          </el-table-column>
          <el-table-column label="应交页数（每联）" width="130" align="right">
            <template #default="{ row }">{{ row.expected_pages }}</template>
          </el-table-column>
          <el-table-column label="两联实收" width="190">
            <template #default="{ row }">{{ receiptProgressText(row) }}</template>
          </el-table-column>
          <el-table-column label="缺联清单" min-width="180" show-overflow-tooltip>
            <template #default="{ row }">{{ missingPagesText(row.missing) }}</template>
          </el-table-column>
          <el-table-column label="代收金额" width="110" align="right">
            <template #default="{ row }">{{ formatCent(row.receivable_cent) }}</template>
          </el-table-column>
          <el-table-column label="已交货款" width="110" align="right">
            <template #default="{ row }">{{ formatCent(row.confirmed_cent) }}</template>
          </el-table-column>
          <el-table-column label="差异（欠款）" width="120" align="right">
            <template #default="{ row }">
              <strong>{{ formatCent(row.diff_cent) }}</strong>
            </template>
          </el-table-column>
          <el-table-column label="回单状态" width="110">
            <template #default="{ row }">
              <el-tag :type="receiptStatusType(row.status)" size="small" disable-transitions>
                {{ receiptStatusLabel(row.status) }}
              </el-tag>
            </template>
          </el-table-column>
          <el-table-column label="操作" width="120" fixed="right">
            <template #default="{ row }">
              <el-button link type="primary" size="small" @click="openDetail(row)">核对明细</el-button>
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

    <el-dialog v-model="detailVisible" title="回单核对明细" width="760px">
      <TableSkeleton v-if="detailLoading" :rows="12" :columns="detailSkeletonColumns" />
      <template v-else-if="detail">
        <el-descriptions :column="2" border size="small" class="detail-summary">
          <el-descriptions-item label="送货单号">{{ detail.summary.note_no }}</el-descriptions-item>
          <el-descriptions-item label="订单号">{{ detail.summary.order_no }}</el-descriptions-item>
          <el-descriptions-item label="应交页数">{{ detail.summary.expected_pages }} 页/联</el-descriptions-item>
          <el-descriptions-item label="两联实收">{{ receiptProgressText(detail.summary) }}</el-descriptions-item>
          <el-descriptions-item label="缺联">{{ missingPagesText(detail.summary.missing) }}</el-descriptions-item>
          <el-descriptions-item label="回单状态">
            {{ receiptStatusLabel(detail.summary.status) }}
          </el-descriptions-item>
          <el-descriptions-item label="代收金额">
            {{ formatCent(detail.summary.receivable_cent) }} 元
          </el-descriptions-item>
          <el-descriptions-item label="差异（欠款）">
            {{ formatCent(detail.summary.diff_cent) }} 元
          </el-descriptions-item>
        </el-descriptions>

        <el-table :data="detail.pages" size="small">
          <el-table-column label="联次" width="100">
            <template #default="{ row }">{{ copyKindLabel(row.copy_kind) }}</template>
          </el-table-column>
          <el-table-column prop="page_no" label="页码" width="80" align="right" />
          <el-table-column label="版本" width="140">
            <template #default="{ row }">
              {{ row.note_version_id === null ? '版本未知（旧行）' : `版本 #${row.note_version_id}` }}
            </template>
          </el-table-column>
          <el-table-column label="状态" width="100">
            <template #default="{ row }">
              <el-tag :type="row.status === 'received' ? 'success' : row.status === 'missing' ? 'danger' : 'warning'" size="small" disable-transitions>
                {{ row.status === 'pending' ? '待交回' : row.status === 'received' ? '已交回' : '缺联' }}
              </el-tag>
            </template>
          </el-table-column>
          <el-table-column label="交回时间" width="170">
            <template #default="{ row }">{{ formatTime(row.received_at) }}</template>
          </el-table-column>
          <el-table-column prop="archived_location" label="归档位置" min-width="120" />
          <el-table-column label="操作" width="110" fixed="right">
            <template #default="{ row }">
              <el-button
                v-if="row.status === 'pending'"
                link
                type="primary"
                size="small"
                @click="openReceive(row)"
              >
                登记交回
              </el-button>
              <span v-else>—</span>
            </template>
          </el-table-column>
        </el-table>
      </template>
    </el-dialog>

    <ReceiptReceiveDialog
      v-model="receiveVisible"
      :page="activePage"
      @updated="onReceiveUpdated"
      @conflict="onReceiveConflict"
    />
  </div>
</template>

<style scoped>
.paper-receipts {
  display: flex;
  flex-direction: column;
  gap: var(--layout-section-gap);
}

.card-header {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 12px;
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

.pager {
  display: flex;
  justify-content: flex-end;
  align-items: center;
  min-height: var(--table-pagination-height);
  margin-top: 12px;
}

.detail-summary {
  margin-bottom: 12px;
}
</style>
