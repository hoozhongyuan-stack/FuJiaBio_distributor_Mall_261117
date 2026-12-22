<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { ElMessage, ElMessageBox } from 'element-plus'

import {
  confirmPrintJob,
  createPrintJob,
  ensureDeliveryNote,
  failPrintJob,
  fetchPrintJobs,
  fetchPrintView,
} from '@/api/documents'
import { ApiError, newIdempotencyKey } from '@/api/http'
import type { PrintJob, PrintView } from '@/api/types'
import PrintPreview from '@/components/print/PrintPreview.vue'
import PrintStatusTag from '@/components/print/PrintStatusTag.vue'
import ReprintDialog from '@/components/print/ReprintDialog.vue'
import TableSkeleton from '@/components/TableSkeleton.vue'
import {
  canConfirmPrint,
  describeWorkbenchError,
  workbenchEmptyText,
} from './printWorkbench'

const route = useRoute()
const router = useRouter()

const PAGE_SIZE = 20

const skeletonColumns = [
  { span: 90, bar: 45 },
  { span: 170, bar: 72 },
  { span: 160, bar: 70 },
  { span: 110, bar: 58 },
  { span: 70, bar: 40 },
  { span: 80, bar: 46 },
  { span: 70, bar: 40 },
  { span: 170, bar: 68 },
  { span: 170, bar: 68 },
  { span: 120, bar: 48 },
]

const previewSkeletonColumns = [
  { span: 180, bar: 72 },
  { span: 120, bar: 55 },
  { span: 100, bar: 48 },
  { span: 120, bar: 52 },
]
const statusFilter = ref('')
const reprintOnly = ref(false)
const page = ref(1)
const total = ref(0)
const jobs = ref<PrintJob[]>([])
const selected = ref<PrintJob | null>(null)
const view = ref<PrintView | null>(null)
const previewPage = ref(1)
const loading = ref(false)
const previewLoading = ref(false)
const confirming = ref(false)
const confirmedCheck = ref(false)
const error = ref<ApiError | null>(null)
const reprintVisible = ref(false)

const canConfirm = computed(() =>
  canConfirmPrint(selected.value?.status, confirmedCheck.value, confirming.value),
)

function formatTime(value: string | null | undefined): string {
  if (!value) return '—'
  return new Date(value).toLocaleString('zh-CN', { hour12: false })
}

async function loadJobs(): Promise<void> {
  loading.value = true
  error.value = null
  try {
    const data = await fetchPrintJobs({
      status: statusFilter.value || undefined,
      is_reprint: reprintOnly.value ? true : undefined,
      page: page.value,
      page_size: PAGE_SIZE,
    })
    jobs.value = data.items
    total.value = data.meta.total
    if (selected.value) {
      const matched = jobs.value.find((job) => job.job_id === selected.value?.job_id) ?? null
      selected.value = matched
    }
  } catch (caught) {
    if (caught instanceof ApiError) {
      error.value = caught
      jobs.value = []
      total.value = 0
      return
    }
    throw caught
  } finally {
    loading.value = false
  }
}

async function loadPreview(job: PrintJob, pageNo = 1): Promise<void> {
  previewLoading.value = true
  try {
    view.value = await fetchPrintView(job.order_no, pageNo)
    previewPage.value = pageNo
  } catch (caught) {
    const failure = describeWorkbenchError(caught)
    if (failure.kind === 'conflict') {
      ElMessage.warning(`${failure.message}，已刷新任务列表`)
      await loadJobs()
      return
    }
    if (caught instanceof ApiError) {
      ElMessage.error(`${caught.message}（${caught.code}）`)
      return
    }
    throw caught
  } finally {
    previewLoading.value = false
  }
}

async function selectJob(job: PrintJob): Promise<void> {
  selected.value = job
  confirmedCheck.value = false
  view.value = null
  await loadPreview(job, 1)
}

async function changePreviewPage(next: number): Promise<void> {
  if (!selected.value || !view.value) return
  if (next < 1 || next > view.value.page_total) return
  await loadPreview(selected.value, next)
}

async function search(): Promise<void> {
  page.value = 1
  selected.value = null
  view.value = null
  await loadJobs()
}

async function changePage(next: number): Promise<void> {
  page.value = next
  await loadJobs()
}

async function onConfirm(): Promise<void> {
  if (!selected.value || !canConfirm.value) return
  confirming.value = true
  try {
    const updated = await confirmPrintJob(
      selected.value.job_id,
      newIdempotencyKey('print-confirm'),
    )
    ElMessage.success('已确认出纸，订单推进到待出库')
    selected.value = updated
    await loadJobs()
    await loadPreview(updated, previewPage.value)
  } catch (caught) {
    const failure = describeWorkbenchError(caught)
    if (failure.kind === 'conflict') {
      ElMessage.warning(`${failure.message}，已刷新`)
      await loadJobs()
      if (selected.value) await loadPreview(selected.value, 1)
      return
    }
    if (caught instanceof ApiError) {
      ElMessage.error(`${caught.message}（${caught.code}）`)
      return
    }
    throw caught
  } finally {
    confirming.value = false
  }
}

