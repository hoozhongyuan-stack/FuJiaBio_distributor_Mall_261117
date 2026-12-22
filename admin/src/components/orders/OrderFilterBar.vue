<script setup lang="ts">
import { computed } from 'vue'

import type { OrderFilters } from '@/views/orders/filters'
import { emptyFilters } from '@/views/orders/filters'

/**
 * 订单筛选条：字段与 `GET /admin/orders` 一一对应。
 * 组件只收集条件，命中「查询」时由父组件写 URL 并重新请求。
 */
const model = defineModel<OrderFilters>({ required: true })
const props = defineProps<{ loading: boolean }>()
const emit = defineEmits<{ search: []; reset: [] }>()

const statusOptions = [
  { value: 'pending_payment', label: '待付款' },
  { value: 'pending_print', label: '待打印' },
  { value: 'pending_outbound', label: '待出库' },
  { value: 'pending_assign', label: '待派单' },
  { value: 'pending_grab', label: '待抢单' },
  { value: 'pending_delivery', label: '待配送' },
  { value: 'delivering', label: '配送中' },
  { value: 'completed', label: '已完成' },
  { value: 'cancelled', label: '已取消' },
  { value: 'closed', label: '已关闭' },
]

const paymentOptions = [
  { value: 'online', label: '在线支付' },
  { value: 'cod', label: '货到付款' },
]

const printStatusOptions = [
  { value: 'pending', label: '未打印' },
  { value: 'printed', label: '已打印' },
  { value: 'failed', label: '失败' },
  { value: 'reprint', label: '补打' },
  { value: 'void', label: '已作废' },
]

const dateRange = computed<string[]>({
  get: () => model.value.dateRange,
  set: (value) => {
    model.value.dateRange = value ?? []
  },
})

function onReset(): void {
  model.value = emptyFilters()
  emit('reset')
}
</script>

<template>
  <el-form :model="model" inline class="filter-bar" label-width="72px">
    <el-form-item label="订单号">
      <el-input v-model="model.orderNo" clearable placeholder="精确匹配" style="width: 170px" />
    </el-form-item>
    <el-form-item label="下单日期">
      <el-date-picker
        v-model="dateRange"
        type="daterange"
        value-format="YYYY-MM-DD"
        start-placeholder="开始"
        end-placeholder="结束"
        style="width: 240px"
      />
    </el-form-item>
    <el-form-item label="公司">
      <el-input v-model="model.company" clearable placeholder="公司名" style="width: 150px" />
    </el-form-item>
    <el-form-item label="手机号">
      <el-input v-model="model.phone" clearable placeholder="下单人手机号" style="width: 150px" />
    </el-form-item>
    <el-form-item label="业务员">
      <el-input v-model="model.salespersonId" clearable placeholder="身份 id" style="width: 110px" />
    </el-form-item>
    <el-form-item label="仓库">
      <el-input v-model="model.warehouseId" clearable placeholder="仓库 id" style="width: 110px" />
    </el-form-item>
    <el-form-item label="支付方式">
      <el-select v-model="model.paymentMethod" clearable placeholder="全部" style="width: 120px">
        <el-option v-for="item in paymentOptions" :key="item.value" :label="item.label" :value="item.value" />
      </el-select>
    </el-form-item>
    <el-form-item label="状态">
      <el-select v-model="model.status" clearable placeholder="全部" style="width: 120px">
        <el-option v-for="item in statusOptions" :key="item.value" :label="item.label" :value="item.value" />
      </el-select>
    </el-form-item>
    <el-form-item label="打印状态">
      <el-select v-model="model.printStatus" clearable placeholder="全部" style="width: 120px">
        <el-option
          v-for="item in printStatusOptions"
          :key="item.value"
          :label="item.label"
          :value="item.value"
        />
      </el-select>
    </el-form-item>
    <el-form-item label="COD 超期">
      <el-switch v-model="model.codOverdue" />
    </el-form-item>
    <el-form-item>
      <el-button type="primary" :loading="props.loading" @click="emit('search')">查询</el-button>
      <el-button @click="onReset">清空筛选</el-button>
    </el-form-item>
  </el-form>
</template>

<style scoped>
.filter-bar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  min-height: var(--table-toolbar-height);
  box-sizing: border-box;
  padding: 12px var(--layout-card-padding);
  background: var(--color-bg-container);
  border: 1px solid var(--color-border-default);
  border-radius: var(--radius-card);
  margin-bottom: 0;
}

.filter-bar :deep(.el-form-item) {
  margin-bottom: 8px;
}
</style>
