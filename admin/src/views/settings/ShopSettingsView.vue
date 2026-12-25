<script setup lang="ts">
/**
 * 店铺 / 交易 / 支付设置（B4/S6）：单路由 `/settings/shop`，一页三页签。
 *
 * 后端单端点 `GET/PUT /admin/settings/shop?group=shop|trade|payment`：
 * - 写操作 `Idempotency-Key` 必填 + `confirm=true`；
 * - 每次保存先弹「变更项 old → new」二次确认；
 * - 支付段额外要求输入当前登录密码（`current_password`）；
 * - 支付密钥只写不回显，清除走 `clear: ['wechatpay_api_v3_key']`。
 */
import { computed, onMounted, reactive, ref, watch } from 'vue'
import { ElMessage } from 'element-plus'

import { ApiError, newIdempotencyKey } from '@/api/http'
import { fetchShopSettings, updateShopSettings } from '@/api/settings'
import type {
  ShopSettingsGroup,
  ShopSettingsPayment,
  ShopSettingsShop,
  ShopSettingsTrade,
  UpdateShopSettingsPayload,
} from '@/api/settings'
import ChangeConfirmDialog from '@/components/ChangeConfirmDialog.vue'
import ErrorState from '@/components/ErrorState.vue'
import PageHeader from '@/components/layout/PageHeader.vue'
import { useQueryTab } from '@/composables/useQueryTab'
import type { ChangeItem } from '@/utils/changes'
import { errorSummary, humanizeReason, technicalDetail } from '@/utils/errors'
import { formatDateTime } from '@/views/customers/customers'
import {
  buildPaymentUpdate,
  paymentFormFrom,
  secretStatusText,
  shopChanges,
  shopFormFrom,
  shopPayload,
  tradeChanges,
  tradeFormFrom,
  validateTradeForm,
} from './settings'
import type { PaymentForm, ShopForm, TradeForm } from './settings'

const activeTab = useQueryTab<ShopSettingsGroup>(['shop', 'trade', 'payment'], 'shop')

const TAB_TITLES: Record<ShopSettingsGroup, string> = {
  shop: '店铺信息',
  trade: '交易设置',
  payment: '支付设置',
}

const pageTitle = computed(() => TAB_TITLES[activeTab.value])

const loading = ref(false)
const forbidden = ref(false)
const error = ref<ApiError | null>(null)
const updatedAt = ref('')
const fieldErrors = reactive<Record<string, string>>({})

const shopOriginal = ref<ShopSettingsShop | null>(null)
const shopForm = reactive<ShopForm>({
  shop_name: '',
  service_phone: '',
  service_note: '',
  logo_key: '',
  address: '',
  business_hours: '',
  notice: '',
})

const tradeOriginal = ref<ShopSettingsTrade | null>(null)
const tradeForm = reactive<TradeForm>({
  minOrderYuan: '0',
  payTimeoutMinutes: '30',
  afterSaleDays: '7',
  autoConfirmDays: '7',
  codReminderDays: '1',
})

const paymentOriginal = ref<ShopSettingsPayment | null>(null)
const paymentForm = reactive<PaymentForm>({
  cod_enabled: false,
  online_pay_enabled: false,
  wechat_mch_id: '',
  notify_url: '',
  newSecret: '',
  clearSecret: false,
})

const paymentKeyStatus = computed(() =>
  paymentOriginal.value
    ? secretStatusText(
        paymentOriginal.value.wechatpay_api_v3_key_configured,
        paymentOriginal.value.wechatpay_api_v3_key_masked,
      )
    : '未配置',
)

function clearFieldErrors(): void {
  for (const key of Object.keys(fieldErrors)) delete fieldErrors[key]
}

function errorText(caught: ApiError): string {
  if (caught.status === 403) return '当前账号无权修改设置，请联系管理员开通权限'
  if (caught.status === 429) return '操作过于频繁，请稍后再试'
  return errorSummary(caught)
}

async function load(): Promise<void> {
  loading.value = true
  error.value = null
  forbidden.value = false
  clearFieldErrors()
  try {
    if (activeTab.value === 'shop') {
      const res = await fetchShopSettings('shop')
      shopOriginal.value = res.values
      Object.assign(shopForm, shopFormFrom(res.values))
      updatedAt.value = res.updated_at
    } else if (activeTab.value === 'trade') {
      const res = await fetchShopSettings('trade')
      tradeOriginal.value = res.values
      Object.assign(tradeForm, tradeFormFrom(res.values))
      updatedAt.value = res.updated_at
    } else {
      const res = await fetchShopSettings('payment')
      paymentOriginal.value = res.values
      Object.assign(paymentForm, paymentFormFrom(res.values))
      updatedAt.value = res.updated_at
    }
  } catch (caught) {
    if (caught instanceof ApiError) {
      if (caught.status === 403) forbidden.value = true
      else error.value = caught
      return
    }
    throw caught
  } finally {
    loading.value = false
  }
}

