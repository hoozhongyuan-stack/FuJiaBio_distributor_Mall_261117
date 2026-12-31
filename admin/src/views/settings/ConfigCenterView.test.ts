import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus, { ElMessage } from 'element-plus'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import type {
  CapabilityView,
  DraftDetailView,
  DraftView,
  GroupRevisionItem,
  GroupRevisionListView,
  SettingsStateView,
} from '@/api/settings'

const session = vi.hoisted(() => ({
  permissions: ['settings.manage', 'settings.credentials.manage'],
}))

const api = vi.hoisted(() => ({
  fetchSettingsState: vi.fn(),
  fetchSettingsCapabilities: vi.fn(),
  fetchSettingsDraft: vi.fn(),
  fetchSettingsGroupRevisions: vi.fn(),
  saveSettingsDraft: vi.fn(),
  publishSettings: vi.fn(),
  discardSettingsDraft: vi.fn(),
  rollbackSettingsDraft: vi.fn(),
  revertSettingsToEnv: vi.fn(),
  reloadSettingsSnapshot: vi.fn(),
}))

const auditApi = vi.hoisted(() => ({
  fetchAuditLogs: vi.fn(),
  fetchAuditLog: vi.fn(),
}))

vi.mock('@/stores/session', () => ({
  hasPermission: (code: string) => session.permissions.includes(code),
}))
vi.mock('@/api/settings', () => api)
vi.mock('@/api/endpoints', () => auditApi)
vi.mock('element-plus', async (importOriginal) => {
  const actual = await importOriginal<typeof import('element-plus')>()
  return {
    ...actual,
    ElMessage: { success: vi.fn(), warning: vi.fn(), error: vi.fn(), info: vi.fn() },
  }
})

import ConfigCenterView from './ConfigCenterView.vue'

const PUBLIC_PEM =
  '-----BEGIN PUBLIC KEY-----\nMIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8A\n-----END PUBLIC KEY-----'

function baseState(): SettingsStateView {
  return {
    config_version: 7,
    payment_source_mode: 'db',
    fence_mode: 'off',
    environment: 'development',
    required_attestations: ['trial_warning_confirmed'],
    sun_code: { sun_code_width: 430, line_color: '#000000', is_hyaline: false, env_version: 'release' },
    groups: [
      { group: 'payment', active_revision: 2, draft_revision: 3, draft_dirty: true, last_published_config_version: 7 },
      { group: 'miniprogram', active_revision: 1, draft_revision: 1, draft_dirty: false, last_published_config_version: 7 },
      { group: 'sun_code', active_revision: 1, draft_revision: 1, draft_dirty: false, last_published_config_version: 6 },
      { group: 'map', active_revision: 0, draft_revision: 0, draft_dirty: false, last_published_config_version: null },
    ],
    shop: {
      shop_name: '青屿订货',
      service_phone: '400-000-0000',
      service_note: '',
      logo_key: '',
      address: '',
      business_hours: '',
      notice: '',
    },
    trade: {
      min_order_cent: 0,
      pay_timeout_minutes: 30,
      after_sale_days: 7,
      auto_confirm_days: 7,
      cod_reminder_days: 1,
    },
    miniprogram: {
      app_id: 'wx1234567890abcdef',
      app_secret_state: { field: 'app_secret', configured: true, masked_tail: '****abcd' },
    },
    map: {
      amap_key_state: { field: 'amap_key', configured: true, masked_tail: '****amap' },
      amap_security_code_state: { field: 'amap_security_code', configured: false },
    },
    payment: {
      wechat_mch_id: '1900000001',
      wechat_pay_app_id: 'wx1234567890abcdef',
      effective_appid: 'wx1234567890abcdef',
      wechat_mch_serial_no: 'SERIAL123456',
      notify_url: 'https://pay.example.com/api/v1/callbacks/wechatpay/order',
      refund_notify_url: '',
      online_pay_enabled: true,
      identity_locked: true,
      locked_mch_id: '1900000001',
      locked_effective_appid: 'wx1234567890abcdef',
      key_states: [
        { field: 'api_v3_key', configured: true, masked_tail: '****v3xx', fingerprint_sha256: 'a'.repeat(64) },
        { field: 'mch_private_key', configured: false },
      ],
      platform_keys: [
        {
          key_id: 'PK-1',
          status: 'active',
          public_key_pem: PUBLIC_PEM,
          not_before: '2026-12-01T00:00:00Z',
          retired_after: null,
          fingerprint: 'c'.repeat(64),
        },
      ],
      apiv3_previous_expires_at: null,
    },
  }
}

