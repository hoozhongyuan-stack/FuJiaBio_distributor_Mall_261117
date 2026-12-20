<script setup lang="ts">
import { onMounted, reactive, ref } from 'vue'
import { ElMessage } from 'element-plus'

import { ApiError, newIdempotencyKey } from '@/api/http'
import {
  confirmOfflineRefund,
  fetchAdminAfterSales,
  fetchAdminRefunds,
  fetchAfterSaleDetail,
  queryRefund,
  reviewAfterSale,
} from '@/api/m4'
import type { AfterSale, Refund } from '@/api/m4'
import { hasPermission, useSession } from '@/stores/session'
import { money } from '@/views/m4/common'
import {
  afterSaleEmptyText,
  afterSaleKindLabel,
  afterSaleStatusLabel,
  afterSaleTotalRefundCent,
  canReviewAfterSale,
  describeAfterSaleError,
  describeRefundError,
  refundActionEnabled,
  refundEmptyText,
  refundStatusLabel,
} from './afterSales'

const PAGE_SIZE = 20
const { state } = useSession()

const activeTab = ref<'after-sales' | 'refunds'>('after-sales')
const filters = reactive({ status: '', orderNo: '' })
const page = ref(1)
const total = ref(0)
const items = ref<AfterSale[]>([])
const loading = ref(false)
const forbiddenText = ref('')
const errorText = ref('')

const refunds = ref<Refund[]>([])
const refundPage = ref(1)
const refundTotal = ref(0)
const refundLoading = ref(false)
const refundForbidden = ref('')
const refundError = ref('')

const detailVisible = ref(false)
const detailLoading = ref(false)
const detail = ref<AfterSale | null>(null)
const reviewReason = ref('')

const canManage = () => hasPermission('after_sale.manage')
const canExecuteRefund = () => hasPermission('refund.execute')
const costVisible = () =>
  state.me?.can_view_cost === true && hasPermission('cost.view')

function formatTime(value: string | null): string {
  if (!value) return '—'
  return new Date(value).toLocaleString('zh-CN', { hour12: false })
}

async function load(): Promise<void> {
  loading.value = true
  forbiddenText.value = ''
  errorText.value = ''
  try {
    const data = await fetchAdminAfterSales({
      status: filters.status || undefined,
      order_no: filters.orderNo.trim() || undefined,
      page: page.value,
      page_size: PAGE_SIZE,
    })
    items.value = data.items
    total.value = data.page.total
  } catch (caught) {
    const failure = describeAfterSaleError(caught)
    items.value = []
    total.value = 0
    if (failure.kind === 'forbidden') {
      forbiddenText.value = failure.message
    } else if (caught instanceof ApiError) {
      errorText.value = `${failure.message}（request_id：${caught.requestId}）`
    } else {
      errorText.value = failure.message
    }
  } finally {
    loading.value = false
  }
}

async function loadRefunds(): Promise<void> {
  refundLoading.value = true
  refundForbidden.value = ''
  refundError.value = ''
  try {
    const data = await fetchAdminRefunds({
      status: filters.status || undefined,
      order_no: filters.orderNo.trim() || undefined,
      page: refundPage.value,
      page_size: PAGE_SIZE,
    })
    refunds.value = data.items
    refundTotal.value = data.page.total
  } catch (caught) {
    const failure = describeRefundError(caught)
    refunds.value = []
    refundTotal.value = 0
    if (failure.kind === 'forbidden') {
      refundForbidden.value = failure.message
    } else if (caught instanceof ApiError) {
      refundError.value = `${failure.message}（request_id：${caught.requestId}）`
    } else {
      refundError.value = failure.message
    }
  } finally {
    refundLoading.value = false
  }
}

async function search(): Promise<void> {
  page.value = 1
  refundPage.value = 1
  await Promise.all([load(), loadRefunds()])
}

async function resetFilters(): Promise<void> {
  filters.status = ''
  filters.orderNo = ''
  await search()
}

async function changePage(next: number): Promise<void> {
  page.value = next
  await load()
}

async function changeRefundPage(next: number): Promise<void> {
  refundPage.value = next
  await loadRefunds()
}

async function openDetail(row: AfterSale): Promise<void> {
  detailVisible.value = true
  detailLoading.value = true
  detail.value = null
  try {
    detail.value = await fetchAfterSaleDetail(row.after_sale_no)
  } catch (caught) {
    const failure = describeAfterSaleError(caught)
    ElMessage.error(failure.message)
    detailVisible.value = false
  } finally {
    detailLoading.value = false
  }
}

async function review(row: AfterSale, decision: 'approve' | 'reject'): Promise<void> {
  if (decision === 'reject' && !reviewReason.value.trim()) {
    ElMessage.warning('驳回必须填写理由')
    return
  }
  try {
    await reviewAfterSale(
      row.after_sale_no,
      decision,
      decision === 'reject' ? reviewReason.value.trim() : null,
      newIdempotencyKey('as-review'),
    )
    ElMessage.success(decision === 'approve' ? '已审核通过' : '已驳回')
    reviewReason.value = ''
    detailVisible.value = false
    await load()
  } catch (caught) {
    const failure = describeAfterSaleError(caught)
    ElMessage.warning(failure.message)
    if (failure.refresh) {
      await load()
      detailVisible.value = false
    }
  }
}

