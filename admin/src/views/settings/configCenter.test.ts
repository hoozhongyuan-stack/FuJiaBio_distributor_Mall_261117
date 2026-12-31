import { describe, expect, it } from 'vitest'

import type {
  DraftDetailView,
  GroupRevisionItem,
  PlatformKeyView,
  SettingsGroup,
  SettingsStateView,
} from '@/api/settings'
import {
  activeSecretsFromState,
  buildDiscardPayload,
  buildDraftSave,
  buildRevertEnvPayload,
  buildRollbackPayload,
  diffSnapshots,
  editorFormFromDraft,
  effectiveSnapshot,
  emptyEditorForm,
  formSnapshot,
  removableActivePlatformKeys,
  requiredAttestationsForPublish,
  savedDraftChanges,
  secretStateText,
  validateAndBuildPublish,
} from './configCenter'

const PUBLIC_PEM =
  '-----BEGIN PUBLIC KEY-----\nMIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8A\n-----END PUBLIC KEY-----'
const OTHER_PEM = `${PUBLIC_PEM}\n`

const platformKeys: PlatformKeyView[] = [
  {
    key_id: 'PK-1',
    status: 'active',
    public_key_pem: PUBLIC_PEM,
    not_before: '2026-12-01T00:00:00Z',
    retired_after: null,
    fingerprint: 'c'.repeat(64),
  },
]

const state: SettingsStateView = {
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
    platform_keys: platformKeys,
    apiv3_previous_expires_at: null,
  },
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

function sunDraft(overrides: Partial<DraftDetailView> = {}): DraftDetailView {
  return {
    group: 'sun_code' as SettingsGroup,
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
    ...overrides,
  }
}