function baseCaps(): CapabilityView {
  return {
    config_version: 7,
    source_mode: 'db',
    environment: 'development',
    required_attestations: ['trial_warning_confirmed'],
    capabilities: { wechat_login_v4a_ready: true, sun_code_ready: true, payment_ready: true },
    callback_urls: {
      order: 'https://pay.example.com/api/v1/callbacks/wechatpay/order',
      refund: 'https://pay.example.com/api/v1/callbacks/wechatpay/refund',
    },
    sun_code_ttl_seconds: 2592000,
  }
}

const activePaymentValues = {
  wechat_mch_id: '1900000001',
  wechat_pay_app_id: 'wx1234567890abcdef',
  wechat_mch_serial_no: 'SERIAL123456',
  notify_url: 'https://pay.example.com/api/v1/callbacks/wechatpay/order',
  refund_notify_url: '',
  online_pay_enabled: true,
  platform_keys: [{ key_id: 'PK-1', public_key_pem: PUBLIC_PEM }],
}

function paymentDraft(overrides: Partial<DraftDetailView> = {}): DraftDetailView {
  return {
    group: 'payment',
    draft_revision: 3,
    active_revision: 2,
    draft_dirty: true,
    expected_version_hint: 7,
    values: { wechat_mch_id: '1900000002' },
    active_values: { ...activePaymentValues },
    effective_values: { ...activePaymentValues, wechat_mch_id: '1900000002' },
    secrets_state: [
      { field: 'api_v3_key', configured: true, masked_tail: '****v3xx', fingerprint_sha256: 'a'.repeat(64) },
      { field: 'mch_private_key', configured: false },
    ],
    clears_pending: [],
    updated_at: '2026-12-31T01:00:00Z',
    ...overrides,
  }
}

function sunDraft(): DraftDetailView {
  return {
    group: 'sun_code',
    draft_revision: 1,
    active_revision: 1,
    draft_dirty: false,
    expected_version_hint: 7,
    values: {},
    active_values: { sun_code_width: 520, line_color: '#112233', is_hyaline: true, env_version: 'trial' },
    effective_values: { sun_code_width: 520, line_color: '#112233', is_hyaline: true, env_version: 'trial' },
    secrets_state: [],
    clears_pending: [],
    updated_at: '2026-12-31T01:00:00Z',
  }
}

const revisions: GroupRevisionItem[] = [
  {
    revision_no: 2,
    config_version: 7,
    change_summary: '当前生效',
    attestations: [],
    created_by: 1,
    created_at: '2026-12-30T01:00:00Z',
    active: true,
  },
  {
    revision_no: 1,
    config_version: 5,
    change_summary: '首次发布',
    attestations: [],
    created_by: 1,
    created_at: '2026-12-20T01:00:00Z',
    active: false,
  },
]

const savedDraftView: DraftView = {
  group: 'payment',
  draft_revision: 4,
  draft_dirty: true,
  expected_version_hint: 7,
  values: { wechat_mch_id: '1900000003' },
  secrets_state: [
    { field: 'api_v3_key', configured: true, masked_tail: '****v3xx', fingerprint_sha256: 'a'.repeat(64) },
    { field: 'mch_private_key', configured: false },
  ],
  clears_pending: [],
  updated_at: '2026-12-31T02:00:00Z',
}

async function mountView() {
  const wrapper = mount(ConfigCenterView, {
    global: {
      plugins: [ElementPlus],
      // el-select 在 happy-dom 下渲染 options 会递归更新（已知问题），测试桩掉。
      stubs: { teleport: true, ElSelect: true, ElOption: true },
    },
  })
  await flushPromises()
  return wrapper
}

