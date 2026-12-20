<script setup lang="ts">
import { onMounted, reactive, ref } from 'vue'
import { ElMessage, ElMessageBox } from 'element-plus'

import { ApiError, newIdempotencyKey } from '@/api/http'
import {
  fetchAdminInvoices,
  fetchInvoiceApplications,
  issueInvoice,
  redFlushInvoice,
  reviewInvoiceApplication,
} from '@/api/m4'
import type { Invoice, InvoiceApplication } from '@/api/m4'
import { hasPermission } from '@/stores/session'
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
  redFlushableCent,
} from './invoice'

const PAGE_SIZE = 20
const activeTab = ref<'applications' | 'invoices'>('applications')
const filters = reactive({ status: '', orderNo: '' })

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

function yuanToFen(text: string): number {
  const trimmed = text.trim()
  if (!/^\d+(\.\d{0,2})?$/.test(trimmed)) {
    throw new Error('金额格式须为 元.角分（最多两位小数）')
  }
  const [yuan, fraction = ''] = trimmed.split('.')
  return Number(yuan) * 100 + Number(fraction.padEnd(2, '0') || '0')
}

function positiveId(raw: string): number | null {
  const value = Number(raw)
  return Number.isInteger(value) && value > 0 ? value : null
}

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

async function review(row: InvoiceApplication, decision: 'accept' | 'reject'): Promise<void> {
  let rejectReason: string | null = null
  if (decision === 'reject') {
    try {
      const { value } = await ElMessageBox.prompt('请输入退回理由', '退回开票申请', {
        inputPattern: /\S+/,
        inputErrorMessage: '退回必须填写理由',
      })
      rejectReason = value.trim()
    } catch {
      return
    }
  }
  try {
    await reviewInvoiceApplication(
      row.application_no,
      decision,
      rejectReason,
      newIdempotencyKey('inv-review'),
    )
    ElMessage.success(decision === 'accept' ? '已受理' : '已退回')
    await loadApplications()
  } catch (caught) {
    const failure = describeInvoiceError(caught)
    ElMessage.warning(failure.message)
    if (failure.refresh) await loadApplications()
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
  const fileId = positiveId(issueForm.fileId)
  if (!issueForm.invoiceNo.trim() || !issueForm.issuedDate || fileId === null) {
    ElMessage.warning('发票号、开票日期与附件 id 必填')
    return
  }
  let amountCent: number
  try {
    amountCent = yuanToFen(issueForm.amountYuan)
  } catch (error) {
    ElMessage.warning((error as Error).message)
    return
  }
  try {
    await issueInvoice(
      target.application_no,
      {
        invoice_no: issueForm.invoiceNo.trim(),
        invoice_type: issueForm.invoiceType,
        amount_cent: amountCent,
        issued_date: issueForm.issuedDate,
        file_id: fileId,
      },
      newIdempotencyKey('inv-issue'),
    )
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
  const fileId = positiveId(redForm.fileId)
  if (!redForm.redInvoiceNo.trim() || !redForm.reason.trim() || fileId === null) {
    ElMessage.warning('红字票号、原因与附件 id 必填')
    return
  }
  let amountCent: number
  try {
    amountCent = yuanToFen(redForm.amountYuan)
  } catch (error) {
    ElMessage.warning((error as Error).message)
    return
  }
  try {
    await redFlushInvoice(
      target.invoice_no,
      {
        red_invoice_no: redForm.redInvoiceNo.trim(),
        amount_cent: amountCent,
        reason: redForm.reason.trim(),
        file_id: fileId,
      },
      newIdempotencyKey('inv-red'),
    )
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
    <el-card shadow="never">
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
    </el-card>

    <el-card shadow="never">
      <el-tabs v-model="activeTab">
        <el-tab-pane label="开票申请" name="applications">
          <el-skeleton v-if="appLoading" :rows="6" animated />
          <el-alert v-else-if="appForbidden" type="error" :closable="false" show-icon :title="appForbidden" />
          <el-alert v-else-if="appError" type="error" :closable="false" show-icon :title="appError" />
          <el-empty v-else-if="applications.length === 0" :description="applicationEmptyText()" />
          <template v-else>
            <el-table :data="applications" border stripe row-key="application_no">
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
              <el-table-column label="操作" width="190" fixed="right">
                <template #default="{ row }">
                  <el-button
                    v-if="canReviewApplication(row, canManage())"
                    link
                    type="success"
                    size="small"
                    @click="review(row, 'accept')"
                  >
                    受理
                  </el-button>
                  <el-button
                    v-if="canReviewApplication(row, canManage())"
                    link
                    type="danger"
                    size="small"
                    @click="review(row, 'reject')"
                  >
                    退回
                  </el-button>
                  <el-button
                    v-if="canIssueApplication(row, canManage())"
                    link
                    type="primary"
                    size="small"
                    @click="openIssue(row)"
                  >
                    登记开票
                  </el-button>
                </template>
              </el-table-column>
            </el-table>
            <div class="pager">
              <el-pagination
                :current-page="appPage"
                :page-size="PAGE_SIZE"
                :total="appTotal"
                layout="total, prev, pager, next"
                @current-change="(next: number) => { appPage = next; loadApplications() }"
              />
            </div>
          </template>
        </el-tab-pane>

        <el-tab-pane label="发票" name="invoices">
          <el-skeleton v-if="invLoading" :rows="6" animated />
          <el-alert v-else-if="invForbidden" type="error" :closable="false" show-icon :title="invForbidden" />
          <el-alert v-else-if="invError" type="error" :closable="false" show-icon :title="invError" />
          <el-empty v-else-if="invoices.length === 0" :description="invoiceEmptyText()" />
          <template v-else>
            <el-table :data="invoices" border stripe row-key="invoice_no">
              <el-table-column prop="invoice_no" label="发票号" width="170" />
              <el-table-column prop="order_no" label="订单号" width="170" />
              <el-table-column label="类型" width="90">
                <template #default="{ row }">{{ row.invoice_type === 'special' ? '专票' : '普票' }}</template>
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
              <el-table-column label="操作" width="120" fixed="right">
                <template #default="{ row }">
                  <el-button
                    v-if="canRedFlush(row, canManage())"
                    link
                    type="danger"
                    size="small"
                    @click="openRedFlush(row)"
                  >
                    红冲
                  </el-button>
                  <span v-else>—</span>
                </template>
              </el-table-column>
            </el-table>
            <div class="pager">
              <el-pagination
                :current-page="invPage"
                :page-size="PAGE_SIZE"
                :total="invTotal"
                layout="total, prev, pager, next"
                @current-change="(next: number) => { invPage = next; loadInvoices() }"
              />
            </div>
          </template>
        </el-tab-pane>
      </el-tabs>
    </el-card>

    <el-dialog v-model="issueVisible" title="登记开票" width="520px">
      <el-form :model="issueForm" label-width="110px">
        <el-form-item label="发票号">
          <el-input v-model="issueForm.invoiceNo" placeholder="线下开票号码" />
        </el-form-item>
        <el-form-item label="发票类型">
          <el-select v-model="issueForm.invoiceType">
            <el-option label="普票" value="normal" />
            <el-option label="专票" value="special" />
          </el-select>
        </el-form-item>
        <el-form-item label="金额（元）">
          <el-input v-model="issueForm.amountYuan" placeholder="如 480.00" />
        </el-form-item>
        <el-form-item label="开票日期">
          <el-input v-model="issueForm.issuedDate" placeholder="YYYY-MM-DD" />
        </el-form-item>
        <el-form-item label="附件 id">
          <el-input v-model="issueForm.fileId" placeholder="已上传发票附件的 id" />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="issueVisible = false">取消</el-button>
        <el-button type="primary" @click="submitIssue">提交</el-button>
      </template>
    </el-dialog>

    <el-dialog v-model="redVisible" title="登记红冲" width="520px">
      <el-form :model="redForm" label-width="110px">
        <el-form-item label="红字票号">
          <el-input v-model="redForm.redInvoiceNo" />
        </el-form-item>
        <el-form-item label="金额（元）">
          <el-input v-model="redForm.amountYuan" />
        </el-form-item>
        <el-form-item label="原因">
          <el-input v-model="redForm.reason" type="textarea" :rows="2" />
        </el-form-item>
        <el-form-item label="附件 id">
          <el-input v-model="redForm.fileId" placeholder="已上传红字票附件的 id" />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="redVisible = false">取消</el-button>
        <el-button type="danger" @click="submitRedFlush">提交红冲</el-button>
      </template>
    </el-dialog>
  </div>
</template>

<style scoped>
.m4-page {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.pager {
  display: flex;
  justify-content: flex-end;
  margin-top: 12px;
}
</style>
