<script setup lang="ts">
import { ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { ElMessage } from 'element-plus'
import type { FormInstance, FormRules } from 'element-plus'

import { loginStaff } from '@/api/endpoints'
import { ApiError, setToken } from '@/api/http'
import { loadSession } from '@/stores/session'

const route = useRoute()
const router = useRouter()

const formRef = ref<FormInstance>()
const submitting = ref(false)
const form = ref({ loginName: '', password: '' })

const rules: FormRules = {
  loginName: [{ required: true, message: '请输入账号', trigger: 'blur' }],
  password: [{ required: true, message: '请输入口令', trigger: 'blur' }],
}

async function onSubmit(): Promise<void> {
  if (!formRef.value) return
  const valid = await formRef.value.validate().catch(() => false)
  if (!valid) return

  submitting.value = true
  try {
    const result = await loginStaff(form.value.loginName, form.value.password)
    setToken(result.token)
    await loadSession(true)
    const redirect = typeof route.query.redirect === 'string' ? route.query.redirect : '/orders'
    await router.replace(redirect)
  } catch (error) {
    if (error instanceof ApiError) {
      // 口令错误只提示，不回显账号是否存在；tracking 号用于对日志。
      ElMessage.error(
        `${error.message}（${error.code}${error.requestId ? ` / ${error.requestId}` : ''}）`,
      )
    } else {
      ElMessage.error('网络异常，请稍后重试')
    }
  } finally {
    submitting.value = false
  }
}
</script>

<template>
  <div class="login-page">
    <el-card class="login-card" shadow="never">
      <h1 class="title">订货后台</h1>
      <p class="subtitle">账号 + 口令登录</p>

      <el-form
        ref="formRef"
        :model="form"
        :rules="rules"
        label-position="top"
        @submit.prevent="onSubmit"
      >
        <el-form-item label="账号" prop="loginName">
          <el-input v-model="form.loginName" autocomplete="username" />
        </el-form-item>
        <el-form-item label="口令" prop="password">
          <el-input
            v-model="form.password"
            type="password"
            show-password
            autocomplete="current-password"
          />
        </el-form-item>
        <el-button
          class="submit"
          type="primary"
          native-type="submit"
          :loading="submitting"
        >
          登录
        </el-button>
      </el-form>
    </el-card>
  </div>
</template>

<style scoped>
.login-page {
  display: flex;
  align-items: center;
  justify-content: center;
  height: 100%;
}

.login-card {
  width: 360px;
  padding: 8px 12px 20px;
}

.title {
  margin: 8px 0 4px;
  font-size: 20px;
}

.subtitle {
  margin: 0 0 20px;
  color: #8a919f;
  font-size: 12px;
}

.submit {
  width: 100%;
}
</style>
