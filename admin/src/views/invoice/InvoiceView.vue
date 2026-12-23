<script setup lang="ts">
/**
 * 发票页：开票申请（受理 / 退回 / 登记开票）与发票（红冲 / 详情），附件走统一上传下载。
 *
 * 登记开票与红冲都必须绑定本人上传的附件（后端 `INVOICE_ATTACHMENT_REQUIRED`），
 * 因此表单内直接上传并回填 `file_id`。
 */
import { computed, onMounted, reactive, ref } from 'vue'
import { ElMessage } from 'element-plus'

import PageHeader from '@/components/layout/PageHeader.vue'
import AttachmentField from '@/components/m4/AttachmentField.vue'
import { useQueryTab } from '@/composables/useQueryTab'
import TableSkeleton from '@/components/TableSkeleton.vue'
import { ApiError, newIdempotencyKey } from '@/api/http'
import {
  fetchAdminInvoices,
  fetchInvoiceApplicationDetail,
  fetchInvoiceApplications,
  fetchInvoiceDetail,
  issueInvoice,
  redFlushInvoice,
  reviewInvoiceApplication,
} from '@/api/m4'
import type { Invoice, InvoiceApplication } from '@/api/m4'
import { hasPermission } from '@/stores/session'
import { yuanToFen } from '@/utils/money'
import { money } from '@/views/m4/common'
import {
  applicationEmptyText,
  applicationStatusLabel,
  canIssueApplication,
  canRedFlush,
  canReviewApplication,
  describeInvoiceError,
  invoiceEmptyText,
  invoiceNetCent,
  invoiceStatusLabel,
  invoiceTypeLabel,
  redFlushableCent,
} from './invoice'

const PAGE_SIZE = 20

const applicationSkeletonColumns = [
  { span: 170, bar: 72 },
  { span: 170, bar: 70 },
  { span: 160, bar: 78 },
  { span: 110, bar: 54 },
  { span: 120, bar: 55 },
  { span: 100, bar: 52 },
  { span: 240, bar: 48 },
]

const invoiceSkeletonColumns = [
  { span: 170, bar: 72 },
  { span: 170, bar: 70 },
  { span: 90, bar: 48 },
  { span: 110, bar: 54 },
  { span: 110, bar: 54 },
  { span: 110, bar: 55 },
  { span: 110, bar: 52 },
  { span: 120, bar: 58 },
  { span: 160, bar: 48 },
]

const detailSkeletonColumns = [
  { span: 200, bar: 72 },
  { span: 180, bar: 64 },
  { span: 160, bar: 58 },
]
const INVOICE_TAB_KEYS = ['applications', 'invoices'] as const
const activeTab = useQueryTab<'applications' | 'invoices'>(INVOICE_TAB_KEYS, 'applications')
const filters = reactive({ status: '', orderNo: '' })
const hasActiveFilters = computed(() => Boolean(filters.status || filters.orderNo.trim()))

const applications = ref<InvoiceApplication[]>([])
const appPage = ref(1)
const appTotal = ref(0)
const appLoading = ref(false)
const appForbidden = ref('')
const appError = ref('')

const invoices = ref<Invoice[]>([])
const invPage = ref(1)
const invTotal = ref(0)
const invLoading = ref(false)
const invForbidden = ref('')
const invError = ref('')

const appDetailVisible = ref(false)
const appDetailLoading = ref(false)
const appDetail = ref<InvoiceApplication | null>(null)

const invDetailVisible = ref(false)
const invDetailLoading = ref(false)
const invDetail = ref<Invoice | null>(null)

const rejectVisible = ref(false)
const rejectTarget = ref<InvoiceApplication | null>(null)
const rejectReason = ref('')

const issueVisible = ref(false)
const issueTarget = ref<InvoiceApplication | null>(null)
const issueForm = reactive({
  invoiceNo: '',
  invoiceType: 'normal',
  amountYuan: '',
  issuedDate: '',
  fileId: '',
})

const redVisible = ref(false)
const redTarget = ref<Invoice | null>(null)
const redForm = reactive({ redInvoiceNo: '', amountYuan: '', reason: '', fileId: '' })

const canManage = () => hasPermission('invoice.manage')

function positiveId(raw: string): number | null {
  const value = Number(raw)
  return Number.isInteger(value) && value > 0 ? value : null
}

