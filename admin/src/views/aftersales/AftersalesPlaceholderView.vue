<script setup lang="ts">
/**
 * 售后审核占位页（M4 未上线）：只注册路由守卫与空态，不发任何请求。
 */
</script>

<template>
  <el-card shadow="never">
    <template #header><span>售后审核</span></template>
    <el-empty description="M4 未上线：售后申请与审核将在后续里程碑开放">
      <el-tag type="info" disable-transitions>即将开放</el-tag>
    </el-empty>
  </el-card>
</template>