async function runRefundAction(
  row: Refund,
  action: 'query_refund' | 'confirm_refund',
): Promise<void> {
  try {
    if (action === 'query_refund') {
      await queryRefund(row.refund_no, newIdempotencyKey('refund-query'))
      ElMessage.success('查单已收敛')
    } else {
      await confirmOfflineRefund(row.refund_no, newIdempotencyKey('refund-confirm'))
      ElMessage.success('线下退款已确认')
    }
    await loadRefunds()
  } catch (caught) {
    const failure = describeRefundError(caught)
    ElMessage.warning(failure.message)
    if (failure.refresh) await loadRefunds()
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
          <el-input v-model="filters.status" clearable placeholder="如 pending_review" style="width: 170px" />
        </el-form-item>
        <el-form-item>
          <el-button type="primary" :loading="loading" @click="search">查询</el-button>
          <el-button @click="resetFilters">清空筛选</el-button>
        </el-form-item>
      </el-form>
    </el-card>

    <el-card shadow="never">
      <el-tabs v-model="activeTab">
        <el-tab-pane label="售后单" name="after-sales">
          <el-skeleton v-if="loading" :rows="6" animated />
          <el-alert v-else-if="forbiddenText" type="error" :closable="false" show-icon :title="forbiddenText" />
          <el-alert v-else-if="errorText" type="error" :closable="false" show-icon :title="errorText" />
          <el-empty v-else-if="items.length === 0" :description="afterSaleEmptyText()" />
          <template v-else>
            <el-table :data="items" border stripe row-key="after_sale_no">
              <el-table-column prop="after_sale_no" label="售后单号" width="170" />
              <el-table-column prop="order_no" label="订单号" width="170" />
              <el-table-column label="客户" min-width="140" show-overflow-tooltip>
                <template #default="{ row }">{{ row.company_name ?? '—' }}</template>
              </el-table-column>
              <el-table-column label="类型" width="100">
                <template #default="{ row }">{{ afterSaleKindLabel(row.kind) }}</template>
              </el-table-column>
              <el-table-column label="状态" width="110">
                <template #default="{ row }">
                  <el-tag size="small" disable-transitions>{{ afterSaleStatusLabel(row.status) }}</el-tag>
                </template>
              </el-table-column>
              <el-table-column label="退款额" width="110" align="right">
                <template #default="{ row }">{{ money(afterSaleTotalRefundCent(row)) }}</template>
              </el-table-column>
              <el-table-column label="实收不符" width="90">
                <template #default="{ row }">{{ row.received_mismatch ? '是' : '否' }}</template>
              </el-table-column>
              <el-table-column label="创建时间" width="170">
                <template #default="{ row }">{{ formatTime(row.created_at) }}</template>
              </el-table-column>
              <el-table-column label="操作" width="180" fixed="right">
                <template #default="{ row }">
                  <el-button link type="primary" size="small" @click="openDetail(row)">详情</el-button>
                  <el-button
                    v-if="canReviewAfterSale(row, canManage())"
                    link
                    type="success"
                    size="small"
                    @click="review(row, 'approve')"
                  >
                    通过
                  </el-button>
                  <el-button
                    v-if="canReviewAfterSale(row, canManage())"
                    link
                    type="danger"
                    size="small"
                    @click="review(row, 'reject')"
                  >
                    驳回
                  </el-button>
                </template>
              </el-table-column>
            </el-table>
            <div class="pager">
              <el-pagination
                :current-page="page"
                :page-size="PAGE_SIZE"
                :total="total"
                layout="total, prev, pager, next"
                @current-change="changePage"
              />
            </div>
          </template>
        </el-tab-pane>

        <el-tab-pane label="退款单" name="refunds">
          <el-skeleton v-if="refundLoading" :rows="6" animated />
          <el-alert v-else-if="refundForbidden" type="error" :closable="false" show-icon :title="refundForbidden" />
          <el-alert v-else-if="refundError" type="error" :closable="false" show-icon :title="refundError" />
          <el-empty v-else-if="refunds.length === 0" :description="refundEmptyText()" />
          <template v-else>
            <el-table :data="refunds" border stripe row-key="refund_no">
              <el-table-column prop="refund_no" label="退款单号" width="170" />
              <el-table-column prop="order_no" label="订单号" width="170" />
              <el-table-column label="渠道" width="90">
                <template #default="{ row }">{{ row.channel }}</template>
              </el-table-column>
              <el-table-column label="金额" width="110" align="right">
                <template #default="{ row }">{{ money(row.amount_cent) }}</template>
              </el-table-column>
              <el-table-column label="状态" width="120">
                <template #default="{ row }">
                  <el-tag size="small" disable-transitions>{{ refundStatusLabel(row.status) }}</el-tag>
                </template>
              </el-table-column>
              <el-table-column label="尝试次数" width="90" align="right">
                <template #default="{ row }">{{ row.attempt_no }}</template>
              </el-table-column>
              <el-table-column label="失败原因" min-width="140" show-overflow-tooltip>
                <template #default="{ row }">{{ row.fail_reason ?? '—' }}</template>
              </el-table-column>
              <el-table-column label="操作" width="160" fixed="right">
                <template #default="{ row }">
                  <el-button
                    v-if="refundActionEnabled(row, 'query_refund', canExecuteRefund())"
                    link
                    type="primary"
                    size="small"
                    @click="runRefundAction(row, 'query_refund')"
                  >
                    查单收敛
                  </el-button>
                  <el-button
                    v-if="refundActionEnabled(row, 'confirm_refund', canExecuteRefund())"
                    link
                    type="success"
                    size="small"
                    @click="runRefundAction(row, 'confirm_refund')"
                  >
                    线下确认
                  </el-button>
                  <span
                    v-if="
                      !refundActionEnabled(row, 'query_refund', canExecuteRefund()) &&
                      !refundActionEnabled(row, 'confirm_refund', canExecuteRefund())
                    "
                  >
                    —
                  </span>
                </template>
              </el-table-column>
            </el-table>
            <div class="pager">
              <el-pagination
                :current-page="refundPage"
                :page-size="PAGE_SIZE"
                :total="refundTotal"
                layout="total, prev, pager, next"
                @current-change="changeRefundPage"
              />
            </div>
          </template>
        </el-tab-pane>
      </el-tabs>
    </el-card>

    <el-dialog v-model="detailVisible" title="售后单详情" width="820px">
      <el-skeleton v-if="detailLoading" :rows="6" animated />
      <template v-else-if="detail">
        <el-descriptions :column="2" border size="small">
          <el-descriptions-item label="售后单号">{{ detail.after_sale_no }}</el-descriptions-item>
          <el-descriptions-item label="订单号">{{ detail.order_no }}</el-descriptions-item>
          <el-descriptions-item label="类型">{{ afterSaleKindLabel(detail.kind) }}</el-descriptions-item>
          <el-descriptions-item label="状态">{{ afterSaleStatusLabel(detail.status) }}</el-descriptions-item>
          <el-descriptions-item label="发起渠道">{{ detail.initiated_channel }}</el-descriptions-item>
          <el-descriptions-item label="客诉代发起">{{ detail.is_complaint ? '是' : '否' }}</el-descriptions-item>
          <el-descriptions-item label="实收不符">{{ detail.received_mismatch ? '是' : '否' }}</el-descriptions-item>
          <el-descriptions-item label="需核对发票">{{ detail.invoice_check_required ? '是' : '否' }}</el-descriptions-item>
          <el-descriptions-item label="原因" :span="2">{{ detail.reason ?? '—' }}</el-descriptions-item>
          <el-descriptions-item v-if="detail.reject_reason" label="驳回理由" :span="2">
            {{ detail.reject_reason }}
          </el-descriptions-item>
        </el-descriptions>

        <el-table :data="detail.items" border size="small" class="detail-items">
          <el-table-column prop="product_name" label="商品" min-width="140" show-overflow-tooltip />
          <el-table-column prop="spec_text" label="规格" width="120" />
          <el-table-column label="申请数量" width="90" align="right">
            <template #default="{ row }">{{ row.qty }} {{ row.unit_name }}</template>
          </el-table-column>
          <el-table-column label="退款额" width="100" align="right">
            <template #default="{ row }">{{ money(row.refund_cent) }}</template>
          </el-table-column>
          <el-table-column label="实收 / 回库 / 破损" width="150" align="right">
            <template #default="{ row }">
              {{ row.received_qty }} / {{ row.restock_qty }} / {{ row.damage_qty }}
            </template>
          </el-table-column>
          <el-table-column v-if="costVisible()" label="回库成本" width="120" align="right">
            <template #default="{ row }">{{ row.restock_unit_cost ?? '—' }}</template>
          </el-table-column>
          <el-table-column v-if="costVisible()" label="回库货值" width="120" align="right">
            <template #default="{ row }">{{ row.restock_value ?? '—' }}</template>
          </el-table-column>
        </el-table>

        <div v-if="canReviewAfterSale(detail, canManage())" class="review-box">
          <el-input
            v-model="reviewReason"
            placeholder="驳回理由（驳回必填）"
            clearable
            style="width: 320px"
          />
          <el-button type="success" @click="review(detail, 'approve')">审核通过</el-button>
          <el-button type="danger" @click="review(detail, 'reject')">驳回</el-button>
        </div>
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

.detail-items {
  margin-top: 12px;
}

.review-box {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-top: 12px;
}
</style>
