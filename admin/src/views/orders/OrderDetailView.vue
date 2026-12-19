<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { ElMessage, ElMessageBox } from 'element-plus'

import { cancelOrder, fetchOrderDetail } from '@/api/endpoints'
import { ApiError, newIdempotencyKey } from '@/api/http'
import type { OrderDetail } from '@/api/types'
import AmountCell from '@/components/orders/AmountCell.vue'
import OrderStatusTag from '@/components/orders/OrderStatusTag.vue'
import { hasPermission } from '@/stores/session'
import { formatCent } from '@/utils/money'
import {
  channelLabel,
  paymentMethodLabel,
  priceSourceLabel,
} from '@/utils/status'

const route = useRoute()
const router = useRouter()

const orderNo = computed(() => String(route.params.orderNo ?? ''))
const detail = ref<OrderDetail | null>(null)
const loading = ref(false)
const error = ref<ApiError | null>(null)

/** 按钮渲染以接口返回的 `allowed_actions` 为准，前端不本地推断状态机。 */
const canCancel = computed(
  () => hasPermission('order.edit') && (detail.value?.allowed_actions ?? []).includes('cancel'),
)

async function load(): Promise<void> {
  loading.value = true
  error.value = null
  try {
    detail.value = await fetchOrderDetail(orderNo.value)
  } catch (caught) {
    if (caught instanceof ApiError) {
      if (caught.status === 403) {
        await router.replace({
          name: 'forbidden',
          query: caught.requestId ? { request_id: caught.requestId } : {},
        })
        return
      }
      error.value = caught
      detail.value = null
    } else {
      throw caught
    }
  } finally {
    loading.value = false
  }
}

async function onCancel(): Promise<void> {
  let reason = ''
  try {
    const result = await ElMessageBox.prompt('请填写取消原因（客户可见）', '取消订单', {
      inputPlaceholder: '例如：客户改单',
      inputValidator: (value: string) => (value.trim() ? true : '取消原因不能为空'),
    })
    reason = result.value.trim()
  } catch {
    return
  }
  try {
    detail.value = await cancelOrder(orderNo.value, reason, newIdempotencyKey('admin-cancel'))
    ElMessage.success('订单已取消')
  } catch (caught) {
    if (caught instanceof ApiError && caught.status === 409) {
      // 409 只按顶层状态刷新界面，不整页报错（契约约定）。
      ElMessage.warning(`状态已变为「${caught.currentStatus ?? '未知'}」，已重新加载`)
      await load()
      return
    }
    if (caught instanceof ApiError) {
      ElMessage.error(`${caught.message}（${caught.code}）`)
      return
    }
    throw caught
  }
}

function formatTime(value: string | null): string {
  if (!value) return '—'
  return new Date(value).toLocaleString('zh-CN', { hour12: false })
}

function slotLabel(slot: string | null): string {
  if (slot === 'am') return '上午'
  if (slot === 'pm') return '下午'
  return '不限'
}

onMounted(load)
</script>