const revisions: GroupRevisionItem[] = [
  {
    revision_no: 2,
    config_version: 7,
    change_summary: '当前生效',
    attestations: ['external_checklist_confirmed'],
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

describe('配置中心纯逻辑：草稿读取与差异', () => {
  it('从 E1 状态提取 active 秘密掩码/指纹，不泄漏明文', () => {
    const payment = activeSecretsFromState(state, 'payment')
    expect(payment.api_v3_key).toMatchObject({
      configured: true,
      masked: '****v3xx',
      fingerprint: 'a'.repeat(64),
    })
    expect(payment.mch_private_key).toEqual({ configured: false, masked: null, fingerprint: null })
    expect(activeSecretsFromState(state, 'miniprogram').app_secret?.configured).toBe(true)
    expect(activeSecretsFromState(state, 'map').amap_security_code?.configured).toBe(false)
  })

  it('从草稿读模型恢复 payment 表单：effective_values / 平台公钥 PEM / 待清除项', () => {
    const detail = paymentDraft({
      clears_pending: ['mch_private_key_clear'],
      secrets_state: [
        { field: 'api_v3_key', configured: true, masked_tail: '****v3xx', fingerprint_sha256: 'a'.repeat(64) },
        { field: 'mch_private_key', configured: false },
      ],
    })
    const form = editorFormFromDraft('payment', detail, { platformKeyViews: platformKeys })
    expect(form.payment.wechat_mch_id).toBe('1900000002')
    expect(form.payment.wechat_pay_app_id).toBe('wx1234567890abcdef')
    expect(form.payment.online_pay_enabled).toBe(true)
    expect(form.payment.platform_keys).toHaveLength(1)
    expect(form.payment.platform_keys[0]).toMatchObject({
      key_id: 'PK-1',
      public_key_pem: PUBLIC_PEM,
      status: 'active',
      active: true,
    })
    expect(form.pendingClears).toEqual(['mch_private_key_clear'])
    expect(form.clears.mch_private_key_clear).toBe(true)
    expect(form.clears.api_v3_key_clear).toBe(false)
    expect(form.secrets.api_v3_key).toBe('')
  })

  it('sun_code 当前值来自草稿 active/effective，不依赖硬编码默认值', () => {
    const form = editorFormFromDraft('sun_code', sunDraft(), {
      sunCodeFallback: state.sun_code,
    })
    expect(form.sun_code).toEqual({
      sun_code_width: '520',
      line_color: '#112233',
      is_hyaline: true,
      env_version: 'trial',
    })
  })

  it('已保存草稿差异（active → effective）：非密值、平台公钥省略、待清除', () => {
    const detail = paymentDraft({
      effective_values: {
        ...activePaymentValues,
        wechat_mch_id: '1900000003',
        platform_keys: [],
      },
      clears_pending: ['api_v3_key_clear'],
      secrets_state: [{ field: 'api_v3_key', configured: false }, { field: 'mch_private_key', configured: false }],
    })
    const changes = savedDraftChanges('payment', detail, activeSecretsFromState(state, 'payment'))
    expect(changes).toContainEqual({
      label: '微信商户号',
      oldValue: '1900000001',
      newValue: '1900000003',
    })
    expect(changes).toContainEqual({
      label: '平台公钥 PK-1',
      oldValue: '已生效公钥',
      newValue: '省略（发布后按退役窗口退役，或勾选紧急退役）',
    })
    expect(changes).toContainEqual({
      label: '支付 API v3 密钥',
      oldValue: '已配置 ****v3xx',
      newValue: '已标记清除',
    })
    // 已在密钥差异里体现的 clear 不重复列出
    expect(changes.some((item) => item.label.startsWith('待清除'))).toBe(false)
  })

  it('表单差异（effective → form）：仅列当前待保存变更，平台密钥新增显示', () => {
    const detail = paymentDraft()
    const form = editorFormFromDraft('payment', detail, { platformKeyViews: platformKeys })
    expect(diffSnapshots('payment', effectiveSnapshot('payment', detail), formSnapshot('payment', form, detail))).toEqual([])

    form.payment.wechat_mch_id = '1900000009'
    form.payment.platform_keys.push({
      key_id: 'PK-2',
      public_key_pem: OTHER_PEM,
      not_before: '2026-12-31T00:00:00Z',
    })
    const changes = diffSnapshots('payment', effectiveSnapshot('payment', detail), formSnapshot('payment', form, detail))
    expect(changes).toContainEqual({
      label: '微信商户号',
      oldValue: '1900000002',
      newValue: '1900000009',
    })
    expect(changes).toContainEqual({
      label: '平台公钥 PK-2',
      oldValue: '未配置',
      newValue: '新增 / 重提（PEM 已提交）',
    })
  })
})

describe('配置中心纯逻辑：保存草稿载荷与校验', () => {
  it('只发送相对 effective 发生变化的字段；带 CAS 版本与幂等信息', () => {
    const detail = paymentDraft()
    const form = editorFormFromDraft('payment', detail, { platformKeyViews: platformKeys })
    form.payment.wechat_mch_id = '1900000009'
    form.secrets.api_v3_key = 'A'.repeat(32)
    form.clears.mch_private_key_clear = true
    const built = buildDraftSave('payment', form, detail)
    expect(built.errors).toEqual({})
    expect(built.payload).toMatchObject({
      expected_draft_revision: 3,
      expected_version: 7,
      confirm: true,
      values: { wechat_mch_id: '1900000009' },
      secrets: { api_v3_key: 'A'.repeat(32) },
      clears: ['mch_private_key_clear'],
    })
    expect(built.payload?.values?.platform_keys).toBeUndefined()
    expect(built.changes.map((item) => item.label)).toEqual([
      '微信商户号',
      '支付 API v3 密钥',
      '支付商户私钥',
    ])
  })

  it('平台公钥重新提交：保留已有公钥 PEM，可新增/移除并整体回传', () => {
    const detail = paymentDraft()
    const form = editorFormFromDraft('payment', detail, { platformKeyViews: platformKeys })
    form.payment.platform_keys[0]!.not_before = '2026-12-15T00:00:00Z'
    form.payment.platform_keys.push({
      key_id: 'PK-2',
      public_key_pem: OTHER_PEM,
      not_before: '',
    })
    const built = buildDraftSave('payment', form, detail)
    expect(built.errors).toEqual({})
    expect(built.payload?.values?.platform_keys).toEqual([
      { key_id: 'PK-1', public_key_pem: PUBLIC_PEM, not_before: '2026-12-15T00:00:00Z' },
      { key_id: 'PK-2', public_key_pem: OTHER_PEM.trim(), not_before: undefined },
    ])
  })

  it('无变更 / 校验失败（AppID、商户号、太阳码、密钥、公钥冲突）不发载荷', () => {
    const unchanged = editorFormFromDraft('payment', paymentDraft(), { platformKeyViews: platformKeys })
    const empty = buildDraftSave('payment', unchanged, paymentDraft())
    expect(empty.payload).toBeUndefined()
    expect(empty.errors.values).toContain('没有需要保存的草稿变更')

    const bad = editorFormFromDraft('payment', paymentDraft(), { platformKeyViews: platformKeys })
    bad.payment.wechat_mch_id = '123'
    bad.payment.wechat_pay_app_id = 'WXABC'
    bad.payment.notify_url = 'http://bad.example.com'
    bad.secrets.api_v3_key = 'short'
    bad.payment.platform_keys.push({
      key_id: 'PK-1',
      public_key_pem: 'not-a-pem',
      not_before: 'not-a-date',
    })
    bad.payment.platform_keys.push({
      key_id: 'PK-3',
      public_key_pem: PUBLIC_PEM,
      not_before: '',
    })
    bad.payment.platform_keys.push({
      key_id: 'PK-3',
      public_key_pem: PUBLIC_PEM,
      not_before: '',
    })
    const built = buildDraftSave('payment', bad, paymentDraft())
    expect(built.payload).toBeUndefined()
    expect(Object.keys(built.errors)).toEqual(
      expect.arrayContaining([
        'wechat_mch_id',
        'wechat_pay_app_id',
        'notify_url',
        'api_v3_key',
        'platform_keys',
      ]),
    )

    const sun = editorFormFromDraft('sun_code', sunDraft())
    sun.sun_code.sun_code_width = '9999'
    sun.sun_code.line_color = 'red'
    const sunBuilt = buildDraftSave('sun_code', sun, sunDraft())
    expect(sunBuilt.errors.sun_code_width).toContain('280~1280')
    expect(sunBuilt.errors.line_color).toContain('#RRGGBB')

    const form = editorFormFromDraft('map', {
      group: 'map',
      draft_revision: 0,
      active_revision: 0,
      draft_dirty: false,
      expected_version_hint: 7,
      values: {},
      active_values: {},
      effective_values: {},
      secrets_state: [
        { field: 'amap_key', configured: true, masked_tail: '****amap' },
        { field: 'amap_security_code', configured: false },
      ],
      clears_pending: [],
      updated_at: '2026-12-31T01:00:00Z',
    })
    expect(form.secrets.amap_key).toBe('')
    expect(emptyEditorForm().secrets.amap_key).toBe('')
  })
})

describe('配置中心纯逻辑：发布 attestation / 载荷', () => {
  it('environment 基础必选项 + 支付变更/首次绑定/AppID 变更/双密钥轮换按需追加', () => {
    const detail = paymentDraft()
    const active = activeSecretsFromState(state, 'payment')
    expect(requiredAttestationsForPublish('payment', detail, state, active)).toEqual([
      'trial_warning_confirmed',
      'external_checklist_confirmed',
    ])

    const initial = {
      ...detail,
      effective_values: { ...detail.effective_values, wechat_mch_id: '1900000004' },
    }
    const initialState: SettingsStateView = {
      ...state,
      payment: { ...state.payment, identity_locked: false, locked_mch_id: null, locked_effective_appid: null },
    }
    expect(requiredAttestationsForPublish('payment', initial, initialState, active)).toEqual([
      'trial_warning_confirmed',
      'external_checklist_confirmed',
      'merchant_identity_initial_bind_confirmed',
    ])

    const payAppid = {
      ...detail,
      effective_values: { ...detail.effective_values, wechat_pay_app_id: 'wxabcdefabcdefabcd' },
    }
    expect(requiredAttestationsForPublish('payment', payAppid, state, active)).toContain(
      'appid_namespace_warning_confirmed',
    )

    const rotated = {
      ...detail,
      effective_values: { ...detail.effective_values },
      secrets_state: [
        { field: 'api_v3_key' as const, configured: true, masked_tail: '****new1', fingerprint_sha256: 'd'.repeat(64) },
        { field: 'mch_private_key' as const, configured: true, masked_tail: '****new2', fingerprint_sha256: 'e'.repeat(64) },
      ],
    }
    expect(requiredAttestationsForPublish('payment', rotated, state, active)).toContain(
      'appsecret_corotation_confirmed',
    )
  })

  it('发布校验：必选确认项 / 密码 / 退役窗口；载荷严格闭集', () => {
    const detail = paymentDraft({
      effective_values: { ...activePaymentValues, platform_keys: [] },
    })
    const active = activeSecretsFromState(state, 'payment')
    const options = {
      group: 'payment' as const,
      detail,
      state,
      activeSecrets: active,
      selectedAttestations: ['trial_warning_confirmed' as const],
      currentPassword: '',
      retireWindowHours: '48',
      extendedRetire: false,
      emergencyRetireKeyIds: [],
    }
    const invalid = validateAndBuildPublish(options)
    expect(invalid.payload).toBeUndefined()
    expect(invalid.errors.attestations).toContain('必选')
    expect(invalid.errors.current_password).toContain('当前登录密码')
    expect(invalid.errors.extended_retire).toContain('超过 24 小时')

    const built = validateAndBuildPublish({
      ...options,
      selectedAttestations: ['trial_warning_confirmed', 'external_checklist_confirmed'],
      currentPassword: 'login-pass',
      retireWindowHours: '48',
      extendedRetire: true,
      emergencyRetireKeyIds: ['PK-1'],
    })
    expect(built.errors).toEqual({})
    expect(built.payload).toEqual({
      group: 'payment',
      expected_version: 7,
      draft_revisions: { payment: 3 },
      confirm: true,
      attestations: ['trial_warning_confirmed', 'external_checklist_confirmed'],
      current_password: 'login-pass',
      retire_window_hours: 48,
      extended_retire: true,
      emergency_retire_key_ids: ['PK-1'],
    })
    expect(removableActivePlatformKeys(detail, state).map((key) => key.key_id)).toEqual(['PK-1'])
  })

  it('sun_code 单组发布免密码、无支付退役字段', () => {
    const detail = sunDraft({ draft_dirty: true, draft_revision: 2, values: { sun_code_width: 520 } })
    const built = validateAndBuildPublish({
      group: 'sun_code',
      detail,
      state,
      activeSecrets: {},
      selectedAttestations: ['trial_warning_confirmed'],
      currentPassword: '',
      retireWindowHours: 'bad',
      extendedRetire: false,
      emergencyRetireKeyIds: [],
    })
    expect(built.errors).toEqual({})
    expect(built.payload).toEqual({
      group: 'sun_code',
      expected_version: 7,
      draft_revisions: { sun_code: 2 },
      confirm: true,
      attestations: ['trial_warning_confirmed'],
    })
  })
})

describe('配置中心纯逻辑：丢弃 / 回滚 / 回切', () => {
  it('丢弃草稿：敏感组需密码，sun_code 免密码', () => {
    const detail = paymentDraft()
    expect(buildDiscardPayload('payment', detail, state, '').payload).toBeUndefined()
    expect(buildDiscardPayload('payment', detail, state, 'pass').payload).toEqual({
      expected_draft_revision: 3,
      expected_version: 7,
      confirm: true,
      current_password: 'pass',
    })
    const sun = buildDiscardPayload('sun_code', sunDraft(), state, '')
    expect(sun.payload).toEqual({
      expected_draft_revision: 1,
      expected_version: 7,
      confirm: true,
    })
  })

  it('回滚草稿：目标修订/原因/密码校验与载荷', () => {
    const detail = paymentDraft()
    expect(
      buildRollbackPayload(detail, state, { targetRevision: null, reason: '', currentPassword: '' }).errors,
    ).toMatchObject({
      target_revision_no: expect.any(String),
      reason: expect.any(String),
      current_password: expect.any(String),
    })
    const built = buildRollbackPayload(detail, state, {
      targetRevision: revisions[1]!,
      reason: '  回退到首次发布  ',
      currentPassword: 'pass',
    })
    expect(built.payload).toEqual({
      target_revision_no: 1,
      reason: '回退到首次发布',
      expected_draft_revision: 3,
      expected_version: 7,
      confirm: true,
      current_password: 'pass',
    })
  })

  it('支付来源回切 env：原因码与密码必填', () => {
    expect(buildRevertEnvPayload(state, '', '').errors).toMatchObject({
      reason_code: expect.any(String),
      current_password: expect.any(String),
    })
    expect(buildRevertEnvPayload(state, 'emergency', 'pass').payload).toEqual({
      expected_version: 7,
      reason_code: 'emergency',
      confirm: true,
      current_password: 'pass',
    })
  })

  it('密钥/平台公钥展示辅助', () => {
    expect(secretStateText(undefined)).toBe('未配置')
    expect(secretStateText({ field: 'api_v3_key', configured: true, masked_tail: '****v3xx' })).toBe(
      '已配置 ****v3xx',
    )
    expect(secretStateText({ field: 'api_v3_key', configured: true }, true)).toBe('已配置')
    expect(secretStateText({ configured: false }, true)).toBe('未配置（待清除）')
  })
})
