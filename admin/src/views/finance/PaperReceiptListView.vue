<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue'
import { ElMessage, ElMessageBox } from 'element-plus'

import { batchConfirmReceipts, fetchPaperReceiptDetail, fetchPaperReceipts } from '@/api/finance'
import { ApiError, newIdempotencyKey } from '@/api/http'
import type { BatchActionResult, PaperReceiptDetail, PaperReceiptPage, PaperReceiptSummary } from '@/api/types'
import PageHeader from '@/components/layout/PageHeader.vue'
import ReceiptReceiveDialog from '@/components/finance/ReceiptReceiveDialog.vue'
import TableSkeleton from '@/components/TableSkeleton.vue'
import { hasPermission } from '@/stores/session'
import { formatCent } from '@/utils/money'
import { copyKindLabel, receiptStatusLabel, receiptStatusType } from '@/utils/status'
import {
  describeReceiptError,
  missingPagesText,
  paperReceiptEmptyText,
  receiptProgressText,
} from './paperReceipts'

const PAGE_SIZE = 20
// P1-1：批量核对单次上限 200（与后端一致，前端先拦截）。
const MAX_BATCH_CONFIRM = 200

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
const hasActiveFilters = computed(() =>
  Boolean(filters.courierId || filters.status || filters.noteNo.trim()),
)
const error = ref<ApiError | null>(null)
const forbiddenText = ref('')

const detailVisible = ref(false)
const detailLoading = ref(false)
const detail = ref<PaperReceiptDetail | null>(null)
const receiveVisible = ref(false)
const activePage = ref<PaperReceiptPage | null>(null)

// P1-1：批量核对动作条（跨页累积勾选送货单行，把各行 receipt_ids 展平去重传给 batch-confirm）。
const canConfirm = computed(() => hasPermission('receipt.confirm'))
const selectedRows = ref<PaperReceiptSummary[]>([])
const receiptTableRef = ref<{ clearSelection: () => void } | null>(null)
const batchSubmitting = ref(false)
const batchResult = ref<BatchActionResult | null>(null)
const batchResultVisible = ref(false)

/** 选中送货单行数（用于展示「X 张送货单」）。 */
const selectedCount = computed(() => selectedRows.value.length)

/** 展平去重选中行的 receipt_ids——后端 422 判定与上限都按这个数（一单多行，不能按送货单行数）。 */
function flattenedReceiptIds(): number[] {
  const set = new Set<number>()
  for (const row of selectedRows.value) {
    for (const id of row.receipt_ids ?? []) set.add(id)
  }
  return [...set]
}

/** P1-3：上限/警告统一按展平后的回单行数（不是送货单行数——一单常见 4 行）。 */
const receiptLineCount = computed(() => flattenedReceiptIds().length)
const selectedOverLimit = computed(() => receiptLineCount.value > MAX_BATCH_CONFIRM)
const selectedNearLimit = computed(() => receiptLineCount.value >= MAX_BATCH_CONFIRM - 20 && receiptLineCount.value <= MAX_BATCH_CONFIRM)

function onSelectionChange(rows: PaperReceiptSummary[]): void {
  selectedRows.value = rows
}

function clearSelection(): void {
  selectedRows.value = []
  receiptTableRef.value?.clearSelection()
}

function failedRef(item: { task_no?: string; receipt_id?: number }): string {
  return item.task_no ?? (item.receipt_id !== undefined ? `#${item.receipt_id}` : '—')
}

async function submitBatchConfirm(): Promise<void> {
  if (selectedRows.value.length === 0) {
    ElMessage.warning('请先勾选要核对的送货单')
    return
  }
  const receiptIds = flattenedReceiptIds()
  if (receiptIds.length === 0) {
    ElMessage.info('所选送货单没有待核对的回单行（已全部收齐或缺联）')
    return
  }
  // P1-3：超限判定按展平后的回单行数，不是送货单行数。
  if (receiptIds.length > MAX_BATCH_CONFIRM) {
    ElMessage.warning(`单次批量核对上限 ${MAX_BATCH_CONFIRM} 行待核对回单，当前展开 ${receiptIds.length} 行，请先减少勾选`)
    return
  }
  // P2-f：确认弹窗写清两个「行」单位——送货单 X 张 / 待核对回单行 Y（展平去重后）。
  try {
    await ElMessageBox.confirm(
      `将对 ${selectedCount.value} 张送货单展开的 ${receiptIds.length} 行待核对回单执行批量核对，是否继续？`,
      '批量核对确认',
      { confirmButtonText: '确认', cancelButtonText: '取消', type: 'warning' },
    )
  } catch {
    return // 用户取消
  }
  batchSubmitting.value = true
  try {
    const result = await batchConfirmReceipts(receiptIds, newIdempotencyKey('batch-confirm'))
    batchResult.value = result
    batchResultVisible.value = true
    clearSelection()
    await load()
  } catch (caught) {
    // 命中 5xx/锁超时（503/409 processing）属于整批中止，按系统错误展示，
    // 不能混同为「部分成功」的业务失败。
    // P2：409 conflict 对齐 receive 路径——提示「已刷新」并重载列表（版本冲突后状态已变）。
    const failure = describeReceiptError(caught)
    if (failure.kind === 'conflict') {
      ElMessage.warning(`${failure.message}，已刷新`)
      await load()
      return
    }
    if (caught instanceof ApiError && caught.status === 422) {
      ElMessage.warning(caught.details[0]?.reason ?? failure.message)
    } else {
      ElMessage.error(failure.message || '批量核对失败')
    }
  } finally {
    batchSubmitting.value = false
  }
}