// ---------------------------------------------------------------- 二次确认

const confirmVisible = ref(false)
const confirmTitle = ref('')
const confirmChanges = ref<ChangeItem[]>([])
const confirmNote = ref('')
const confirmError = ref('')
const confirmDetail = ref('')
const confirmSaving = ref(false)
const currentPassword = ref('')
const pendingGroup = ref<ShopSettingsGroup | null>(null)
const pendingPayload = ref<UpdateShopSettingsPayload | null>(null)

function openConfirm(
  group: ShopSettingsGroup,
  changes: ChangeItem[],
  note: string,
  payload?: UpdateShopSettingsPayload,
): void {
  pendingGroup.value = group
  confirmTitle.value = `确认保存${TAB_TITLES[group]}`
  confirmChanges.value = changes
  confirmNote.value = note
  confirmError.value = ''
  confirmDetail.value = ''
  currentPassword.value = ''
  pendingPayload.value = payload ?? null
  confirmVisible.value = true
}

function saveShop(): void {
  clearFieldErrors()
  const before = shopOriginal.value
  if (!before) return
  const changes = shopChanges(before, shopForm)
  if (changes.length === 0) {
    ElMessage.warning('没有需要保存的变更')
    return
  }
  openConfirm(
    'shop',
    changes,
    '保存后立即生效并写入 settings.updated 审计（含变更前后快照）。',
    {
      group: 'shop',
      values: { ...shopPayload(shopForm) },
      confirm: true,
    },
  )
}

function saveTrade(): void {
  clearFieldErrors()
  const before = tradeOriginal.value
  if (!before) return
  const validation = validateTradeForm(tradeForm)
  if (!validation.payload) {
    Object.assign(fieldErrors, validation.errors)
    ElMessage.warning('请检查交易设置填写')
    return
  }
  const changes = tradeChanges(before, tradeForm)
  if (changes.length === 0) {
    ElMessage.warning('没有需要保存的变更')
    return
  }
  openConfirm(
    'trade',
    changes,
    '关单时长只对新单生效：既有待付款订单的支付截止时间按下单快照保持不变。',
    {
      group: 'trade',
      values: { ...validation.payload },
      confirm: true,
    },
  )
}

function savePayment(): void {
  clearFieldErrors()
  const before = paymentOriginal.value
  if (!before) return
  const built = buildPaymentUpdate(before, paymentForm)
  if (Object.keys(built.errors).length > 0 || !built.payload) {
    Object.assign(fieldErrors, built.errors)
    if (built.errors.values) ElMessage.warning(built.errors.values)
    return
  }
  openConfirm(
    'payment',
    built.changes,
    '支付段保存需输入当前登录密码二次确认；密钥只写不回显，清除后需重新录入。',
    built.payload,
  )
}

async function confirmSave(): Promise<void> {
  const group = pendingGroup.value
  const payload = pendingPayload.value
  if (!group || !payload) return
  confirmError.value = ''
  if (group === 'payment' && !currentPassword.value.trim()) {
    confirmError.value = '请输入当前登录密码后再确认保存'
    return
  }
  confirmSaving.value = true
  confirmDetail.value = ''
  try {
    const body: UpdateShopSettingsPayload =
      group === 'payment'
        ? { ...payload, current_password: currentPassword.value }
        : payload
    const res = await updateShopSettings(body, newIdempotencyKey(`settings-${group}`))
    if (group === 'shop') {
      shopOriginal.value = res.values as ShopSettingsShop
      Object.assign(shopForm, shopFormFrom(res.values as ShopSettingsShop))
    } else if (group === 'trade') {
      tradeOriginal.value = res.values as ShopSettingsTrade
      Object.assign(tradeForm, tradeFormFrom(res.values as ShopSettingsTrade))
    } else {
      paymentOriginal.value = res.values as ShopSettingsPayment
      Object.assign(paymentForm, paymentFormFrom(res.values as ShopSettingsPayment))
    }
    updatedAt.value = res.updated_at
    currentPassword.value = ''
    confirmVisible.value = false
    ElMessage.success(`${TAB_TITLES[group]}已保存`)
  } catch (caught) {
    if (caught instanceof ApiError) {
      if (caught.status === 422) {
        for (const item of caught.details) fieldErrors[item.field] = humanizeReason(item.reason)
      }
      confirmError.value = errorText(caught)
      confirmDetail.value = technicalDetail(caught)
      return
    }
    throw caught
  } finally {
    confirmSaving.value = false
  }
}

