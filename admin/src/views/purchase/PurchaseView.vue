<script setup lang="ts">
import { onMounted, reactive, ref, watch } from 'vue'
import { ElMessage } from 'element-plus'

import { ApiError, newIdempotencyKey } from '@/api/http'
import {
  confirmPurchaseReceipt,
  confirmPurchaseReturn,
  confirmSupplierPayment,
  confirmSupplierSettlement,
  fetchPurchaseOrders,
  fetchPurchaseReceipts,
  fetchPurchaseReturns,
  fetchSupplierPayments,
  fetchSuppliers,
  fetchSupplierSettlements,
  submitPurchaseOrder,
  voidSupplierSettlement,
} from '@/api/m4'
import { hasPermission, useSession } from '@/stores/session'
import { money } from '@/views/m4/common'
import {
  canConfirmPayment,
  canConfirmReceipt,
  canConfirmReturn,
  canSubmitOrder,
  describePurchaseError,
  docStatusLabel,
  paymentKindLabel,
  purchaseEmptyText,
  purchaseOrderStatusLabel,
  rowActions,
  rowCent,
  rowNumber,
  rowStatus,
  rowText,
  settlementActionEnabled,
  supplierStatusLabel,
} from './purchase'

type Tab = 'suppliers' | 'orders' | 'receipts' | 'returns' | 'payments' | 'settlements'
type Row = Record<string, unknown>

const PAGE_SIZE = 20
const { state } = useSession()
const activeTab = ref<Tab>('orders')
const filters = reactive({ status: '', supplierId: '' })

const items = ref<Row[]>([])
const page = ref(1)
const total = ref(0)
const loading = ref(false)
const forbiddenText = ref('')
const errorText = ref('')

const canManage = () => hasPermission('purchase.manage')
const canPay = () => hasPermission('purchase.pay')
const canReconcile = () => hasPermission('finance.reconcile')
const costVisible = () => state.me?.can_view_cost === true && hasPermission('cost.view')

function positiveInt(raw: string): number | undefined {
  const value = Number(raw)
  return Number.isInteger(value) && value > 0 ? value : undefined
}

function rowHasCost(row: Row): boolean {
  return row.total_cost_value !== null && row.total_cost_value !== undefined
}

async function load(): Promise<void> {
  loading.value = true
  forbiddenText.value = ''
  errorText.value = ''
  const query = {
    status: filters.status || undefined,
    supplier_id: positiveInt(filters.supplierId),
    page: page.value,
    page_size: PAGE_SIZE,
  }
  try {
    let data: { items: Row[]; page: { total: number } }
    switch (activeTab.value) {
      case 'suppliers':
        data = (await fetchSuppliers({
          status: filters.status || undefined,
          page: page.value,
          page_size: PAGE_SIZE,
        })) as unknown as { items: Row[]; page: { total: number } }
        break
      case 'orders':
        data = (await fetchPurchaseOrders(query)) as unknown as {
          items: Row[]
          page: { total: number }
        }
        break
      case 'receipts':
        data = (await fetchPurchaseReceipts(query)) as unknown as {
          items: Row[]
          page: { total: number }
        }
        break
      case 'returns':
        data = (await fetchPurchaseReturns(query)) as unknown as {
          items: Row[]
          page: { total: number }
        }
        break
      case 'payments':
        data = (await fetchSupplierPayments(query)) as unknown as {
          items: Row[]
          page: { total: number }
        }
        break
      default:
        data = (await fetchSupplierSettlements({
          status: filters.status || undefined,
          supplier_id: positiveInt(filters.supplierId),
          page: page.value,
          page_size: PAGE_SIZE,
        })) as unknown as { items: Row[]; page: { total: number } }
    }
    items.value = data.items
    total.value = data.page.total
  } catch (caught) {
    const failure = describePurchaseError(caught)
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
  filters.supplierId = ''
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
    const failure = describePurchaseError(caught)
    ElMessage.warning(failure.message)
    if (failure.refresh) await load()
  }
}

onMounted(load)
</script>

