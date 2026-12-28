<script setup lang="ts">
import { computed } from 'vue'
import { RouterLink, useRoute } from 'vue-router'
import { ElMessage } from 'element-plus'

const route = useRoute()

/** 后端 403 信封里的 `request_id`，由跳转方带在 query 上；路由守卫拦截时为空。 */
const requestId = computed(() => {
  const value = route.query.request_id
  return typeof value === 'string' ? value : ''
})

async function copyRequestId(): Promise<void> {
  try {
    await navigator.clipboard.writeText(requestId.value)
    ElMessage.success('request_id 已复制')
  } catch {
    ElMessage.warning(`复制失败，请手工记录：${requestId.value}`)
  }
}
</script>

<template>
  <div class="forbidden-page">
    <el-card class="forbidden-card" shadow="never">
      <el-empty>
        <template #description>
          <p>无权访问该页面</p>
          <p class="el-empty__desc">当前账号缺少页面所需的授权项；如需开通请联系管理员。</p>
        </template>
        <div class="forbidden-actions">
          <div v-if="requestId" class="request-id">
            <span>request_id：{{ requestId }}</span>
            <el-button link type="primary" size="small" @click="copyRequestId">复制</el-button>
          </div>
          <div class="action-row">
            <RouterLink to="/dashboard">
              <el-button type="primary">回到工作台</el-button>
            </RouterLink>
            <RouterLink to="/orders" class="secondary-link">返回订单管理</RouterLink>
          </div>
        </div>
      </el-empty>
    </el-card>
  </div>
</template>

<style scoped>
.forbidden-page {
  display: flex;
  align-items: center;
  justify-content: center;
  min-height: calc(100vh - 112px);
  box-sizing: border-box;
}

.forbidden-card {
  width: min(560px, 100%);
}


.forbidden-actions {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 16px;
}

.request-id {
  display: flex;
  gap: 8px;
  align-items: center;
  justify-content: center;
  color: var(--color-text-tertiary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.action-row {
  display: flex;
  align-items: center;
  gap: 16px;
  flex-wrap: wrap;
  justify-content: center;
}

.secondary-link {
  color: var(--color-text-link);
  font-size: var(--font-body-size);
  line-height: var(--font-body-line-height);
  text-decoration: none;
}

.secondary-link:hover {
  color: var(--color-text-link-hover);
}
</style>