beforeEach(() => {
  vi.clearAllMocks()
  session.permissions = ['settings.manage', 'settings.credentials.manage']
  api.fetchSettingsState.mockResolvedValue(baseState())
  api.fetchSettingsCapabilities.mockResolvedValue(baseCaps())
  api.fetchSettingsDraft.mockImplementation(async (group: string) =>
    group === 'sun_code' ? sunDraft() : paymentDraft(),
  )
  api.fetchSettingsGroupRevisions.mockImplementation(async (group: string) => ({
    group,
    active_revision: group === 'payment' ? 2 : 1,
    items: revisions,
  }))
  api.saveSettingsDraft.mockResolvedValue(savedDraftView)
  api.publishSettings.mockResolvedValue({
    config_version: 8,
    source_mode: 'db',
    unchanged: false,
    groups: [{ group: 'payment', active_revision: 3, draft_revision: 4, unchanged: false }],
    attestations_recorded: ['trial_warning_confirmed', 'external_checklist_confirmed'],
    apiv3_previous_expires_at: null,
  })
  api.discardSettingsDraft.mockResolvedValue({ draft_revision: 4, draft_dirty: false })
  api.rollbackSettingsDraft.mockResolvedValue({
    ...savedDraftView,
    draft_dirty: true,
    missing_secret_fields: ['api_v3_key'],
  })
  api.revertSettingsToEnv.mockResolvedValue({
    config_version: 8,
    payment_source_mode: 'env',
    online_pay_enabled: false,
    active_revision: 3,
  })
  api.reloadSettingsSnapshot.mockResolvedValue({ config_version: 7, reloaded: true })
  auditApi.fetchAuditLogs.mockResolvedValue({
    items: [
      {
        id: 101,
        created_at: '2026-12-31T01:00:00Z',
        actor_user_id: 1,
        actor_identity: 'T-0001',
        action: 'settings.draft.published',
        object_type: 'settings_draft',
        object_id: null,
        result: 'ok',
        request_id: 'req-1',
      },
    ],
    meta: { total: 1, page: 1, page_size: 20 },
  })
  auditApi.fetchAuditLog.mockResolvedValue({
    id: 101,
    created_at: '2026-12-31T01:00:00Z',
    actor_user_id: 1,
    actor_identity: 'T-0001',
    action: 'settings.draft.published',
    object_type: 'settings_draft',
    object_id: null,
    result: 'ok',
    request_id: 'req-1',
    before_data: { version: 7 },
    after_data: { version: 8 },
  })
})

