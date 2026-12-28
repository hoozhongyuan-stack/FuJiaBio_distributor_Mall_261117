/**
 * 小程序设置 / 地图凭据页纯逻辑：掩码展示、重新录入、清除与 old → new 变更清单。
 *
 * 凭据只写不回显；后端任何接口不返回明文。
 */

import type {
  MapSettings,
  MiniprogramSettings,
  UpdateMapPayload,
  UpdateMiniprogramPayload,
} from '@/api/settings'
import type { ChangeItem } from '@/utils/changes'
import { secretStatusText } from './settings'

export interface SecretBuildResult<TPayload> {
  errors: Record<string, string>
  changes: ChangeItem[]
  payload?: TPayload
}

// ---------------------------------------------------------------- 小程序设置

export interface MiniprogramForm {
  appId: string
  newSecret: string
  clearSecret: boolean
}

export function miniprogramFormFrom(settings: MiniprogramSettings): MiniprogramForm {
  return { appId: settings.app_id, newSecret: '', clearSecret: false }
}

export function buildMiniprogramUpdate(
  before: MiniprogramSettings,
  form: MiniprogramForm,
): SecretBuildResult<UpdateMiniprogramPayload> {
  const errors: Record<string, string> = {}
  const appId = form.appId.trim()
  if (appId.length > 64) errors.app_id = 'AppID 最多 64 个字符'
  else if (appId && !/^[A-Za-z0-9_-]+$/.test(appId)) {
    errors.app_id = 'AppID 只允许 ASCII 字母、数字与 _ -'
  }
  if (form.newSecret.trim() && form.clearSecret) {
    errors.clear = '同一凭据不能同时写入与清除'
  }

  const changes: ChangeItem[] = []
  const secretStatus = secretStatusText(
    before.app_secret_configured,
    before.app_secret_masked,
  )
  if (appId !== before.app_id) {
    changes.push({ label: '小程序 AppID', oldValue: before.app_id || '—', newValue: appId || '—' })
  }
  if (form.newSecret.trim()) {
    changes.push({
      label: 'AppSecret',
      oldValue: secretStatus,
      newValue: '重新录入（只写不回显）',
    })
  } else if (form.clearSecret) {
    changes.push({ label: 'AppSecret', oldValue: secretStatus, newValue: '已清除' })
  }
  if (Object.keys(errors).length > 0) return { errors, changes }
  if (changes.length === 0) {
    errors.values = '至少提交一项变更（AppID / 重新录入 AppSecret / 清除 AppSecret）'
    return { errors, changes }
  }
  const payload: UpdateMiniprogramPayload = { confirm: true }
  if (appId !== before.app_id) payload.app_id = appId
  if (form.newSecret.trim()) payload.app_secret = form.newSecret
  if (form.clearSecret) payload.clear = ['app_secret']
  return { errors, changes, payload }
}

// ---------------------------------------------------------------- 地图凭据

export interface MapForm {
  amapKey: string
  amapSecurityCode: string
  clearAmapKey: boolean
  clearSecurityCode: boolean
}

export function mapFormFrom(): MapForm {
  return { amapKey: '', amapSecurityCode: '', clearAmapKey: false, clearSecurityCode: false }
}

export function buildMapUpdate(
  before: MapSettings,
  form: MapForm,
): SecretBuildResult<UpdateMapPayload> {
  const errors: Record<string, string> = {}
  if (form.amapKey.trim() && form.clearAmapKey) {
    errors.clear = 'amap_key 不能同时写入与清除'
  }
  if (form.amapSecurityCode.trim() && form.clearSecurityCode) {
    errors.clear = 'amap_security_code 不能同时写入与清除'
  }
  const changes: ChangeItem[] = []
  const keyStatus = secretStatusText(before.amap_key_configured, before.amap_key_masked)
  const codeStatus = secretStatusText(
    before.amap_security_code_configured,
    before.amap_security_code_masked,
  )
  if (form.amapKey.trim()) {
    changes.push({
      label: '高德地图 Key',
      oldValue: keyStatus,
      newValue: '重新录入（只写不回显）',
    })
  } else if (form.clearAmapKey) {
    changes.push({ label: '高德地图 Key', oldValue: keyStatus, newValue: '已清除' })
  }
  if (form.amapSecurityCode.trim()) {
    changes.push({
      label: '高德安全密钥',
      oldValue: codeStatus,
      newValue: '重新录入（只写不回显）',
    })
  } else if (form.clearSecurityCode) {
    changes.push({ label: '高德安全密钥', oldValue: codeStatus, newValue: '已清除' })
  }
  if (Object.keys(errors).length > 0) return { errors, changes }
  if (changes.length === 0) {
    errors.values = '至少提交一项变更（重新录入或清除凭据）'
    return { errors, changes }
  }
  const payload: UpdateMapPayload = { confirm: true }
  if (form.amapKey.trim()) payload.amap_key = form.amapKey
  if (form.amapSecurityCode.trim()) payload.amap_security_code = form.amapSecurityCode
  const clear: ('amap_key' | 'amap_security_code')[] = []
  if (form.clearAmapKey) clear.push('amap_key')
  if (form.clearSecurityCode) clear.push('amap_security_code')
  if (clear.length > 0) payload.clear = clear
  return { errors, changes, payload }
}