async function onFail(): Promise<void> {
  if (!selected.value) return
  let reason = ''
  try {
    const result = await ElMessageBox.prompt('请填写打印失败/卡纸原因', '登记打印失败', {
      inputPlaceholder: '例如：卡纸、缺墨',
      inputValidator: (value: string) => (value.trim() ? true : '原因不能为空'),
    })
    reason = result.value.trim()
  } catch {
    return
  }
  try {
    await failPrintJob(selected.value.job_id, reason, newIdempotencyKey('print-fail'))
    ElMessage.success('已登记打印失败，订单仍停留待打印')
    await loadJobs()
  } catch (caught) {
    const failure = describeWorkbenchError(caught)
    if (failure.kind === 'conflict') {
      ElMessage.warning(`${failure.message}，已刷新`)
      await loadJobs()
      return
    }
    if (caught instanceof ApiError) {
      ElMessage.error(`${caught.message}（${caught.code}）`)
      return
    }
    throw caught
  }
}

async function onReprintCreated(job: PrintJob): Promise<void> {
  await loadJobs()
  await selectJob(job)
}

async function onReprintConflict(message: string): Promise<void> {
  ElMessage.warning(`${message}，已刷新任务列表`)
  await loadJobs()
  if (selected.value) await loadPreview(selected.value, 1)
}

/** 从待打印队列带 `order_no` 进来：建送货单 + 建打印任务后直接选中预览。 */
async function startFromOrder(orderNo: string): Promise<void> {
  try {
    const printView = await ensureDeliveryNote(orderNo, newIdempotencyKey('note-ensure'))
    const job = await createPrintJob(
      printView.note_no,
      { pages: printView.page_total },
      newIdempotencyKey('print-create'),
    )
    await loadJobs()
    const matched = jobs.value.find((item) => item.job_id === job.job_id)
    if (matched) {
      await selectJob(matched)
    } else {
      selected.value = job
      await loadPreview(job, 1)
    }
  } catch (caught) {
    const failure = describeWorkbenchError(caught)
    if (failure.kind === 'conflict') {
      ElMessage.warning(`${failure.message}，请从任务列表选择已有任务`)
      await loadJobs()
      return
    }
    if (caught instanceof ApiError) {
      ElMessage.error(`${caught.message}（${caught.code}）`)
      return
    }
    throw caught
  }
}

function goQueue(): void {
  void router.push({ name: 'orders', query: { tab: 'to_print' } })
}

onMounted(async () => {
  await loadJobs()
  const jobId = Number(route.query.job)
  if (Number.isInteger(jobId) && jobId > 0) {
    const matched = jobs.value.find((item) => item.job_id === jobId)
    if (matched) {
      await selectJob(matched)
      return
    }
  }
  const orderNo = typeof route.query.order_no === 'string' ? route.query.order_no : ''
  if (orderNo) {
    await startFromOrder(orderNo)
  }
})
</script>