describe('ConfigCenterView 配置中心', () => {
  it('总览展示 environment/必选确认项/sun_code 当前值；切到 sun_code 读取草稿并回填当前值', async () => {
    const wrapper = await mountView()
    expect(wrapper.find('[data-test="environment-badge"]').text()).toContain('开发 / 测试环境')
    expect(wrapper.find('[data-test="config-version"]').text()).toBe('v7')
    expect(wrapper.find('[data-test="required-attestation-tag"]').text()).toContain('非生产环境试用风险')
    const sunCard = wrapper.find('[data-test="group-card-sun_code"]').text()
    expect(sunCard).toContain('430')
    expect(sunCard).toContain('#000000')
    expect(
      (wrapper.find('[data-test="platform-key-pem-0"]').element as HTMLTextAreaElement).value,
    ).toContain('BEGIN PUBLIC KEY')

    await wrapper.find('[data-test="edit-group-sun_code"]').trigger('click')
    await flushPromises()
    expect(api.fetchSettingsDraft).toHaveBeenCalledWith('sun_code')
    expect(
      (wrapper.find('[data-test="sun-code-width"]').element as HTMLInputElement).value,
    ).toBe('520')
    expect(
      (wrapper.find('[data-test="sun-code-line-color"]').element as HTMLInputElement).value,
    ).toBe('#112233')
  })

  it('草稿读取与差异：展示 active → effective 差异、待清除与平台公钥 PEM', async () => {
    api.fetchSettingsDraft.mockImplementation(async () =>
      paymentDraft({
        effective_values: { ...activePaymentValues, wechat_mch_id: '1900000002', platform_keys: [] },
        clears_pending: ['api_v3_key_clear'],
        secrets_state: [
          { field: 'api_v3_key', configured: false },
          { field: 'mch_private_key', configured: false },
        ],
      }),
    )
    const wrapper = await mountView()
    const saved = wrapper.find('[data-test="saved-draft-diff"]').text()
    expect(saved).toContain('微信商户号')
    expect(saved).toContain('1900000001')
    expect(saved).toContain('1900000002')
    expect(saved).toContain('平台公钥 PK-1')
    expect(saved).toContain('支付 API v3 密钥')
    expect(saved).toContain('已标记清除')
    expect(wrapper.find('[data-test="secret-status-api_v3_key"]').text()).toContain('待清除')
  })

  it('保存草稿：待保存差异 → 二次确认（敏感组需密码）→ PUT 草稿载荷带 CAS 与幂等键', async () => {
    const wrapper = await mountView()
    expect(wrapper.find('[data-test="pending-form-diff"]').text()).toContain('表单与已保存草稿一致')

    await wrapper.find('[data-test="payment-mch-id"]').setValue('1900000003')
    expect(wrapper.find('[data-test="pending-form-diff"]').text()).toContain('1900000002')
    expect(wrapper.find('[data-test="pending-form-diff"]').text()).toContain('1900000003')
    expect(wrapper.find('[data-test="publish-needs-save"]').exists()).toBe(true)

    await wrapper.find('[data-test="save-draft"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="change-list"]').text()).toContain('微信商户号')
    await wrapper.find('[data-test="change-confirm"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="change-error"]').text()).toContain('请输入当前登录密码')
    expect(api.saveSettingsDraft).not.toHaveBeenCalled()

    await wrapper.find('[data-test="save-current-password"]').setValue('login-pass')
    await wrapper.find('[data-test="change-confirm"]').trigger('click')
    await flushPromises()
    expect(api.saveSettingsDraft).toHaveBeenCalledTimes(1)
    const [group, body, key] = api.saveSettingsDraft.mock.calls[0] ?? []
    expect(group).toBe('payment')
    expect(body).toMatchObject({
      expected_draft_revision: 3,
      expected_version: 7,
      confirm: true,
      current_password: 'login-pass',
      values: { wechat_mch_id: '1900000003' },
    })
    expect(key).toContain('settings-draft-payment')
    expect(ElMessage.success).toHaveBeenCalledWith('草稿已保存（未发布不生效）')
  })

  it('发布：展示 environment 与必选确认项；缺确认项/密码拦截，勾选后提交严格闭集载荷', async () => {
    const wrapper = await mountView()
    await wrapper.find('[data-test="publish-draft"]').trigger('click')
    await flushPromises()
    const dialog = wrapper.find('[data-test="change-list"]').text()
    expect(dialog).toContain('微信商户号')
    expect(wrapper.text()).toContain('环境：开发 / 测试环境')
    const trialBox = wrapper.find('[data-test="attestation-trial_warning_confirmed"]')
    const externalBox = wrapper.find('[data-test="attestation-external_checklist_confirmed"]')
    expect(trialBox.text()).toContain('必选')
    expect(externalBox.text()).toContain('必选')

    await wrapper.find('[data-test="change-confirm"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="change-error"]').text()).toContain('请勾选全部必选确认项')
    expect(api.publishSettings).not.toHaveBeenCalled()

    await trialBox.find('input').setValue(true)
    await externalBox.find('input').setValue(true)
    await wrapper.find('[data-test="publish-current-password"]').setValue('login-pass')
    await wrapper.find('[data-test="change-confirm"]').trigger('click')
    await flushPromises()
    expect(api.publishSettings).toHaveBeenCalledTimes(1)
    const [body, key] = api.publishSettings.mock.calls[0] ?? []
    expect(body).toEqual({
      group: 'payment',
      expected_version: 7,
      draft_revisions: { payment: 3 },
      confirm: true,
      attestations: ['trial_warning_confirmed', 'external_checklist_confirmed'],
      current_password: 'login-pass',
      retire_window_hours: 24,
      extended_retire: false,
    })
    expect(key).toContain('settings-publish-payment')
    expect(ElMessage.success).toHaveBeenCalledWith('已发布配置版本 v8')
  })

  it('平台公钥退役：省略生效公钥后发布确认可勾选紧急退役并回传 key_id', async () => {
    api.fetchSettingsDraft.mockImplementation(async () =>
      paymentDraft({
        effective_values: { ...activePaymentValues, platform_keys: [] },
        secrets_state: paymentDraft().secrets_state,
      }),
    )
    const wrapper = await mountView()
    expect(wrapper.find('[data-test="saved-draft-diff"]').text()).toContain('平台公钥 PK-1')
    expect(wrapper.find('[data-test="platform-key-row-0"]').exists()).toBe(false)

    await wrapper.find('[data-test="publish-draft"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="emergency-retire-PK-1"]').exists()).toBe(true)
    await wrapper.find('[data-test="attestation-trial_warning_confirmed"] input').setValue(true)
    await wrapper.find('[data-test="attestation-external_checklist_confirmed"] input').setValue(true)
    await wrapper.find('[data-test="publish-current-password"]').setValue('login-pass')
    await wrapper.find('[data-test="emergency-retire-PK-1"] input').setValue(true)
    await wrapper.find('[data-test="retire-window-hours"]').setValue('48')
    await wrapper.find('[data-test="extended-retire"] input').setValue(true)
    await wrapper.find('[data-test="change-confirm"]').trigger('click')
    await flushPromises()
    const [body] = api.publishSettings.mock.calls[0] ?? []
    expect(body).toMatchObject({
      retire_window_hours: 48,
      extended_retire: true,
      emergency_retire_key_ids: ['PK-1'],
    })
  })

  it('修订列表供 E2-R：选择历史修订 + 原因 + 密码生成回滚草稿，并提示缺失密钥', async () => {
    const wrapper = await mountView()
    expect(wrapper.find('[data-test="revisions-table"]').text()).toContain('首次发布')
    await wrapper.find('[data-test="select-revision-1"]').trigger('click')
    await wrapper.find('[data-test="rollback-reason"]').setValue('回退到首次发布')
    await wrapper.find('[data-test="rollback-generate"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="change-list"]').text()).toContain('revision 1')
    await wrapper.find('[data-test="change-confirm"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="change-error"]').text()).toContain('当前登录密码')
    await wrapper.find('[data-test="rollback-current-password"]').setValue('login-pass')
    await wrapper.find('[data-test="change-confirm"]').trigger('click')
    await flushPromises()
    const [group, body, key] = api.rollbackSettingsDraft.mock.calls[0] ?? []
    expect(group).toBe('payment')
    expect(body).toEqual({
      target_revision_no: 1,
      reason: '回退到首次发布',
      expected_draft_revision: 3,
      expected_version: 7,
      confirm: true,
      current_password: 'login-pass',
    })
    expect(key).toContain('settings-rollback-payment')
    expect(wrapper.find('[data-test="rollback-missing"]').text()).toContain('api_v3_key')
  })

  it('丢弃草稿：二次确认密码后提交 E2-X 载荷', async () => {
    const wrapper = await mountView()
    await wrapper.find('[data-test="discard-draft"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="discard-current-password"]').setValue('login-pass')
    await wrapper.find('[data-test="change-confirm"]').trigger('click')
    await flushPromises()
    const [group, body, key] = api.discardSettingsDraft.mock.calls[0] ?? []
    expect(group).toBe('payment')
    expect(body).toEqual({
      expected_draft_revision: 3,
      expected_version: 7,
      confirm: true,
      current_password: 'login-pass',
    })
    expect(key).toContain('settings-discard-payment')
    expect(ElMessage.success).toHaveBeenCalledWith('已丢弃该组草稿')
  })

  it('切组期间旧响应到达不覆盖当前组表单与修订列表', async () => {
    let resolvePaymentDraft!: (value: DraftDetailView) => void
    let resolvePaymentRevs!: (value: GroupRevisionListView) => void
    const paymentDraftPromise = new Promise<DraftDetailView>((resolve) => {
      resolvePaymentDraft = resolve
    })
    const paymentRevsPromise = new Promise<GroupRevisionListView>((resolve) => {
      resolvePaymentRevs = resolve
    })
    api.fetchSettingsDraft.mockImplementation((group: string) =>
      group === 'payment' ? paymentDraftPromise : Promise.resolve(sunDraft()),
    )
    api.fetchSettingsGroupRevisions.mockImplementation((group: string) =>
      group === 'payment'
        ? paymentRevsPromise
        : Promise.resolve({
            group,
            active_revision: 1,
            items: [{ ...revisions[0]!, change_summary: '太阳码修订' }],
          }),
    )
    const wrapper = await mountView()
    await wrapper.find('[data-test="edit-group-sun_code"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="config-editor-title"]').text()).toContain('太阳码配置')
    expect(
      (wrapper.find('[data-test="sun-code-width"]').element as HTMLInputElement).value,
    ).toBe('520')
    expect(wrapper.find('[data-test="revisions-table"]').text()).toContain('太阳码修订')

    resolvePaymentDraft(
      paymentDraft({
        effective_values: { ...activePaymentValues, wechat_mch_id: '1900000099' },
      }),
    )
    resolvePaymentRevs({
      group: 'payment',
      active_revision: 2,
      items: [{ ...revisions[0]!, change_summary: '支付旧修订' }],
    })
    await flushPromises()
    expect(wrapper.find('[data-test="config-editor-title"]').text()).toContain('太阳码配置')
    expect(
      (wrapper.find('[data-test="sun-code-width"]').element as HTMLInputElement).value,
    ).toBe('520')
    expect(wrapper.find('[data-test="revisions-table"]').text()).toContain('太阳码修订')
    expect(wrapper.find('[data-test="revisions-table"]').text()).not.toContain('支付旧修订')
  })

  it('payment 零差异发布仅在来源为 env 时放开并展示来源切换', async () => {
    const state = baseState()
    state.payment_source_mode = 'env'
    state.groups[0] = {
      ...state.groups[0]!,
      active_revision: 2,
      draft_revision: 2,
      draft_dirty: false,
    }
    api.fetchSettingsState.mockResolvedValue(state)
    api.fetchSettingsDraft.mockImplementation(async (group: string) =>
      group === 'payment'
        ? paymentDraft({
            draft_dirty: false,
            draft_revision: 2,
            values: {},
            effective_values: { ...activePaymentValues },
          })
        : sunDraft(),
    )
    const wrapper = await mountView()
    const publishButton = wrapper.find('[data-test="publish-draft"]')
    expect(publishButton.attributes('disabled')).toBeUndefined()
    await publishButton.trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="change-list"]').text()).toContain('支付来源')
    expect(wrapper.find('[data-test="change-list"]').text()).toContain('env')

    await wrapper.find('[data-test="attestation-trial_warning_confirmed"] input').setValue(true)
    await wrapper.find('[data-test="attestation-external_checklist_confirmed"] input').setValue(true)
    await wrapper.find('[data-test="publish-current-password"]').setValue('login-pass')
    await wrapper.find('[data-test="change-confirm"]').trigger('click')
    await flushPromises()
    expect(api.publishSettings).toHaveBeenCalledTimes(1)
    const [body] = api.publishSettings.mock.calls[0] ?? []
    expect(body).toMatchObject({
      group: 'payment',
      expected_version: 7,
      draft_revisions: { payment: 2 },
      confirm: true,
      current_password: 'login-pass',
      attestations: ['trial_warning_confirmed', 'external_checklist_confirmed'],
      retire_window_hours: 24,
      extended_retire: false,
    })
  })

  it('无差异发布不无条件放开：来源 db 的 payment 与非 payment 组仍禁用', async () => {
    const state = baseState()
    state.groups[0] = {
      ...state.groups[0]!,
      active_revision: 2,
      draft_revision: 2,
      draft_dirty: false,
    }
    api.fetchSettingsState.mockResolvedValue(state)
    api.fetchSettingsDraft.mockImplementation(async (group: string) =>
      group === 'payment'
        ? paymentDraft({
            draft_dirty: false,
            draft_revision: 2,
            values: {},
            effective_values: { ...activePaymentValues },
          })
        : sunDraft(),
    )
    const wrapper = await mountView()
    expect(wrapper.find('[data-test="publish-draft"]').attributes('disabled')).toBeDefined()
    await wrapper.find('[data-test="edit-group-sun_code"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-test="publish-draft"]').attributes('disabled')).toBeDefined()
  })

  it('快照重载 E6 与审计查看（列表 + 详情）', async () => {
    const wrapper = await mountView()
    await wrapper.find('[data-test="reload-snapshot"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-test="change-confirm"]').trigger('click')
    await flushPromises()
    expect(api.reloadSettingsSnapshot).toHaveBeenCalledWith(
      expect.stringContaining('settings-reload'),
      { confirm: true },
    )

    await wrapper.find('[data-test="open-audit"]').trigger('click')
    await flushPromises()
    expect(auditApi.fetchAuditLogs).toHaveBeenCalledWith({
      page: 1,
      page_size: 20,
      action: undefined,
    })
    expect(wrapper.find('[data-test="config-audit-table"]').text()).toContain('settings.draft.published')
    await wrapper.find('[data-test="open-config-audit-detail"]').trigger('click')
    await flushPromises()
    expect(auditApi.fetchAuditLog).toHaveBeenCalledWith(101)
    expect(wrapper.find('[data-test="config-audit-detail"]').text()).toContain('settings.draft.published')
  })
})