watch(activeTab, () => {
  void load()
})

onMounted(() => {
  void load()
})
</script>

<template>
  <div class="shop-settings-view">
    <PageHeader
      :title="pageTitle"
      description="店铺 / 交易 / 支付设置（单端点按 group 读取与写入）"
    />

    <el-alert
      v-if="updatedAt"
      type="info"
      :closable="false"
      show-icon
      :title="`最近更新：${formatDateTime(updatedAt)}`"
      class="updated-at"
    />

    <el-alert
      v-if="forbidden"
      type="error"
      :closable="false"
      show-icon
      title="当前账号无权访问或修改设置"
    >
      请联系管理员确认是否已开通设置维护权限。
    </el-alert>
    <ErrorState
      v-else-if="error"
      title="设置加载失败"
      :error="error"
      @retry="load"
    />

    <el-card v-else shadow="never" class="list-card" v-loading="loading">
      <!-- 店铺信息 -->
      <template v-if="activeTab === 'shop'">
        <div class="blockhead">
          <span class="blockhead__title">店铺信息</span>
          <span class="blockhead__hint">展示给客户的小程序店铺资料</span>
        </div>
        <el-form label-width="140px" class="settings-form">
          <el-form-item label="店铺名称" :error="fieldErrors.shop_name">
            <el-input v-model="shopForm.shop_name" maxlength="100" data-test="shop-name" />
          </el-form-item>
          <el-form-item label="客服电话" :error="fieldErrors.service_phone">
            <el-input v-model="shopForm.service_phone" maxlength="30" data-test="shop-phone" />
          </el-form-item>
          <el-form-item label="服务说明" :error="fieldErrors.service_note">
            <el-input
              v-model="shopForm.service_note"
              type="textarea"
              :rows="2"
              maxlength="500"
              data-test="shop-service-note"
            />
          </el-form-item>
          <el-form-item label="Logo 文件键" :error="fieldErrors.logo_key">
            <el-input
              v-model="shopForm.logo_key"
              maxlength="255"
              placeholder="留空或 /api/v1/files/<正整数>"
              data-test="shop-logo-key"
            />
          </el-form-item>
          <el-form-item label="店铺地址" :error="fieldErrors.address">
            <el-input v-model="shopForm.address" maxlength="200" data-test="shop-address" />
          </el-form-item>
          <el-form-item label="营业时间" :error="fieldErrors.business_hours">
            <el-input
              v-model="shopForm.business_hours"
              maxlength="100"
              data-test="shop-business-hours"
            />
          </el-form-item>
          <el-form-item label="店铺公告" :error="fieldErrors.notice">
            <el-input
              v-model="shopForm.notice"
              type="textarea"
              :rows="3"
              maxlength="1000"
              data-test="shop-notice"
            />
          </el-form-item>
          <el-form-item>
            <el-button type="primary" data-test="settings-save-shop" @click="saveShop">
              保存店铺信息
            </el-button>
          </el-form-item>
        </el-form>
      </template>

      <!-- 交易设置 -->
      <template v-else-if="activeTab === 'trade'">
        <div class="blockhead">
          <span class="blockhead__title">交易设置</span>
          <span class="blockhead__hint">关单时长只对新单生效</span>
        </div>
        <el-alert
          type="warning"
          :closable="false"
          show-icon
          title="修改关单时长只影响此后新单；既有待付款订单的支付截止时间按下单快照保持不变。"
          class="section-alert"
        />
        <el-form label-width="160px" class="settings-form">
          <el-form-item label="起送金额（元）" :error="fieldErrors.min_order_cent">
            <el-input
              v-model="tradeForm.minOrderYuan"
              placeholder="例如 0.00（0 表示不限）"
              style="width: 220px"
              data-test="trade-min-order"
            />
          </el-form-item>
          <el-form-item label="关单时长（分钟）" :error="fieldErrors.pay_timeout_minutes">
            <el-input
              v-model="tradeForm.payTimeoutMinutes"
              style="width: 220px"
              data-test="trade-pay-timeout"
            />
          </el-form-item>
          <el-form-item label="售后期（天）" :error="fieldErrors.after_sale_days">
            <el-input
              v-model="tradeForm.afterSaleDays"
              style="width: 220px"
              data-test="trade-after-sale"
            />
          </el-form-item>
          <el-form-item label="自动确认收货（天）" :error="fieldErrors.auto_confirm_days">
            <el-input
              v-model="tradeForm.autoConfirmDays"
              style="width: 220px"
              data-test="trade-auto-confirm"
            />
          </el-form-item>
          <el-form-item label="代收未出库提醒（天）" :error="fieldErrors.cod_reminder_days">
            <el-input
              v-model="tradeForm.codReminderDays"
              style="width: 220px"
              data-test="trade-cod-reminder"
            />
          </el-form-item>
          <el-form-item>
            <el-button type="primary" data-test="settings-save-trade" @click="saveTrade">
              保存交易设置
            </el-button>
          </el-form-item>
        </el-form>
      </template>

      <!-- 支付设置 -->
      <template v-else>
        <div class="blockhead">
          <span class="blockhead__title">支付设置</span>
          <span class="blockhead__hint">密钥只写不回显</span>
        </div>
        <el-alert
          type="info"
          :closable="false"
          show-icon
          title="本页仅保存支付参数；支付渠道消费与回调联调不在本页校验范围。"
          class="section-alert"
        />
        <el-form label-width="180px" class="settings-form">
          <el-form-item label="货到付款">
            <el-checkbox v-model="paymentForm.cod_enabled" data-test="payment-cod">
              开启货到付款
            </el-checkbox>
          </el-form-item>
          <el-form-item label="在线支付开关">
            <el-checkbox v-model="paymentForm.online_pay_enabled" data-test="payment-online">
              开启在线支付
            </el-checkbox>
          </el-form-item>
          <el-form-item label="微信支付商户号" :error="fieldErrors.wechat_mch_id">
            <el-input
              v-model="paymentForm.wechat_mch_id"
              maxlength="64"
              data-test="payment-mch-id"
            />
          </el-form-item>
          <el-form-item label="支付/退款回调地址" :error="fieldErrors.notify_url">
            <el-input
              v-model="paymentForm.notify_url"
              maxlength="500"
              placeholder="仅允许 https:// 公网地址"
              data-test="payment-notify-url"
            />
          </el-form-item>
          <el-form-item label="支付 API v3 密钥">
            <div class="secret-box">
              <div class="secret-status" data-test="payment-key-status">
                当前状态：{{ paymentKeyStatus }}
              </div>
              <el-input
                v-model="paymentForm.newSecret"
                type="password"
                placeholder="重新录入（只写不回显；留空表示不修改）"
                data-test="payment-new-secret"
              />
              <el-checkbox v-model="paymentForm.clearSecret" data-test="payment-clear-secret">
                清除已配置的支付密钥（与重新录入不能同时勾选）
              </el-checkbox>
            </div>
          </el-form-item>
          <el-alert
            v-if="fieldErrors.clear || fieldErrors.values"
            type="warning"
            :closable="false"
            show-icon
            :title="fieldErrors.clear || fieldErrors.values"
            class="section-alert"
          />
          <el-form-item>
            <el-button type="primary" data-test="settings-save-payment" @click="savePayment">
              保存支付设置
            </el-button>
          </el-form-item>
        </el-form>
      </template>
    </el-card>

    <ChangeConfirmDialog
      v-model="confirmVisible"
      :title="confirmTitle"
      :changes="confirmChanges"
      :loading="confirmSaving"
      :error="confirmError"
      :error-detail="confirmDetail"
      :note="confirmNote"
      confirm-text="确认保存"
      @confirm="confirmSave"
    >
      <el-form
        v-if="pendingGroup === 'payment'"
        label-width="120px"
        class="password-form"
        @submit.prevent
      >
        <el-form-item label="当前登录密码" required>
          <el-input
            v-model="currentPassword"
            type="password"
            show-password
            placeholder="支付设置段保存需校验当前登录密码"
            data-test="payment-current-password"
          />
        </el-form-item>
      </el-form>
    </ChangeConfirmDialog>
  </div>
</template>

<style scoped>
.shop-settings-view {
  display: flex;
  flex-direction: column;
  gap: var(--layout-section-gap);
}

.updated-at {
  margin-bottom: calc(-1 * var(--space-2));
}

.settings-form {
  padding: var(--space-3) var(--space-2);
  max-width: 760px;
}

.section-alert {
  margin: 0 var(--space-5) var(--space-3);
}

.secret-box {
  display: flex;
  flex-direction: column;
  gap: var(--space-2);
  width: 100%;
}

.secret-status {
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.password-form {
  margin-top: var(--space-3);
}
</style>