<template>
  <div class="print-workbench">
    <div class="page-head">
      <div>
        <h1 class="page-title">打印工作台</h1>
        <p class="page-desc">查看打印任务、三联预览并确认实际出纸；仅确认出纸才算已打印</p>
      </div>
      <div class="page-actions">
        <el-button link type="primary" @click="goQueue">返回待打印队列</el-button>
      </div>
    </div>

    <el-card shadow="never" class="card filter-card">
      <template #header>
        <div class="card-header">
          <span>打印任务</span>
          <span class="hint">共 {{ total }} 条 · 按任务状态与补打筛选</span>
        </div>
      </template>

      <el-form inline class="filter">
        <el-form-item label="任务状态">
          <el-select v-model="statusFilter" clearable placeholder="全部" style="width: 120px">
            <el-option label="待核实出纸" value="pending" />
            <el-option label="已打印" value="printed" />
            <el-option label="失败" value="failed" />
            <el-option label="已作废" value="void" />
          </el-select>
        </el-form-item>
        <el-form-item label="仅补打">
          <el-switch v-model="reprintOnly" />
        </el-form-item>
        <el-form-item>
          <el-button type="primary" :loading="loading" @click="search">查询</el-button>
        </el-form-item>
      </el-form>

      <TableSkeleton v-if="loading && jobs.length === 0" :rows="8" :columns="skeletonColumns" />

      <el-alert v-else-if="error" type="error" :closable="false" show-icon :title="error.message">
        <div class="error-body">
          <span>{{ error.code }}</span>
          <span v-if="error.requestId">request_id：{{ error.requestId }}</span>
        </div>
      </el-alert>

      <el-empty v-else-if="jobs.length === 0">
        <template #description>
          <p>{{ workbenchEmptyText() }}</p>
          <p class="el-empty__desc">从待打印队列选择订单后生成打印任务并开始预览</p>
        </template>
        <el-button type="primary" @click="goQueue">去待打印队列</el-button>
      </el-empty>

      <template v-else>
        <el-table
 :data="jobs" v-loading="loading"
 row-key="job_id"
 highlight-current-row
 @row-click="selectJob">
          <el-table-column prop="job_id" label="任务 id" width="90" />
          <el-table-column prop="order_no" label="订单号" width="170" />
          <el-table-column prop="note_no" label="送货单号" width="160" />
          <el-table-column label="状态" width="110">
            <template #default="{ row }"><PrintStatusTag :status="row.status" /></template>
          </el-table-column>
          <el-table-column prop="attempt_no" label="尝试" width="70" align="right" />
          <el-table-column label="补打" width="80">
            <template #default="{ row }">
              <el-tag v-if="row.is_reprint" type="primary" size="small" disable-transitions>补打</el-tag>
              <span v-else>—</span>
            </template>
          </el-table-column>
          <el-table-column prop="pages" label="页数" width="70" align="right" />
          <el-table-column label="创建时间" width="170">
            <template #default="{ row }">{{ formatTime(row.created_at) }}</template>
          </el-table-column>
          <el-table-column label="确认出纸时间" width="170">
            <template #default="{ row }">{{ formatTime(row.printed_at) }}</template>
          </el-table-column>
          <el-table-column label="操作" width="120" fixed="right">
            <template #default="{ row }">
              <el-button link type="primary" size="small" @click.stop="selectJob(row)">
                预览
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

    <el-card shadow="never" class="card">
      <template #header>
        <div class="card-header">
          <span>三联预览与出纸确认</span>
          <span v-if="selected" class="hint">
            任务 #{{ selected.job_id }} · {{ selected.order_no }} · {{ selected.note_no }}
          </span>
        </div>
      </template>

      <el-empty v-if="!selected">
        <template #description>
          <p>{{ workbenchEmptyText() }}</p>
          <p class="el-empty__desc">从上方列表选择一条打印任务，查看三联预览并确认出纸</p>
        </template>
        <el-button type="primary" @click="goQueue">去待打印队列</el-button>
      </el-empty>

      <template v-else>
        <div class="preview-toolbar">
          <el-button
            size="small"
            :disabled="previewPage <= 1 || previewLoading"
            @click="changePreviewPage(previewPage - 1)"
          >
            上一页
          </el-button>
          <span class="hint">
            第 {{ previewPage }} / {{ view?.page_total ?? 1 }} 页
          </span>
          <el-button
            size="small"
            :disabled="!view || previewPage >= view.page_total || previewLoading"
            @click="changePreviewPage(previewPage + 1)"
          >
            下一页
          </el-button>
          <span class="spacer" />
          <el-button size="small" :disabled="!selected" @click="reprintVisible = true">
            按页补打
          </el-button>
        </div>

        <el-alert
          v-if="selected.status === 'printed'"
          type="success"
          :closable="false"
          show-icon
          class="recycle-hint"
          title="纸单回收提示：财务联与回单联随货带回，签收后交财务在「纸质回单」页登记交回；客户联交客户留存（不计应交）。"
        />

        <PrintPreview v-if="view" :view="view" :loading="previewLoading" />
        <TableSkeleton v-else :rows="12" :columns="previewSkeletonColumns" />

        <div class="confirm-bar">
          <el-checkbox v-model="confirmedCheck" :disabled="selected.status !== 'pending'">
            我已核对实际出纸
          </el-checkbox>
          <el-button type="primary" :disabled="!canConfirm" :loading="confirming" @click="onConfirm">
            已确认出纸
          </el-button>
          <el-button
            type="danger"
            plain
            :disabled="selected.status !== 'pending'"
            @click="onFail"
          >
            打印失败
          </el-button>
          <span class="hint">
            仅预览/取消窗口/入队不算已打印；确认后订单推进到待出库，不扣库存、不收款。
          </span>
        </div>
      </template>
    </el-card>

    <ReprintDialog
      v-if="selected"
      v-model="reprintVisible"
      :note-no="selected.note_no"
      :page-total="view?.page_total ?? selected.pages"
      @created="onReprintCreated"
      @conflict="onReprintConflict"
    />
  </div>
</template>

<style scoped>
.print-workbench {
  display: flex;
  flex-direction: column;
  gap: var(--layout-section-gap);
}

.card-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
}

.filter {
  margin-bottom: 4px;
}

.hint {
  color: var(--color-text-tertiary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.error-body {
  display: flex;
  gap: 12px;
  font-size: var(--font-caption-size);
}

.pager {
  display: flex;
  justify-content: flex-end;
  align-items: center;
  min-height: var(--table-pagination-height);
  margin-top: 12px;
}

.preview-toolbar {
  display: flex;
  gap: 8px;
  align-items: center;
  margin-bottom: 10px;
}

.spacer {
  flex: 1;
}

.confirm-bar {
  display: flex;
  gap: 12px;
  align-items: center;
  flex-wrap: wrap;
  margin-top: 12px;
}

.recycle-hint {
  margin-bottom: 10px;
}
</style>