<template>
  <div class="m4-page">
    <el-card shadow="never">
      <el-form :model="filters" inline>
        <el-form-item label="供应商 id">
          <el-input v-model="filters.supplierId" clearable style="width: 110px" />
        </el-form-item>
        <el-form-item label="状态">
          <el-input v-model="filters.status" clearable placeholder="如 draft" style="width: 150px" />
        </el-form-item>
        <el-form-item>
          <el-button type="primary" :loading="loading" @click="search">查询</el-button>
          <el-button @click="resetFilters">清空筛选</el-button>
        </el-form-item>
      </el-form>
    </el-card>

    <el-card shadow="never">
      <el-tabs v-model="activeTab">
        <el-tab-pane label="采购单" name="orders" />
        <el-tab-pane label="入库单" name="receipts" />
        <el-tab-pane label="退货单" name="returns" />
        <el-tab-pane label="付款/收回退款" name="payments" />
        <el-tab-pane label="供应商对账单" name="settlements" />
        <el-tab-pane label="供应商档案" name="suppliers" />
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
      <el-empty v-else-if="items.length === 0" :description="purchaseEmptyText(activeTab)" />

      <template v-else>
        <el-table v-if="activeTab === 'orders'" :data="items" border stripe>
          <el-table-column label="采购单号" width="170">
            <template #default="{ row }">{{ rowText(row, 'po_no') }}</template>
          </el-table-column>
          <el-table-column label="供应商 id" width="100">
            <template #default="{ row }">{{ rowNumber(row, 'supplier_id') }}</template>
          </el-table-column>
          <el-table-column label="仓库 id" width="90">
            <template #default="{ row }">{{ rowNumber(row, 'warehouse_id') }}</template>
          </el-table-column>
          <el-table-column label="业务日" width="120">
            <template #default="{ row }">{{ rowText(row, 'business_date') }}</template>
          </el-table-column>
          <el-table-column label="金额" width="120" align="right">
            <template #default="{ row }">{{ money(rowCent(row, 'total_amount_cent')) }}</template>
          </el-table-column>
          <el-table-column label="待收量" width="100" align="right">
            <template #default="{ row }">{{ rowNumber(row, 'open_base') }}</template>
          </el-table-column>
          <el-table-column label="状态" width="110">
            <template #default="{ row }">
              <el-tag size="small" disable-transitions>
                {{ purchaseOrderStatusLabel(rowStatus(row)) }}
              </el-tag>
            </template>
          </el-table-column>
          <el-table-column label="操作" width="120" fixed="right">
            <template #default="{ row }">
              <el-button
                v-if="canSubmitOrder(rowStatus(row), canManage())"
                link
                type="primary"
                size="small"
                @click="
                  run(
                    () => submitPurchaseOrder(rowText(row, 'po_no'), newIdempotencyKey('po-submit')),
                    '已提交',
                  )
                "
              >
                提交
              </el-button>
              <span v-else>—</span>
            </template>
          </el-table-column>
        </el-table>

        <el-table v-else-if="activeTab === 'receipts'" :data="items" border stripe>
          <el-table-column label="入库单号" width="170">
            <template #default="{ row }">{{ rowText(row, 'receipt_no') }}</template>
          </el-table-column>
          <el-table-column label="采购单号" width="170">
            <template #default="{ row }">{{ rowText(row, 'po_no') }}</template>
          </el-table-column>
          <el-table-column label="业务日" width="120">
            <template #default="{ row }">{{ rowText(row, 'business_date') }}</template>
          </el-table-column>
          <el-table-column label="数量（基础单位）" width="140" align="right">
            <template #default="{ row }">{{ rowNumber(row, 'total_qty_base') }}</template>
          </el-table-column>
          <el-table-column label="金额" width="120" align="right">
            <template #default="{ row }">{{ money(rowCent(row, 'total_amount_cent')) }}</template>
          </el-table-column>
          <el-table-column label="状态" width="100">
            <template #default="{ row }">
              <el-tag size="small" disable-transitions>{{ docStatusLabel(rowStatus(row)) }}</el-tag>
            </template>
          </el-table-column>
          <el-table-column label="操作" width="120" fixed="right">
            <template #default="{ row }">
              <el-button
                v-if="canConfirmReceipt(rowStatus(row), canManage())"
                link
                type="primary"
                size="small"
                @click="
                  run(
                    () =>
                      confirmPurchaseReceipt(
                        rowText(row, 'receipt_no'),
                        newIdempotencyKey('rk-confirm'),
                      ),
                    '入库已确认',
                  )
                "
              >
                确认入库
              </el-button>
              <span v-else>—</span>
            </template>
          </el-table-column>
        </el-table>

        <el-table v-else-if="activeTab === 'returns'" :data="items" border stripe>
          <el-table-column label="退货单号" width="170">
            <template #default="{ row }">{{ rowText(row, 'return_no') }}</template>
          </el-table-column>
          <el-table-column label="入库单号" width="170">
            <template #default="{ row }">{{ rowText(row, 'receipt_no') }}</template>
          </el-table-column>
          <el-table-column label="业务日" width="120">
            <template #default="{ row }">{{ rowText(row, 'business_date') }}</template>
          </el-table-column>
          <el-table-column label="退货量" width="100" align="right">
            <template #default="{ row }">{{ rowNumber(row, 'total_qty_base') }}</template>
          </el-table-column>
          <el-table-column label="退货金额" width="120" align="right">
            <template #default="{ row }">{{ money(rowCent(row, 'total_amount_cent')) }}</template>
          </el-table-column>
          <el-table-column
            v-if="costVisible()"
            label="退货成本"
            width="140"
            align="right"
          >
            <template #default="{ row }">
              {{ rowHasCost(row) ? rowText(row, 'total_cost_value') : '—' }}
            </template>
          </el-table-column>
          <el-table-column v-if="costVisible()" label="价差" width="110" align="right">
            <template #default="{ row }">
              {{
                rowCent(row, 'price_diff_cent') === null ? '—' : money(rowCent(row, 'price_diff_cent'))
              }}
            </template>
          </el-table-column>
          <el-table-column label="状态" width="100">
            <template #default="{ row }">
              <el-tag size="small" disable-transitions>{{ docStatusLabel(rowStatus(row)) }}</el-tag>
            </template>
          </el-table-column>
          <el-table-column label="操作" width="120" fixed="right">
            <template #default="{ row }">
              <el-button
                v-if="canConfirmReturn(rowStatus(row), canManage())"
                link
                type="primary"
                size="small"
                @click="
                  run(
                    () =>
                      confirmPurchaseReturn(
                        rowText(row, 'return_no'),
                        newIdempotencyKey('th-confirm'),
                      ),
                    '退货已确认',
                  )
                "
              >
                确认退货
              </el-button>
              <span v-else>—</span>
            </template>
          </el-table-column>
        </el-table>

        <el-table v-else-if="activeTab === 'payments'" :data="items" border stripe>
          <el-table-column label="付款单号" width="170">
            <template #default="{ row }">{{ rowText(row, 'payment_no') }}</template>
          </el-table-column>
          <el-table-column label="供应商 id" width="100">
            <template #default="{ row }">{{ rowNumber(row, 'supplier_id') }}</template>
          </el-table-column>
          <el-table-column label="类型" width="100">
            <template #default="{ row }">{{ paymentKindLabel(rowText(row, 'kind')) }}</template>
          </el-table-column>
          <el-table-column label="金额" width="120" align="right">
            <template #default="{ row }">{{ money(rowCent(row, 'amount_cent')) }}</template>
          </el-table-column>
          <el-table-column label="业务日" width="120">
            <template #default="{ row }">{{ rowText(row, 'business_date') }}</template>
          </el-table-column>
          <el-table-column label="方式" width="90">
            <template #default="{ row }">{{ rowText(row, 'method') }}</template>
          </el-table-column>
          <el-table-column label="状态" width="100">
            <template #default="{ row }">
              <el-tag size="small" disable-transitions>{{ docStatusLabel(rowStatus(row)) }}</el-tag>
            </template>
          </el-table-column>
          <el-table-column label="操作" width="120" fixed="right">
            <template #default="{ row }">
              <el-button
                v-if="canConfirmPayment(rowStatus(row), canPay())"
                link
                type="primary"
                size="small"
                @click="
                  run(
                    () =>
                      confirmSupplierPayment(
                        rowText(row, 'payment_no'),
                        newIdempotencyKey('fk-confirm'),
                      ),
                    '付款已确认',
                  )
                "
              >
                确认
              </el-button>
              <span v-else>—</span>
            </template>
          </el-table-column>
        </el-table>

        <el-table v-else-if="activeTab === 'settlements'" :data="items" border stripe>
          <el-table-column label="对账单 id" width="100">
            <template #default="{ row }">{{ rowNumber(row, 'id') }}</template>
          </el-table-column>
          <el-table-column label="供应商 id" width="100">
            <template #default="{ row }">{{ rowNumber(row, 'supplier_id') }}</template>
          </el-table-column>
          <el-table-column label="期间" width="220">
            <template #default="{ row }">
              {{ rowText(row, 'period_start') }} ~ {{ rowText(row, 'period_end') }}
            </template>
          </el-table-column>
          <el-table-column label="期初" width="110" align="right">
            <template #default="{ row }">{{ money(rowCent(row, 'opening_balance_cent')) }}</template>
          </el-table-column>
          <el-table-column label="入库" width="110" align="right">
            <template #default="{ row }">{{ money(rowCent(row, 'receipt_cent')) }}</template>
          </el-table-column>
          <el-table-column label="退货" width="110" align="right">
            <template #default="{ row }">{{ money(rowCent(row, 'return_cent')) }}</template>
          </el-table-column>
          <el-table-column label="付款" width="110" align="right">
            <template #default="{ row }">{{ money(rowCent(row, 'payment_cent')) }}</template>
          </el-table-column>
          <el-table-column label="期末" width="120" align="right">
            <template #default="{ row }">
              <strong>{{ money(rowCent(row, 'closing_balance_cent')) }}</strong>
            </template>
          </el-table-column>
          <el-table-column label="状态" width="100">
            <template #default="{ row }">
              <el-tag size="small" disable-transitions>{{ docStatusLabel(rowStatus(row)) }}</el-tag>
            </template>
          </el-table-column>
          <el-table-column label="操作" width="160" fixed="right">
            <template #default="{ row }">
              <el-button
                v-if="settlementActionEnabled(rowActions(row), 'confirm_settlement', canReconcile())"
                link
                type="primary"
                size="small"
                @click="
                  run(
                    () =>
                      confirmSupplierSettlement(
                        Number(row.id),
                        newIdempotencyKey('ss-confirm'),
                      ),
                    '对账单已确认',
                  )
                "
              >
                确认
              </el-button>
              <el-button
                v-if="settlementActionEnabled(rowActions(row), 'void_settlement', canReconcile())"
                link
                type="danger"
                size="small"
                @click="
                  run(
                    () => voidSupplierSettlement(Number(row.id), newIdempotencyKey('ss-void')),
                    '对账单已作废',
                  )
                "
              >
                作废
              </el-button>
            </template>
          </el-table-column>
        </el-table>

        <el-table v-else :data="items" border stripe>
          <el-table-column label="编码" width="140">
            <template #default="{ row }">{{ rowText(row, 'code') }}</template>
          </el-table-column>
          <el-table-column label="名称" min-width="160" show-overflow-tooltip>
            <template #default="{ row }">{{ rowText(row, 'name') }}</template>
          </el-table-column>
          <el-table-column label="联系人" width="120">
            <template #default="{ row }">{{ rowText(row, 'contact_name') }}</template>
          </el-table-column>
          <el-table-column label="电话" width="140">
            <template #default="{ row }">{{ rowText(row, 'phone') }}</template>
          </el-table-column>
          <el-table-column label="状态" width="100">
            <template #default="{ row }">
              <el-tag size="small" disable-transitions>
                {{ supplierStatusLabel(rowStatus(row)) }}
              </el-tag>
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
