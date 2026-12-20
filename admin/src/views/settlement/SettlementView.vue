<script setup lang="ts">
import { computed, onMounted, reactive, ref, watch } from 'vue'
import { ElMessage } from 'element-plus'

import { ApiError, newIdempotencyKey } from '@/api/http'
import {
  confirmSettlement,
  createSettlement,
  fetchCommissionSettlements,
  fetchCourierReconciliation,
  fetchCustomerReconciliation,
  fetchDeliveryFeeSettlements,
  paySettlement,
  voidSettlement,
} from '@/api/m4'
import { hasPermission } from '@/stores/session'
import { money, rowCent, rowNumber, rowStatus, rowText } from '@/views/m4/common'
import {
  SETTLEMENT_PERMISSIONS,
  closingText,
  describeReconciliationError,
  describeSettlementError,
  settlementActionEnabled,
  settlementEmptyText,
  settlementStatusLabel,
  subjectIdOf,
} from './settlement'

type Tab = 'commission' | 'delivery-fee' | 'customers' | 'couriers'
type Row = Record<string, unknown>

const PAGE_SIZE = 20
const activeTab = ref<Tab>('commission')
const filters = reactive({ status: '', periodStart: '', periodEnd: '' })

const items = ref<Row[]>([])
const page = ref(1)
const total = ref(0)
const loading = ref(false)
const forbiddenText = ref('')
const errorText = ref('')

const createVisible = ref(false)
const createForm = reactive({ subjectId: '', periodStart: '', periodEnd: '' })

const isSettlementTab = computed(
  () => activeTab.value === 'commission' || activeTab.value === 'delivery-fee',
)
const kind = computed<'commission' | 'delivery-fee'>(() =>
  activeTab.value === 'delivery-fee' ? 'delivery-fee' : 'commission',
)
const canSettle = () => hasPermission(SETTLEMENT_PERMISSIONS[kind.value])
const canReconcile = () => hasPermission('finance.reconcile')

function positiveInt(raw: string): number | undefined {
  const value = Number(raw)
  return Number.isInteger(value) && value > 0 ? value : undefined
}

function describe(error: unknown) {
  return isSettlementTab.value
    ? describeSettlementError(error, kind.value)
    : describeReconciliationError(error)
}