<template>
  <div class="order-detail">
    <div class="toolbar">
      <el-button link type="primary" @click="router.back()">返回列表</el-button>
      <span class="order-no">{{ orderNo }}</span>
    </div>

    <el-skeleton v-if="loading" :rows="12" animated />

    <el-alert v-else-if="error" type="error" :closable="false" show-icon :title="error.message">
      <div class="error-body">
        <span>{{ error.code }}</span>
        <span v-if="error.requestId">request_id：{{ error.requestId }}</span>
      </div>
    </el-alert>

    <template v-else-if="detail">
      <el-card shadow="never" class="card">
        <template #header>
          <div class="card-header">
            <span>订单概要</span>
            <span class="tags">
              <OrderStatusTag :status="detail.status" />
              <OrderStatusTag :status="detail.customer_status" kind="customer" />
            </span>
          </div>
        </template>
        <el-descriptions :column="3" border>
          <el-descriptions-item label="渠道">{{ channelLabel(detail.channel) }}</el-descriptions-item>
          <el-descriptions-item label="支付方式">
            {{ paymentMethodLabel(detail.payment_method) }}
          </el-descriptions-item>
          <el-descriptions-item label="仓库 id">{{ detail.warehouse_id }}</el-descriptions-item>
          <el-descriptions-item label="收货人">{{ detail.receiver.name || '—' }}</el-descriptions-item>
          <el-descriptions-item label="联系电话">{{ detail.receiver.phone || '—' }}</el-descriptions-item>
          <el-descriptions-item label="期望时段">
            {{ slotLabel(detail.expected_slot) }}
          </el-descriptions-item>
          <el-descriptions-item label="收货地址" :span="3">
            {{ detail.receiver.address || '—' }}
          </el-descriptions-item>
          <el-descriptions-item label="支付截止" :span="2">
            {{ formatTime(detail.pay_deadline_at) }}
          </el-descriptions-item>
          <el-descriptions-item label="版本">{{ detail.version }}</el-descriptions-item>
        </el-descriptions>

        <div v-if="canCancel" class="actions">
          <el-button type="danger" plain @click="onCancel">未出库取消</el-button>
          <span class="hint">取消入口由后端 allowed_actions 决定；出库后取消走取消单流程。</span>
        </div>
      </el-card>

      <el-card shadow="never" class="card">
        <template #header><span>商品明细</span></template>
        <el-table :data="detail.items" border size="small">
          <el-table-column prop="product_name" label="商品" min-width="150" />
          <el-table-column prop="spec_text" label="规格" width="120" />
          <el-table-column prop="unit_name" label="单位" width="80" />
          <el-table-column prop="factor_to_base" label="换算率" width="90" align="right" />
          <el-table-column prop="qty" label="数量" width="80" align="right" />
          <el-table-column label="成交单价" width="110" align="right">
            <template #default="{ row }"><AmountCell :cent="row.unit_price_cent" /></template>
          </el-table-column>
          <el-table-column label="价格来源" width="120">
            <template #default="{ row }">{{ priceSourceLabel(row.price_source) }}</template>
          </el-table-column>
          <el-table-column label="行金额" width="110" align="right">
            <template #default="{ row }"><AmountCell :cent="row.line_amount_cent" /></template>
          </el-table-column>
          <el-table-column label="优惠分摊" width="110" align="right">
            <template #default="{ row }"><AmountCell :cent="row.discount_share_cent" /></template>
          </el-table-column>
          <el-table-column label="行净额" width="110" align="right">
            <template #default="{ row }"><AmountCell :cent="row.net_amount_cent" /></template>
          </el-table-column>
        </el-table>
      </el-card>

      <el-card shadow="never" class="card">
        <template #header><span>优惠明细</span></template>
        <el-table v-if="detail.coupons.length > 0" :data="detail.coupons" border size="small">
          <el-table-column prop="sort_no" label="抵扣顺序" width="100" align="right" />
          <el-table-column prop="name" label="券名称" min-width="160" />
          <el-table-column label="面额" width="110" align="right">
            <template #default="{ row }"><AmountCell :cent="row.face_cent" /></template>
          </el-table-column>
          <el-table-column label="抵扣额" width="110" align="right">
            <template #default="{ row }"><AmountCell :cent="row.discount_cent" /></template>
          </el-table-column>
          <el-table-column label="状态" width="100">
            <template #default>
              <el-tag size="small" type="success" disable-transitions>已核销</el-tag>
            </template>
          </el-table-column>
        </el-table>
        <el-empty v-else description="本单未使用优惠券" :image-size="60" />
        <div class="totals">
          <span>商品合计 <AmountCell :cent="detail.goods_amount_cent" /></span>
          <span>优惠合计 <AmountCell :cent="detail.discount_cent" /></span>
          <span>应付 <strong>{{ formatCent(detail.payable_cent) }}</strong></span>
        </div>
      </el-card>

      <el-card shadow="never" class="card">
        <template #header><span>收款</span></template>
        <el-descriptions :column="3" border>
          <el-descriptions-item label="支付方式">
            {{ paymentMethodLabel(detail.payment_method) }}
          </el-descriptions-item>
          <el-descriptions-item label="实付">
            <AmountCell :cent="detail.paid_cent" />
          </el-descriptions-item>
          <el-descriptions-item label="退款（M4）">
            <AmountCell :cent="detail.refunded_cent" />
          </el-descriptions-item>
        </el-descriptions>
        <p v-if="detail.paid_cent === 0" class="hint">
          {{ detail.payment_method === 'cod' ? '货到付款：签收时代收' : '尚未发起支付' }}
        </p>
      </el-card>

      <el-card shadow="never" class="card">
        <template #header><span>状态时间线（倒序）</span></template>
        <el-empty v-if="detail.timeline.length === 0" description="暂无状态流水" :image-size="60" />
        <el-timeline v-else>
          <el-timeline-item
            v-for="(entry, index) in detail.timeline"
            :key="`${entry.at}-${index}`"
            :timestamp="formatTime(entry.at)"
            placement="top"
          >
            <div class="timeline-entry">
              <strong>{{ entry.event }}</strong>
              <span class="hint">{{ entry.operator ?? '系统' }}</span>
              <el-tag size="small" type="info" disable-transitions>{{ entry.result }}</el-tag>
            </div>
          </el-timeline-item>
        </el-timeline>
      </el-card>
    </template>
  </div>
</template>

<style scoped>
.order-detail {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.toolbar {
  display: flex;
  gap: 12px;
  align-items: center;
}

.order-no {
  font-weight: 600;
}

.card-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
}

.tags {
  display: inline-flex;
  gap: 6px;
}

.error-body {
  display: flex;
  gap: 12px;
  font-size: 12px;
}

.actions {
  display: flex;
  gap: 12px;
  align-items: center;
  margin-top: 12px;
}

.totals {
  display: flex;
  gap: 24px;
  justify-content: flex-end;
  margin-top: 12px;
  font-size: 13px;
}

.timeline-entry {
  display: flex;
  gap: 8px;
  align-items: center;
}

.hint {
  color: #8a919f;
  font-size: 12px;
}
</style>
