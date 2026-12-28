<script setup lang="ts">
import { computed } from 'vue'

import type { PrintView } from '@/api/types'
import TableSkeleton from '@/components/TableSkeleton.vue'
import { formatCent } from '@/utils/money'
import { paymentMethodLabel } from '@/utils/status'

/**
 * A4 三联版式预览：财务联 / 回单联 / 客户联内容一致，页眉标注联次。
 * 打印内容不包含成本、等级、提成、配送工资与内部备注（§8.3.2）。
 */
const props = defineProps<{ view: PrintView; loading?: boolean }>()

const previewSkeletonColumns = [
  { span: 180, bar: 72 },
  { span: 120, bar: 55 },
  { span: 100, bar: 48 },
  { span: 120, bar: 52 },
]

const copies = computed(() =>
  props.view.copies.length > 0
    ? props.view.copies
    : [
        { copy_kind: 'finance' as const, label: '财务联' },
        { copy_kind: 'returned' as const, label: '回单联' },
        { copy_kind: 'customer' as const, label: '客户联' },
      ],
)

const isLastPage = computed(() => props.view.page_no >= props.view.page_total)
</script>

<template>
  <div v-if="props.loading" class="preview-skeleton">
    <TableSkeleton :rows="12" :columns="previewSkeletonColumns" />
  </div>
  <div v-else class="preview">
    <div v-for="copy in copies" :key="copy.copy_kind" class="sheet">
      <div class="sheet-header">
        <div>
          <strong>{{ view.shop_name }}</strong>
          <span class="hint">{{ view.shop_phone }}</span>
        </div>
        <div class="copy-label">{{ copy.label }}</div>
        <div class="hint">第 {{ view.page_no }} / {{ view.page_total }} 页</div>
      </div>
      <div class="meta">
        <span>送货单：{{ view.note_no }}</span>
        <span>订单号：{{ view.order_no }}</span>
        <span>版次：V{{ view.version_no }}</span>
        <span>仓库：{{ view.warehouse_name }}</span>
      </div>
      <div class="meta">
        <span>客户：{{ view.customer_company }}</span>
        <span>收货人：{{ view.receiver }} {{ view.receiver_phone }}</span>
        <span>地址：{{ view.receiver_address }}</span>
      </div>
      <el-table :data="view.lines" border size="small" class="preview-table">
        <el-table-column prop="product_name" label="商品" min-width="140" />
        <el-table-column prop="spec_text" label="规格" width="100" />
        <el-table-column prop="packing_text" label="包装" width="100" />
        <el-table-column prop="unit_name" label="单位" width="70" />
        <el-table-column prop="qty" label="数量" width="70" align="right" />
        <el-table-column label="单价" width="100" align="right">
          <template #default="{ row }">{{ formatCent(row.unit_price_cent) }}</template>
        </el-table-column>
        <el-table-column label="行金额" width="110" align="right">
          <template #default="{ row }">{{ formatCent(row.line_amount_cent) }}</template>
        </el-table-column>
      </el-table>
      <div v-if="!isLastPage && view.continuation_note" class="continuation">
        {{ view.continuation_note }}
      </div>
      <div v-if="isLastPage" class="totals">
        <span v-if="view.goods_amount_cent !== undefined">
          商品合计 {{ formatCent(view.goods_amount_cent) }}
        </span>
        <span v-if="view.discount_cent !== undefined">
          优惠 {{ formatCent(view.discount_cent) }}
        </span>
        <span v-if="view.payable_cent !== undefined">
          应付 {{ formatCent(view.payable_cent) }}
        </span>
        <span v-if="view.paid_cent !== undefined">已付 {{ formatCent(view.paid_cent) }}</span>
        <span v-if="view.receivable_cent !== undefined">
          <strong>本次应收 {{ formatCent(view.receivable_cent) }}</strong>
        </span>
        <span>支付方式：{{ paymentMethodLabel(view.payment_method) }}</span>
      </div>
      <div class="footer">
        <span>打印时间：{{ new Date(view.printed_at).toLocaleString('zh-CN', { hour12: false }) }}</span>
        <span v-if="view.printed">已确认出纸</span>
        <span v-else>尚未确认出纸</span>
      </div>
    </div>
  </div>
</template>

<style scoped>
.preview {
  display: flex;
  flex-direction: column;
  gap: 16px;
}

.sheet {
  border: 1px solid #d1d5db;
  border-radius: 4px;
  padding: 16px;
  background: #fff;
}

.sheet-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin-bottom: 8px;
}

.copy-label {
  font-weight: 600;
  color: #1f2937;
}

.meta {
  display: flex;
  flex-wrap: wrap;
  gap: 12px;
  font-size: 12px;
  color: #374151;
  margin-bottom: 6px;
}

.continuation {
  margin-top: 8px;
  font-size: 12px;
  color: #b45309;
}

.totals {
  display: flex;
  flex-wrap: wrap;
  gap: 16px;
  justify-content: flex-end;
  margin-top: 10px;
  font-size: 13px;
}

.footer {
  display: flex;
  justify-content: space-between;
  margin-top: 8px;
  font-size: 12px;
  color: #6b7280;
}

.hint {
  color: #8a919f;
  font-size: 12px;
  margin-left: 6px;
}

.preview-skeleton {
  padding: 16px;
  border: 1px solid #e5e7eb;
  border-radius: 4px;
}
</style>
