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
    <div class="page-head">
      <div>
        <h1 class="page-title">工作台</h1>
        <p class="page-desc">按模块权限裁剪、四维范围与成本双条件；只读</p>
      </div>
      <div class="page-actions">
        <el-button :loading="loading" data-test="dashboard-refresh" @click="load">刷新</el-button>
      </div>
    </div>

    <el-alert
      v-if="forbidden"
      type="error"
      :closable="false"
      show-icon
      title="无权限访问工作台（仅登录员工可用）"
      data-test="dashboard-forbidden"
    />
    <el-alert
      v-if="errorMessage && !forbidden && summary"
      type="error"
      :closable="false"
      show-icon
      :title="errorMessage"
      data-test="dashboard-error"
    >
      <div class="error-actions">
        <el-button link type="primary" :loading="loading" @click="load">重新加载</el-button>
      </div>
    </el-alert>
    <el-empty v-else-if="errorMessage && !forbidden && !summary">
      <template #description>
        <p>内容没加载出来</p>
        <p class="el-empty__desc">{{ errorMessage }}</p>
      </template>
      <el-button type="primary" :loading="loading" @click="load">重新加载</el-button>
    </el-empty>

    <div
      v-if="loading && !summary && !errorMessage && !forbidden"
      class="summary"
    >
      <div class="skeleton-scope">
        <span class="skeleton skeleton-line-sm" />
      </div>
      <div class="cards">
        <div v-for="n in 4" :key="n" class="metric-card skeleton-metric">
          <span class="skeleton skeleton-label" />
          <span class="skeleton skeleton-count" />
        </div>
      </div>
    </div>

    <div v-if="summary" class="summary" data-test="dashboard-summary">
      <div class="scope" data-test="dashboard-scope">
        数据范围：{{ scopeText(summary.scope) }} · 统计业务日：{{ summary.as_of }}
      </div>

      <div v-if="summary.cards.length > 0" class="cards" data-test="dashboard-cards">
        <el-card
          v-for="card in summary.cards"
          :key="card.key"
          shadow="never"
          class="metric-card"
          data-test="dashboard-card"
          :data-key="card.key"
        >
          <div class="card-label">{{ card.label }}</div>
          <div class="card-count num">{{ card.count }}</div>
        </el-card>
      </div>
      <el-empty v-else data-test="dashboard-no-cards">
        <template #description>
          <p>当前账号无可用的工作台待办模块权限</p>
          <p class="el-empty__desc">如需开通待办模块权限，请联系管理员</p>
        </template>
        <el-button type="primary" :loading="loading" @click="load">刷新</el-button>
      </el-empty>

      <el-card v-if="summary.metrics" shadow="never" class="metrics" data-test="dashboard-metrics">
        <template #header>今日经营指标</template>
        <div class="metric-row">
          <span>今日订单数：<span class="num">{{ summary.metrics.today_order_count }}</span></span>
          <span>今日净收：<span class="num">{{ formatCent(summary.metrics.today_net_received_cent) }}</span> 元</span>
          <span v-if="summary.cost_visible && summary.metrics.today_sale_cost !== null">
            今日销售成本：<span class="num">{{ dashboardYuanText(summary.metrics.today_sale_cost) }}</span> 元
          </span>
          <span v-if="summary.cost_visible && summary.metrics.today_gross_profit !== null">
            今日毛利：<span class="num">{{ dashboardYuanText(summary.metrics.today_gross_profit) }}</span> 元
          </span>
        </div>
        <el-alert
          v-if="!summary.cost_visible"
          type="info"
          :closable="false"
          title="成本字段已隐藏（需同时具备 cost.view 授权与权限组 can_view_cost）"
          data-test="dashboard-cost-hidden"
          class="metrics-alert"
        />
      </el-card>
      <el-alert
        v-else
        type="info"
        :closable="false"
        title="无 order.view 权限：不返回今日经营指标"
        data-test="dashboard-no-metrics"
      />
    </div>
  </div>
</template>

<style scoped>
.dashboard-view {
  display: flex;
  flex-direction: column;
  gap: var(--layout-section-gap);
}

.summary {
  display: flex;
  flex-direction: column;
  gap: 16px;
}

.scope {
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.cards {
  display: grid;
  grid-template-columns: repeat(4, minmax(0, 1fr));
  gap: var(--layout-grid-gap);
}

.metric-card {
  min-width: 0;
}

.card-label {
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.card-count {
  margin-top: 8px;
  color: var(--color-text-primary);
  font-size: var(--font-metric-size);
  font-weight: var(--font-metric-weight);
  line-height: var(--font-metric-line-height);
}

.metrics-alert {
  margin-top: 8px;
}

.error-actions {
  margin-top: 4px;
}

.metric-row {
  display: flex;
  flex-wrap: wrap;
  gap: 16px 24px;
  color: var(--color-text-primary);
  font-size: var(--font-body-size);
  line-height: var(--font-body-line-height);
}

.skeleton-scope {
  margin-bottom: 0;
}

.skeleton-line-sm {
  display: block;
  width: 280px;
  height: 14px;
}

.skeleton-metric {
  display: flex;
  flex-direction: column;
  gap: 8px;
  height: 100px;
  box-sizing: border-box;
  padding: var(--layout-card-padding);
  background: var(--color-bg-container);
  border: 1px solid var(--color-border-default);
  border-radius: var(--radius-card);
}

.skeleton-label {
  display: block;
  width: 48%;
  height: 18px;
}

.skeleton-count {
  display: block;
  width: 64%;
  height: 32px;
}

@media (max-width: 1100px) {
  .cards {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
}
</style>