function requireYuan(raw: string, label: string): number {
  try {
    return yuanToFen(raw)
  } catch {
    throw new Error(`${label}格式须为 元.角分（最多两位小数）`)
  }
}

function requireText(raw: string, label: string): string {
  const value = raw.trim()
  if (!value) throw new Error(`${label}必填`)
  return value
}

function errorOf(caught: unknown): string {
  return caught instanceof Error ? caught.message : '表单填写有误'
}

// ---------------------------------------------------------------- 列表

async function loadApplications(): Promise<void> {
  appLoading.value = true
  appForbidden.value = ''
  appError.value = ''
  try {
    const data = await fetchInvoiceApplications({
      status: filters.status || undefined,
      order_no: filters.orderNo.trim() || undefined,
      page: appPage.value,
      page_size: PAGE_SIZE,
    })
    applications.value = data.items
    appTotal.value = data.page.total
  } catch (caught) {
    const failure = describeInvoiceError(caught)
    applications.value = []
    appTotal.value = 0
    if (failure.kind === 'forbidden') {
      appForbidden.value = failure.message
    } else if (caught instanceof ApiError) {
      appError.value = `${failure.message}（request_id：${caught.requestId}）`
    } else {
      appError.value = failure.message
    }
  } finally {
    appLoading.value = false
  }
}

async function loadInvoices(): Promise<void> {
  invLoading.value = true
  invForbidden.value = ''
  invError.value = ''
  try {
    const data = await fetchAdminInvoices({
      status: filters.status || undefined,
      order_no: filters.orderNo.trim() || undefined,
      page: invPage.value,
      page_size: PAGE_SIZE,
    })
    invoices.value = data.items
    invTotal.value = data.page.total
  } catch (caught) {
    const failure = describeInvoiceError(caught)
    invoices.value = []
    invTotal.value = 0
    if (failure.kind === 'forbidden') {
      invForbidden.value = failure.message
    } else if (caught instanceof ApiError) {
      invError.value = `${failure.message}（request_id：${caught.requestId}）`
    } else {
      invError.value = failure.message
    }
  } finally {
    invLoading.value = false
  }
}

async function search(): Promise<void> {
  appPage.value = 1
  invPage.value = 1
  await Promise.all([loadApplications(), loadInvoices()])
}

async function resetFilters(): Promise<void> {
  filters.status = ''
  filters.orderNo = ''
  await search()
}

async function changeAppPage(next: number): Promise<void> {
  appPage.value = next
  await loadApplications()
}

async function changeInvPage(next: number): Promise<void> {
  invPage.value = next
  await loadInvoices()
}

// ---------------------------------------------------------------- 开票申请

async function accept(row: InvoiceApplication): Promise<void> {
  try {
    await reviewInvoiceApplication(
      row.application_no,
      'accept',
      null,
      newIdempotencyKey('inv-review'),
    )
    ElMessage.success('已受理')
    await loadApplications()
  } catch (caught) {
    const failure = describeInvoiceError(caught)
    ElMessage.warning(failure.message)
    if (failure.refresh) await loadApplications()
  }
}

function openReject(row: InvoiceApplication): void {
  rejectTarget.value = row
  rejectReason.value = ''
  rejectVisible.value = true
}

async function submitReject(): Promise<void> {
  const target = rejectTarget.value
  if (!target) return
  let reason: string
  try {
    reason = requireText(rejectReason.value, '退回理由')
  } catch (caught) {
    ElMessage.warning(errorOf(caught))
    return
  }
  try {
    await reviewInvoiceApplication(
      target.application_no,
      'reject',
      reason,
      newIdempotencyKey('inv-review'),
    )
    ElMessage.success('已退回')
    rejectVisible.value = false
    await loadApplications()
  } catch (caught) {
    const failure = describeInvoiceError(caught)
    ElMessage.warning(failure.message)
    if (failure.refresh) {
      rejectVisible.value = false
      await loadApplications()
    }
  }
}

async function openApplicationDetail(row: InvoiceApplication): Promise<void> {
  appDetailVisible.value = true
  appDetailLoading.value = true
  appDetail.value = null
  try {
    appDetail.value = await fetchInvoiceApplicationDetail(row.application_no)
  } catch (caught) {
    ElMessage.warning(describeInvoiceError(caught).message)
    appDetailVisible.value = false
  } finally {
    appDetailLoading.value = false
  }
}

