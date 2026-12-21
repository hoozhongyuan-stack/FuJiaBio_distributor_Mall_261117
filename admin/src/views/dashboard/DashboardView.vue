<script setup lang="ts">
/**
 * 工作台（M5-05）：只读聚合摘要。卡片按模块权限裁剪、按订单去重；
 * 成本/毛利按 `cost.view` + 权限组 `can_view_cost` 双条件返回（缺一为 null / 隐藏）。
 */
import { onMounted, ref } from 'vue'
import { ElMessage } from 'element-plus'

import { fetchDashboard } from '@/api/endpoints'
import { ApiError } from '@/api/http'
import type { DashboardSummary } from '@/api/types'
import { formatCent } from '@/utils/money'
import { dashboardYuanText, describeDashboardError, scopeText } from './dashboard'

const loading = ref(false)
const forbidden = ref(false)
const errorMessage = ref('')
const summary = ref<DashboardSummary | null>(null)

async function load(): Promise<void> {
  loading.value = true
  errorMessage.value = ''
  try {
    summary.value = await fetchDashboard()
    forbidden.value = false
  } catch (caught) {
    const text = describeDashboardError(caught)
    errorMessage.value = text
    if (caught instanceof ApiError && caught.status === 403) forbidden.value = true
    ElMessage.error(text)
  } finally {
    loading.value = false
  }
}

onMounted(() => {
  void load()
})
</script>

<template>
  <div class="dashboard-view">
    <el-alert
      v-if="forbidden"
      type="error"
      :closable="false"
      show-icon
      title="无权限访问工作台（仅登录员工可用）"
      data-test="dashboard-forbidden"
      style="margin-bottom: 12px"
    />
    <el-alert
      v-if="errorMessage && !forbidden"
      type="error"
      :closable="false"
      :title="errorMessage"
      data-test="dashboard-error"
      style="margin-bottom: 12px"
    />

    <el-card shadow="never">
      <template #header>
        <div class="card-header">
          <span>工作台（按模块权限裁剪、四维范围与成本双条件；只读）</span>
          <el-button :loading="loading" data-test="dashboard-refresh" @click="load">刷新</el-button>
        </div>
      </template>

      <div v-if="summary" data-test="dashboard-summary">
        <div class="scope" data-test="dashboard-scope">
          数据范围：{{ scopeText(summary.scope) }} · 统计业务日：{{ summary.as_of }}
        </div>

        <div v-if="summary.cards.length > 0" class="cards" data-test="dashboard-cards">
          <el-card
            v-for="card in summary.cards"
            :key="card.key"
            shadow="hover"
            class="metric-card"
            data-test="dashboard-card"
            :data-key="card.key"
          >
            <div class="card-label">{{ card.label }}</div>
            <div class="card-count">{{ card.count }}</div>
          </el-card>
        </div>
        <el-alert
          v-else
          type="info"
          :closable="false"
          title="当前账号无可用的工作台待办模块权限"
          data-test="dashboard-no-cards"
          style="margin-bottom: 12px"
        />

        <el-card v-if="summary.metrics" shadow="never" class="metrics" data-test="dashboard-metrics">
          <template #header>今日经营指标</template>
          <div class="metric-row">
            <span>今日订单数：{{ summary.metrics.today_order_count }}</span>
            <span>今日净收：{{ formatCent(summary.metrics.today_net_received_cent) }} 元</span>
            <span v-if="summary.cost_visible && summary.metrics.today_sale_cost !== null">
              今日销售成本：{{ dashboardYuanText(summary.metrics.today_sale_cost) }} 元
            </span>
            <span v-if="summary.cost_visible && summary.metrics.today_gross_profit !== null">
              今日毛利：{{ dashboardYuanText(summary.metrics.today_gross_profit) }} 元
            </span>
          </div>
          <el-alert
            v-if="!summary.cost_visible"
            type="info"
            :closable="false"
            title="成本字段已隐藏（需同时具备 cost.view 授权与权限组 can_view_cost）"
            data-test="dashboard-cost-hidden"
            style="margin-top: 8px"
          />
        </el-card>
        <el-alert
          v-else
          type="info"
          :closable="false"
          title="无 order.view 权限：不返回今日经营指标"
          data-test="dashboard-no-metrics"
          style="margin-top: 12px"
        />
      </div>
    </el-card>
  </div>
</template>

<style scoped>
.card-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
}

.scope {
  margin-bottom: 12px;
  font-size: 13px;
  color: #4b5563;
}

.cards {
  display: flex;
  flex-wrap: wrap;
  gap: 12px;
  margin-bottom: 12px;
}

.metric-card {
  width: 180px;
}

.card-label {
  font-size: 13px;
  color: #6b7280;
}

.card-count {
  margin-top: 6px;
  font-size: 22px;
  font-weight: 600;
  color: #111827;
}

.metric-row {
  display: flex;
  flex-wrap: wrap;
  gap: 18px;
  font-size: 14px;
  color: #1f2937;
}
</style>