async function copyBatchFailures(): Promise<void> {
  const result = batchResult.value
  if (!result) return
  const text = result.failed
    .map((item) => `${failedRef(item)}：${item.code} ${item.reason}`)
    .join('\n')
  // P2-g：await + try/catch，复制失败要提示，不能无脑「已复制」。
  try {
    await navigator.clipboard.writeText(text)
    ElMessage.success('失败明细已复制')
  } catch {
    ElMessage.warning('复制失败，请手动选择文本复制')
  }
}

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
  // P2-h：筛选变化后清空选择（避免跨筛选保留的歧义）。
  clearSelection()
  await load()
}

async function resetFilters(): Promise<void> {
  filters.courierId = ''
  filters.status = ''
  filters.noteNo = ''
  page.value = 1
  // P2-h：重置筛选后清空选择。
  clearSelection()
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
  <div class="paper-receipts">
    <PageHeader title="纸质回单核对" description="按送货单聚合两联回单交回情况，缺联与欠款分列" />

    <el-card shadow="never" class="list-card">
      <div class="card-toolbar">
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
      </div>

      <div class="blockhead">
        <span class="blockhead__title">纸质回单核对</span>
        <span class="blockhead__hint">
          按送货单聚合：应交页数 = active 版本页数 × 2 联，客户联不计应交；缺联与欠款分列
        </span>
      </div>

      <!-- P1-1：批量核对动作条（跨页保留勾选送货单行，展平各行 receipt_ids） -->
      <div
        v-if="canConfirm && selectedCount > 0"
        class="batch-bar"
        :class="{ 'batch-bar--warn': selectedNearLimit, 'batch-bar--over': selectedOverLimit }"
        data-test="batch-bar"
      >
        <span class="batch-bar__text">
          已选 {{ selectedCount }} 张送货单 / 待核对回单行 {{ receiptLineCount }}（跨页保留）
          <template v-if="selectedNearLimit && !selectedOverLimit">，接近单次上限 {{ MAX_BATCH_CONFIRM }} 行</template>
          <template v-if="selectedOverLimit">，已超限（单次上限 {{ MAX_BATCH_CONFIRM }} 行待核对回单）</template>
        </span>
        <el-button
          type="primary"
          size="small"
          data-test="batch-confirm"
          :loading="batchSubmitting"
          :disabled="selectedOverLimit"
          @click="submitBatchConfirm"
        >
          批量核对
        </el-button>
        <el-button link size="small" data-test="batch-clear" @click="clearSelection">清空</el-button>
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
          <p>{{ hasActiveFilters ? paperReceiptEmptyText() : '还没有纸质回单' }}</p>
          <p class="el-empty__desc">签收后的纸质回单待交回时会显示在这里</p>
        </template>
        <el-button v-if="hasActiveFilters" type="primary" @click="resetFilters">清空筛选</el-button>
        <el-button v-else type="primary" :loading="loading" @click="load">刷新</el-button>
      </el-empty>

      <template v-else>
        <el-table
          :ref="receiptTableRef"
          :data="items"
          v-loading="loading"
          row-key="note_no"
          @selection-change="onSelectionChange"
        >
          <el-table-column v-if="canConfirm" type="selection" width="42" reserve-selection />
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

    <!-- P1-1：批量核对结果（成功 N / 失败 M，失败明细可复制） -->
    <el-dialog v-model="batchResultVisible" title="批量核对结果" width="520px" data-test="batch-result">
      <template v-if="batchResult">
        <el-alert
          :type="batchResult.failed.length === 0 ? 'success' : 'warning'"
          :closable="false"
          show-icon
          class="batch-result__alert"
          :title="`成功 ${batchResult.succeeded.length} / 失败 ${batchResult.failed.length}（共 ${batchResult.total} 行）`"
        />
        <template v-if="batchResult.failed.length > 0">
          <div class="batch-result__head">
            <span>失败明细</span>
            <el-button link type="primary" size="small" data-test="batch-copy-failures" @click="copyBatchFailures">
              复制失败明细
            </el-button>
          </div>
          <el-table :data="batchResult.failed" size="small" max-height="260">
            <el-table-column label="回单行" width="160">
              <template #default="{ row }">{{ failedRef(row) }}</template>
            </el-table-column>
            <el-table-column prop="code" label="错误码" width="140" />
            <el-table-column prop="reason" label="原因" show-overflow-tooltip />
          </el-table>
        </template>
      </template>
      <template #footer>
        <el-button type="primary" @click="batchResultVisible = false">知道了</el-button>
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

.error-body {
  display: flex;
  gap: 12px;
  align-items: center;
  font-size: var(--font-caption-size);
}

.detail-summary {
  margin-bottom: 12px;
}

/* P2-d：批量动作条样式收敛到语义 token（--el-color-warning-light-9 / danger-light-9），不硬编码色值 */
.batch-bar {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 8px 12px;
  margin-bottom: 8px;
  background: var(--el-color-info-light-9);
  border: 1px solid var(--color-border-subtle, #e4e7ed);
  border-radius: 6px;
}

.batch-bar--warn {
  border-color: var(--el-color-warning);
  background: var(--el-color-warning-light-9);
}

.batch-bar--over {
  border-color: var(--el-color-danger);
  background: var(--el-color-danger-light-9);
}

.batch-bar__text {
  flex: 1;
  font-size: var(--font-caption-size);
  color: var(--color-text-primary);
}

.batch-result__alert {
  margin-bottom: 12px;
}

.batch-result__head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin-bottom: 8px;
  font-size: var(--font-caption-size);
  color: var(--color-text-primary);
}
</style>