function openIssue(row: InvoiceApplication): void {
  issueTarget.value = row
  issueForm.invoiceNo = ''
  issueForm.invoiceType = 'normal'
  issueForm.amountYuan = (row.amount_requested_cent / 100).toFixed(2)
  issueForm.issuedDate = new Date().toISOString().slice(0, 10)
  issueForm.fileId = ''
  issueVisible.value = true
}

async function submitIssue(): Promise<void> {
  const target = issueTarget.value
  if (!target) return
  let body: {
    invoice_no: string
    invoice_type: string
    amount_cent: number
    issued_date: string
    file_id: number | null
  }
  try {
    const fileId = positiveId(issueForm.fileId.trim())
    if (fileId === null) throw new Error('必须上传或填写发票附件 id')
    body = {
      invoice_no: requireText(issueForm.invoiceNo, '发票号'),
      invoice_type: issueForm.invoiceType === 'special' ? 'special' : 'normal',
      amount_cent: requireYuan(issueForm.amountYuan, '金额'),
      issued_date: requireText(issueForm.issuedDate, '开票日期'),
      file_id: fileId,
    }
  } catch (caught) {
    ElMessage.warning(errorOf(caught))
    return
  }
  try {
    await issueInvoice(target.application_no, body, newIdempotencyKey('inv-issue'))
    ElMessage.success('已登记开票')
    issueVisible.value = false
    await Promise.all([loadApplications(), loadInvoices()])
  } catch (caught) {
    const failure = describeInvoiceError(caught)
    ElMessage.warning(failure.message)
    if (failure.refresh) {
      issueVisible.value = false
      await Promise.all([loadApplications(), loadInvoices()])
    }
  }
}

// ---------------------------------------------------------------- 发票

async function openInvoiceDetail(row: Invoice): Promise<void> {
  invDetailVisible.value = true
  invDetailLoading.value = true
  invDetail.value = null
  try {
    invDetail.value = await fetchInvoiceDetail(row.invoice_no)
  } catch (caught) {
    ElMessage.warning(describeInvoiceError(caught).message)
    invDetailVisible.value = false
  } finally {
    invDetailLoading.value = false
  }
}

function openRedFlush(row: Invoice): void {
  redTarget.value = row
  redForm.redInvoiceNo = ''
  redForm.amountYuan = (redFlushableCent(row) / 100).toFixed(2)
  redForm.reason = ''
  redForm.fileId = ''
  redVisible.value = true
}

async function submitRedFlush(): Promise<void> {
  const target = redTarget.value
  if (!target) return
  let body: {
    red_invoice_no: string
    amount_cent: number
    reason: string
    file_id: number | null
  }
  try {
    const fileId = positiveId(redForm.fileId.trim())
    if (fileId === null) throw new Error('必须上传或填写红字票附件 id')
    body = {
      red_invoice_no: requireText(redForm.redInvoiceNo, '红字票号'),
      amount_cent: requireYuan(redForm.amountYuan, '金额'),
      reason: requireText(redForm.reason, '红冲原因'),
      file_id: fileId,
    }
  } catch (caught) {
    ElMessage.warning(errorOf(caught))
    return
  }
  try {
    await redFlushInvoice(target.invoice_no, body, newIdempotencyKey('inv-red'))
    ElMessage.success('已登记红冲')
    redVisible.value = false
    await loadInvoices()
  } catch (caught) {
    const failure = describeInvoiceError(caught)
    ElMessage.warning(failure.message)
    if (failure.refresh) {
      redVisible.value = false
      await loadInvoices()
    }
  }
}

onMounted(search)
</script>

