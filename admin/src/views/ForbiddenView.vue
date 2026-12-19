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
  <el-result icon="warning" title="无权访问该页面" sub-title="当前账号缺少页面所需的授权项；如需开通请联系管理员。">
    <template #extra>
      <div v-if="requestId" class="request-id">
        <span>request_id：{{ requestId }}</span>
        <el-button link type="primary" size="small" @click="copyRequestId">复制</el-button>
      </div>
      <RouterLink to="/orders">
        <el-button type="primary">返回订单管理</el-button>
      </RouterLink>
    </template>
  </el-result>
</template>

<style scoped>
.request-id {
  display: flex;
  gap: 8px;
  align-items: center;
  justify-content: center;
  margin-bottom: 16px;
  color: #6b7280;
  font-size: 12px;
}
</style>