async function load(): Promise<void> {
  loading.value = true
  forbiddenText.value = ''
  errorText.value = ''
  try {
    let data: { items: Row[]; page: { total: number } }
    if (activeTab.value === 'commission') {
      data = (await fetchCommissionSettlements({
        status: filters.status || undefined,
        page: page.value,
        page_size: PAGE_SIZE,
      })) as unknown as { items: Row[]; page: { total: number } }
    } else if (activeTab.value === 'delivery-fee') {
      data = (await fetchDeliveryFeeSettlements({
        status: filters.status || undefined,
        page: page.value,
        page_size: PAGE_SIZE,
      })) as unknown as { items: Row[]; page: { total: number } }
    } else if (activeTab.value === 'customers') {
      data = (await fetchCustomerReconciliation({
        period_start: filters.periodStart || undefined,
        period_end: filters.periodEnd || undefined,
        page: page.value,
        page_size: PAGE_SIZE,
      })) as unknown as { items: Row[]; page: { total: number } }
    } else {
      data = (await fetchCourierReconciliation({
        period_start: filters.periodStart || undefined,
        period_end: filters.periodEnd || undefined,
        page: page.value,
        page_size: PAGE_SIZE,
      })) as unknown as { items: Row[]; page: { total: number } }
    }
    items.value = data.items
    total.value = data.page.total
  } catch (caught) {
    const failure = describe(caught)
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

async function search(): Promise<void> {
  page.value = 1
  await load()
}

async function resetFilters(): Promise<void> {
  filters.status = ''
  filters.periodStart = ''
  filters.periodEnd = ''
  await search()
}

async function changePage(next: number): Promise<void> {
  page.value = next
  await load()
}

watch(activeTab, () => {
  void search()
})

async function run(action: () => Promise<unknown>, successText: string): Promise<void> {
  try {
    await action()
    ElMessage.success(successText)
    await load()
  } catch (caught) {
    const failure = describe(caught)
    ElMessage.warning(failure.message)
    if (failure.refresh) await load()
  }
}

function openCreate(): void {
  createForm.subjectId = ''
  createForm.periodStart = filters.periodStart
  createForm.periodEnd = filters.periodEnd
  createVisible.value = true
}

async function submitCreate(): Promise<void> {
  const subjectId = positiveInt(createForm.subjectId)
  if (subjectId === undefined || !createForm.periodStart || !createForm.periodEnd) {
    ElMessage.warning('结算对象 id 与期间起止必填')
    return
  }
  try {
    await createSettlement(
      kind.value,
      {
        subject_id: subjectId,
        period_start: createForm.periodStart,
        period_end: createForm.periodEnd,
      },
      newIdempotencyKey('settlement-create'),
    )
    ElMessage.success('结算单已生成')
    createVisible.value = false
    await load()
  } catch (caught) {
    const failure = describe(caught)
    ElMessage.warning(failure.message)
    if (failure.refresh) {
      createVisible.value = false
      await load()
    }
  }
}

onMounted(load)
</script>

<template>
  <div class="m4-page">
    <el-card shadow="never">
      <el-form :model="filters" inline>
        <el-form-item v-if="isSettlementTab" label="状态">
          <el-input v-model="filters.status" clearable placeholder="draft/confirmed/paid" style="width: 170px" />
        </el-form-item>
        <el-form-item v-else label="期间起">
          <el-input v-model="filters.periodStart" clearable placeholder="YYYY-MM-DD" style="width: 140px" />
        </el-form-item>
        <el-form-item v-if="!isSettlementTab" label="期间止">
          <el-input v-model="filters.periodEnd" clearable placeholder="YYYY-MM-DD" style="width: 140px" />
        </el-form-item>
        <el-form-item>
          <el-button type="primary" :loading="loading" @click="search">查询</el-button>
          <el-button @click="resetFilters">清空筛选</el-button>
          <el-button v-if="isSettlementTab && canSettle()" type="success" @click="openCreate">
            生成结算单
          </el-button>
        </el-form-item>
      </el-form>
    </el-card>

    <el-card shadow="never">
      <el-alert
        v-if="!isSettlementTab && !canReconcile()"
        type="warning"
        :closable="false"
        show-icon
        title="当前账号无 finance.reconcile 授权项，对账列表将由后端按 403 处理"
      />
      <el-tabs v-model="activeTab">
        <el-tab-pane label="提成结算" name="commission" />
        <el-tab-pane label="配送费结算" name="delivery-fee" />
        <el-tab-pane label="客户净付款对账" name="customers" />
        <el-tab-pane label="配送员代收对账" name="couriers" />
      </el-tabs>

      <el-skeleton v-if="loading" :rows="6" animated />
      <el-alert
        v-else-if="forbiddenText"
        type="error"
        :closable="false"
        show-icon
        :title="forbiddenText"
      />
      <el-alert v-else-if="errorText" type="error" :closable="false" show-icon :title="errorText" />
      <el-empty v-else-if="items.length === 0" :description="settlementEmptyText(activeTab)" />

      <template v-else>
        <el-table v-if="isSettlementTab" :data="items" border stripe>
          <el-table-column label="结算单号" width="170">
            <template #default="{ row }">{{ rowText(row, 'settlement_no') }}</template>
          </el-table-column>
          <el-table-column label="对象 id" width="100">
            <template #default="{ row }">{{ subjectIdOf(row, kind) ?? '—' }}</template>
          </el-table-column>
          <el-table-column label="期间" width="220">
            <template #default="{ row }">
              {{ rowText(row, 'period_start') }} ~ {{ rowText(row, 'period_end') }}
            </template>
          </el-table-column>
          <el-table-column label="计提" width="110" align="right">
            <template #default="{ row }">{{ money(rowCent(row, 'accrual_cent')) }}</template>
          </el-table-column>
          <el-table-column label="冲减" width="110" align="right">
            <template #default="{ row }">{{ money(rowCent(row, 'reversal_cent')) }}</template>
          </el-table-column>
          <el-table-column label="调整" width="110" align="right">
            <template #default="{ row }">{{ money(rowCent(row, 'adjustment_cent')) }}</template>
          </el-table-column>
          <el-table-column label="已付" width="110" align="right">
            <template #default="{ row }">{{ money(rowCent(row, 'paid_cent')) }}</template>
          </el-table-column>
          <el-table-column label="待付" width="120" align="right">
            <template #default="{ row }">
              <strong>{{ closingText(row) }}</strong>
            </template>
          </el-table-column>
          <el-table-column label="状态" width="100">
            <template #default="{ row }">
              <el-tag size="small" disable-transitions>
                {{ settlementStatusLabel(rowStatus(row)) }}
              </el-tag>
            </template>
          </el-table-column>
          <el-table-column label="操作" width="180" fixed="right">
            <template #default="{ row }">
              <el-button
                v-if="settlementActionEnabled(rowStatus(row), 'confirm_settlement', canSettle())"
                link
                type="primary"
                size="small"
                @click="
                  run(
                    () =>
                      confirmSettlement(
                        kind,
                        rowText(row, 'settlement_no'),
                        newIdempotencyKey('settlement-confirm'),
                      ),
                    '结算单已确认',
                  )
                "
              >
                确认
              </el-button>
              <el-button
                v-if="settlementActionEnabled(rowStatus(row), 'pay_settlement', canSettle())"
                link
                type="success"
                size="small"
                @click="
                  run(
                    () =>
                      paySettlement(
                        kind,
                        rowText(row, 'settlement_no'),
                        null,
                        newIdempotencyKey('settlement-pay'),
                      ),
                    '付款已登记',
                  )
                "
              >
                登记付款
              </el-button>
              <el-button
                v-if="settlementActionEnabled(rowStatus(row), 'void_settlement', canSettle())"
                link
                type="danger"
                size="small"
                @click="
                  run(
                    () =>
                      voidSettlement(
                        kind,
                        rowText(row, 'settlement_no'),
                        newIdempotencyKey('settlement-void'),
                      ),
                    '草稿已作废',
                  )
                "
              >
                作废
              </el-button>
            </template>
          </el-table-column>
        </el-table>

        <el-table v-else-if="activeTab === 'customers'" :data="items" border stripe>
          <el-table-column label="订单号" width="170">
            <template #default="{ row }">{{ rowText(row, 'order_no') }}</template>
          </el-table-column>
          <el-table-column label="客户 id" width="100">
            <template #default="{ row }">{{ rowNumber(row, 'customer_id') }}</template>
          </el-table-column>
          <el-table-column label="已收款" width="120" align="right">
            <template #default="{ row }">{{ money(rowCent(row, 'paid_cent')) }}</template>
          </el-table-column>
          <el-table-column label="已退款" width="120" align="right">
            <template #default="{ row }">{{ money(rowCent(row, 'refunded_cent')) }}</template>
          </el-table-column>
          <el-table-column label="净付款" width="130" align="right">
            <template #default="{ row }">
              <strong>{{ money(rowCent(row, 'net_paid_cent')) }}</strong>
            </template>
          </el-table-column>
        </el-table>

        <el-table v-else :data="items" border stripe>
          <el-table-column label="配送员 id" width="110">
            <template #default="{ row }">{{ rowNumber(row, 'courier_id') }}</template>
          </el-table-column>
          <el-table-column label="姓名" min-width="140" show-overflow-tooltip>
            <template #default="{ row }">{{ rowText(row, 'name') }}</template>
          </el-table-column>
          <el-table-column label="代收" width="120" align="right">
            <template #default="{ row }">{{ money(rowCent(row, 'collected_cent')) }}</template>
          </el-table-column>
          <el-table-column label="已上交" width="120" align="right">
            <template #default="{ row }">{{ money(rowCent(row, 'remitted_cent')) }}</template>
          </el-table-column>
          <el-table-column label="退款抵扣" width="120" align="right">
            <template #default="{ row }">{{ money(rowCent(row, 'refund_offset_cent')) }}</template>
          </el-table-column>
          <el-table-column label="待上交" width="130" align="right">
            <template #default="{ row }">
              <strong>{{ money(rowCent(row, 'outstanding_cent')) }}</strong>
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
    </el-card>

    <el-dialog v-model="createVisible" title="生成结算单" width="460px">
      <el-form :model="createForm" label-width="110px">
        <el-form-item label="结算对象 id">
          <el-input v-model="createForm.subjectId" placeholder="业务员 / 配送员 id" />
        </el-form-item>
        <el-form-item label="期间起">
          <el-input v-model="createForm.periodStart" placeholder="YYYY-MM-DD" />
        </el-form-item>
        <el-form-item label="期间止">
          <el-input v-model="createForm.periodEnd" placeholder="YYYY-MM-DD" />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="createVisible = false">取消</el-button>
        <el-button type="primary" @click="submitCreate">生成</el-button>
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