<template>
  <div class="m4-page">
    <PageHeader
      title="发票管理"
      description="开票申请受理、退回、登记开票与发票红冲；附件走统一上传下载"
    />

    <el-card shadow="never" class="list-card">
      <div class="card-toolbar">
        <el-form :model="filters" inline>
          <el-form-item label="订单号">
            <el-input v-model="filters.orderNo" clearable placeholder="订单号" style="width: 180px" />
          </el-form-item>
          <el-form-item label="状态">
            <el-input v-model="filters.status" clearable placeholder="如 submitted" style="width: 160px" />
          </el-form-item>
          <el-form-item>
            <el-button type="primary" @click="search">查询</el-button>
            <el-button @click="resetFilters">清空筛选</el-button>
          </el-form-item>
        </el-form>
      </div>

      <div class="blockhead">
        <span class="blockhead__title">{{ activeTab === 'applications' ? '开票申请' : '发票列表' }}</span>
        <span class="blockhead__hint">
          {{ activeTab === 'applications' ? '受理 / 退回 / 登记开票' : '净额 = 原票金额 − 已红冲' }}
        </span>
      </div>

      <template v-if="activeTab === 'applications'">
          <TableSkeleton v-if="appLoading && applications.length === 0" :rows="8" :columns="applicationSkeletonColumns" />
          <el-alert v-else-if="appForbidden" type="error" :closable="false" show-icon :title="appForbidden" />
          <el-alert v-else-if="appError" type="error" :closable="false" show-icon :title="appError" />
          <el-empty v-else-if="applications.length === 0">
            <template #description>
              <p>{{ hasActiveFilters ? applicationEmptyText() : '还没有开票申请' }}</p>
              <p class="el-empty__desc">
                {{
                  hasActiveFilters
                    ? '试试调整申请状态或订单号后再查询'
                    : '客户提交开票申请后会显示在这里'
                }}
              </p>
            </template>
            <el-button v-if="hasActiveFilters" type="primary" @click="resetFilters">清空筛选</el-button>
            <el-button v-else type="primary" :loading="appLoading" @click="loadApplications">刷新</el-button>
          </el-empty>
          <template v-else>
            <el-table :data="applications" v-loading="appLoading" row-key="application_no" data-test="applications-table">
              <el-table-column prop="application_no" label="申请号" width="170" />
              <el-table-column prop="order_no" label="订单号" width="170" />
              <el-table-column prop="title_name" label="抬头" min-width="160" show-overflow-tooltip />
              <el-table-column label="申请金额" width="110" align="right">
                <template #default="{ row }">{{ money(row.amount_requested_cent) }}</template>
              </el-table-column>
              <el-table-column label="可开票额度" width="120" align="right">
                <template #default="{ row }">{{ money(row.available_cent) }}</template>
              </el-table-column>
              <el-table-column label="状态" width="100">
                <template #default="{ row }">
                  <el-tag size="small" disable-transitions>{{ applicationStatusLabel(row.status) }}</el-tag>
                </template>
              </el-table-column>
              <el-table-column label="操作" width="260" fixed="right">
                <template #default="{ row }">
                  <el-button link type="primary" size="small" data-test="open-application" @click="openApplicationDetail(row)">
                    详情
                  </el-button>
                  <el-button
                    v-if="canReviewApplication(row, canManage())"
                    link
                    type="success"
                    size="small"
                    data-test="accept-application"
                    @click="accept(row)"
                  >
                    受理
                  </el-button>
                  <el-button
                    v-if="canReviewApplication(row, canManage())"
                    link
                    type="danger"
                    size="small"
                    data-test="reject-application"
                    @click="openReject(row)"
                  >
                    退回
                  </el-button>
                  <el-button
                    v-if="canIssueApplication(row, canManage())"
                    link
                    type="primary"
                    size="small"
                    data-test="issue-application"
                    @click="openIssue(row)"
                  >
                    登记开票
                  </el-button>
                </template>
              </el-table-column>
            </el-table>
            <div class="list-pager">
              <el-pagination
                :current-page="appPage"
                :page-size="PAGE_SIZE"
                :total="appTotal"
                layout="total, prev, pager, next"
                @current-change="changeAppPage"
              />
            </div>
          </template>
      </template>

      <template v-else>
          <TableSkeleton v-if="invLoading && invoices.length === 0" :rows="8" :columns="invoiceSkeletonColumns" />
          <el-alert v-else-if="invForbidden" type="error" :closable="false" show-icon :title="invForbidden" />
          <el-alert v-else-if="invError" type="error" :closable="false" show-icon :title="invError" />
          <el-empty v-else-if="invoices.length === 0">
            <template #description>
              <p>{{ hasActiveFilters ? invoiceEmptyText() : '还没有发票' }}</p>
              <p class="el-empty__desc">
                {{
                  hasActiveFilters
                    ? '试试调整发票状态或订单号后再查询'
                    : '登记开票后会显示在这里'
                }}
              </p>
            </template>
            <el-button v-if="hasActiveFilters" type="primary" @click="resetFilters">清空筛选</el-button>
            <el-button v-else type="primary" :loading="invLoading" @click="loadInvoices">刷新</el-button>
          </el-empty>
          <template v-else>
            <el-table :data="invoices" v-loading="invLoading" row-key="invoice_no" data-test="invoices-table">
              <el-table-column prop="invoice_no" label="发票号" width="170" />
              <el-table-column prop="order_no" label="订单号" width="170" />
              <el-table-column label="类型" width="90">
                <template #default="{ row }">{{ invoiceTypeLabel(row.invoice_type) }}</template>
              </el-table-column>
              <el-table-column label="原票金额" width="110" align="right">
                <template #default="{ row }">{{ money(row.amount_cent) }}</template>
              </el-table-column>
              <el-table-column label="已红冲" width="110" align="right">
                <template #default="{ row }">{{ money(row.red_flushed_cent) }}</template>
              </el-table-column>
              <el-table-column label="净额" width="110" align="right">
                <template #default="{ row }">
                  <strong>{{ money(invoiceNetCent(row)) }}</strong>
                </template>
              </el-table-column>
              <el-table-column label="状态" width="110">
                <template #default="{ row }">
                  <el-tag size="small" disable-transitions>{{ invoiceStatusLabel(row.status) }}</el-tag>
                </template>
              </el-table-column>
              <el-table-column prop="issued_date" label="开票日期" width="120" />
              <el-table-column label="操作" width="160" fixed="right">
                <template #default="{ row }">
                  <el-button link type="primary" size="small" data-test="open-invoice" @click="openInvoiceDetail(row)">
                    详情
                  </el-button>
                  <el-button
                    v-if="canRedFlush(row, canManage())"
                    link
                    type="danger"
                    size="small"
                    data-test="red-flush"
                    @click="openRedFlush(row)"
                  >
                    红冲
                  </el-button>
                </template>
              </el-table-column>
            </el-table>
            <div class="list-pager">
              <el-pagination
                :current-page="invPage"
                :page-size="PAGE_SIZE"
                :total="invTotal"
                layout="total, prev, pager, next"
                @current-change="changeInvPage"
              />
            </div>
          </template>
      </template>
    </el-card>

    <!-- 开票申请详情 -->
    <el-drawer v-model="appDetailVisible" title="开票申请详情" size="600px">
      <TableSkeleton v-if="appDetailLoading" :rows="12" :columns="detailSkeletonColumns" />
      <el-descriptions v-else-if="appDetail" :column="2" border size="small" data-test="application-detail">
        <el-descriptions-item label="申请号">{{ appDetail.application_no }}</el-descriptions-item>
        <el-descriptions-item label="订单号">{{ appDetail.order_no }}</el-descriptions-item>
        <el-descriptions-item label="抬头">{{ appDetail.title_name }}</el-descriptions-item>
        <el-descriptions-item label="税号">{{ appDetail.tax_no ?? '—' }}</el-descriptions-item>
        <el-descriptions-item label="申请金额">{{ money(appDetail.amount_requested_cent) }}</el-descriptions-item>
        <el-descriptions-item label="可开票额度">{{ money(appDetail.available_cent) }}</el-descriptions-item>
        <el-descriptions-item label="状态">{{ applicationStatusLabel(appDetail.status) }}</el-descriptions-item>
        <el-descriptions-item label="退回理由">{{ appDetail.reject_reason ?? '—' }}</el-descriptions-item>
      </el-descriptions>
    </el-drawer>

    <!-- 发票详情 -->
    <el-drawer v-model="invDetailVisible" title="发票详情" size="700px">
      <TableSkeleton v-if="invDetailLoading" :rows="12" :columns="detailSkeletonColumns" />
      <template v-else-if="invDetail">
        <el-descriptions :column="2" border size="small" data-test="invoice-detail">
          <el-descriptions-item label="发票号">{{ invDetail.invoice_no }}</el-descriptions-item>
          <el-descriptions-item label="申请号">{{ invDetail.application_no }}</el-descriptions-item>
          <el-descriptions-item label="订单号">{{ invDetail.order_no }}</el-descriptions-item>
          <el-descriptions-item label="类型">{{ invoiceTypeLabel(invDetail.invoice_type) }}</el-descriptions-item>
          <el-descriptions-item label="原票金额">{{ money(invDetail.amount_cent) }}</el-descriptions-item>
          <el-descriptions-item label="已红冲">{{ money(invDetail.red_flushed_cent) }}</el-descriptions-item>
          <el-descriptions-item label="净额">{{ money(invoiceNetCent(invDetail)) }}</el-descriptions-item>
          <el-descriptions-item label="状态">{{ invoiceStatusLabel(invDetail.status) }}</el-descriptions-item>
          <el-descriptions-item label="开票日期">{{ invDetail.issued_date }}</el-descriptions-item>
          <el-descriptions-item label="附件 id">{{ invDetail.file_id ?? '—' }}</el-descriptions-item>
        </el-descriptions>

        <div class="detail-title">红冲记录</div>
        <el-table :data="invDetail.red_flushes" size="small" data-test="red-flushes">
          <el-table-column prop="red_invoice_no" label="红字票号" min-width="150" />
          <el-table-column label="金额" width="110" align="right">
            <template #default="{ row }">{{ money(row.amount_cent) }}</template>
          </el-table-column>
          <el-table-column prop="reason" label="原因" min-width="140" show-overflow-tooltip />
          <el-table-column label="附件 id" width="90">
            <template #default="{ row }">{{ row.file_id ?? '—' }}</template>
          </el-table-column>
        </el-table>
      </template>
    </el-drawer>

    <!-- 退回开票申请 -->
    <el-dialog v-model="rejectVisible" title="退回开票申请" width="460px">
      <el-form label-width="90px">
        <el-form-item label="退回理由">
          <el-input v-model="rejectReason" type="textarea" :rows="2" data-test="reject-reason" />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="rejectVisible = false">取消</el-button>
        <el-button type="danger" data-test="submit-reject" @click="submitReject">确认退回</el-button>
      </template>
    </el-dialog>

    <!-- 登记开票 -->
    <el-dialog v-model="issueVisible" title="登记开票" width="560px">
      <el-form :model="issueForm" label-width="110px">
        <el-form-item label="发票号">
          <el-input v-model="issueForm.invoiceNo" placeholder="线下开票号码" data-test="issue-invoice-no" />
        </el-form-item>
        <el-form-item label="发票类型">
          <el-radio-group v-model="issueForm.invoiceType">
            <el-radio-button value="normal">普票</el-radio-button>
            <el-radio-button value="special">专票</el-radio-button>
          </el-radio-group>
        </el-form-item>
        <el-form-item label="金额（元）">
          <el-input v-model="issueForm.amountYuan" placeholder="如 480.00" data-test="issue-amount" />
        </el-form-item>
        <el-form-item label="开票日期">
          <el-input v-model="issueForm.issuedDate" placeholder="YYYY-MM-DD" data-test="issue-date" />
        </el-form-item>
        <el-form-item label="发票附件">
          <AttachmentField v-model="issueForm.fileId" />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="issueVisible = false">取消</el-button>
        <el-button type="primary" data-test="submit-issue" @click="submitIssue">提交</el-button>
      </template>
    </el-dialog>

    <!-- 登记红冲 -->
    <el-dialog v-model="redVisible" title="登记红冲" width="560px">
      <el-form :model="redForm" label-width="110px">
        <el-form-item label="红字票号">
          <el-input v-model="redForm.redInvoiceNo" data-test="red-invoice-no" />
        </el-form-item>
        <el-form-item label="金额（元）">
          <el-input v-model="redForm.amountYuan" data-test="red-amount" />
        </el-form-item>
        <el-form-item label="原因">
          <el-input v-model="redForm.reason" type="textarea" :rows="2" data-test="red-reason" />
        </el-form-item>
        <el-form-item label="红字票附件">
          <AttachmentField v-model="redForm.fileId" />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="redVisible = false">取消</el-button>
        <el-button type="danger" data-test="submit-red-flush" @click="submitRedFlush">提交红冲</el-button>
      </template>
    </el-dialog>
  </div>
</template>

<style scoped>
.m4-page {
  display: flex;
  flex-direction: column;
  gap: var(--layout-section-gap);
}

.detail-title {
  margin: 16px 0 8px;
  color: var(--color-text-primary);
  font-size: var(--font-heading-size);
  font-weight: var(--font-heading-weight);
  line-height: var(--font-heading-line-height);
}
</style>
