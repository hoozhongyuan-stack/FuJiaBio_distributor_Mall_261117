<script setup lang="ts">
import { RouterLink } from 'vue-router'
</script>

<template>
  <el-result icon="warning" title="无权访问该页面" sub-title="当前账号缺少页面所需的授权项；如需开通请联系管理员。">
    <template #extra>
      <RouterLink to="/orders">
        <el-button type="primary">返回订单管理</el-button>
      </RouterLink>
    </template>
  </el-result>
</template>
