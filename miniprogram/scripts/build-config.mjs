#!/usr/bin/env node
/**
 * 小程序构建配置注入（B-14 首发生产配置）。
 *
 * 用法：
 *   node scripts/build-config.mjs --mode production
 *   MP_BASE_URL="https://<正式备案B2B域名>" MP_APPID="wx..." node scripts/build-config.mjs --mode production
 *   node scripts/build-config.mjs --mode production --check   # 仅校验产物与配置一致，不写文件
 *
 * 注入目标：
 *   1. `utils/buildConfig.ts`（`app.ts` `globalData.baseUrl` 读取 `BUILD_BASE_URL`）；
 *   2. `project.config.json` 的 `appid` 与 `setting.urlCheck`（恒为 `true`，不可关闭）。
 *
 * fail-closed 规则（production）：
 *   - `config/production.json` 默认 `baseUrl` 为空串，不预置任何域名；
 *     必须通过 `MP_BASE_URL` 注入真实 HTTPS 域名，未注入时构建与 `--check` 均失败；
 *   - `baseUrl` 必须是纯 HTTPS 域名根地址（无 userinfo / query / hash / 非根路径）；
 *     拒绝空串、http://、IP 字面量、localhost、`.example` 占位域名；
 *   - `appid` 必须匹配 `^wx[0-9a-f]{16}$`，拒绝 `touristappid` 与 `wx0123456789abcdef` 占位值。
 */
import { readFileSync, writeFileSync } from 'node:fs'
import { isIP } from 'node:net'
import path from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
const PLACEHOLDER_APPIDS = new Set(['touristappid', 'wx0123456789abcdef', 'wx0000000000000000'])
const PLACEHOLDER_HOSTS = new Set(['localhost', 'example.com', 'example.org', 'example.net'])
const PLACEHOLDER_SUFFIXES = ['.example.com', '.example.org', '.example.net', '.test', '.local', '.invalid']

export function validateAppId(appid, mode = 'production') {
  if (typeof appid !== 'string' || !/^wx[0-9a-f]{16}$/.test(appid)) {
    throw new Error(`非法 AppID：必须匹配 wx + 16 位小写十六进制字符（收到长度 ${String(appid ?? '').length} 的值）`)
  }
  if (PLACEHOLDER_APPIDS.has(appid) && mode === 'production') {
    throw new Error('生产构建拒绝占位 AppID，请注入真实小程序 AppID')
  }
  return appid
}

export function validateBaseUrl(baseUrl, mode = 'production') {
  if (typeof baseUrl !== 'string') {
    throw new Error('baseUrl 必须是字符串')
  }
  const trimmed = baseUrl.trim()
  if (trimmed === '') {
    if (mode === 'development') return ''
    throw new Error('生产构建 baseUrl 不能为空，必须通过 MP_BASE_URL 注入真实 HTTPS 域名')
  }
  let parsed
  try {
    parsed = new URL(trimmed)
  } catch {
    throw new Error('baseUrl 不是合法 URL，请提供形如 https://<域名> 的根地址')
  }
  if (parsed.username !== '' || parsed.password !== '') {
    throw new Error('baseUrl 不得包含用户名或密码（userinfo）')
  }
  if (parsed.search !== '' || parsed.hash !== '') {
    throw new Error('baseUrl 不得包含 query 或 hash')
  }
  const pathNoSlash = parsed.pathname.replace(/\/+$/, '')
  if (pathNoSlash !== '') {
    throw new Error('baseUrl 只能是域名根地址，不得带 /api 等路径后缀（客户端会自动拼接 /api/v1）')
  }

  const host = parsed.hostname.toLowerCase().replace(/^\[|\]$/g, '')
  if (mode === 'production') {
    if (parsed.protocol !== 'https:') {
      throw new Error('生产构建 baseUrl 必须使用 https:// 协议')
    }
    if (parsed.port !== '' && parsed.port !== '443') {
      throw new Error('生产构建 baseUrl 不允许非 443 端口')
    }
    if (isIP(host) !== 0 || PLACEHOLDER_HOSTS.has(host) || PLACEHOLDER_SUFFIXES.some((suffix) => host.endsWith(suffix)) || !host.includes('.')) {
      throw new Error(`生产构建 baseUrl 必须是真实可备案域名（拒绝 IP、localhost、example/test 占位域名）`)
    }
    if (!/^[a-z0-9]([a-z0-9-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)+$/.test(host)) {
      throw new Error('baseUrl 域名格式不合法')
    }
  } else {
    if (parsed.protocol !== 'https:' && !(parsed.protocol === 'http:' && (isIP(host) === 4 || host === 'localhost'))) {
      throw new Error('开发模式 baseUrl 仅允许 https:// 或本机回环 http://127.0.0.1 / http://localhost')
    }
  }
  return parsed.origin
}

export function legalDomainEntries(baseUrl) {
  if (!baseUrl) return []
  // request/uploadFile/downloadFile 共用同一 HTTPS 根域名（客户端路径分别为 /api/v1、/api/v1/files 等）。
  return [
    { kind: 'request', domain: baseUrl },
    { kind: 'uploadFile', domain: baseUrl },
    { kind: 'downloadFile', domain: baseUrl },
  ]
}

export function renderBuildConfigTs(cfg) {
  return [
    '// 由 scripts/build-config.mjs 生成，请勿手改；构建/发布前用 MP_BASE_URL、MP_APPID 覆盖并执行 npm run build:production。',
    `export const BUILD_BASE_URL = ${JSON.stringify(cfg.baseUrl)}`,
    `export const BUILD_APPID = ${JSON.stringify(cfg.appid)}`,
    '',
  ].join('\n')
}

export function resolveConfig({ mode = 'production', env = process.env, root = ROOT } = {}) {
  if (mode !== 'production' && mode !== 'development') {
    throw new Error(`不支持的构建模式：${mode}（仅支持 production / development）`)
  }
  const prodDefaults = JSON.parse(readFileSync(path.join(root, 'config', 'production.json'), 'utf8'))
  const defaults =
    mode === 'production'
      ? prodDefaults
      : { baseUrl: '', appid: prodDefaults.appid, urlCheck: true }

  const rawBaseUrl = env.MP_BASE_URL !== undefined ? env.MP_BASE_URL : defaults.baseUrl
  const rawAppId = env.MP_APPID !== undefined ? env.MP_APPID : defaults.appid

  const baseUrl = validateBaseUrl(rawBaseUrl, mode)
  const appid = validateAppId(rawAppId, mode)
  // urlCheck 恒为 true：任何环境都不允许用构建脚本关闭域名校验。
  return { mode, baseUrl, appid, urlCheck: true }
}

export function runBuild({ mode = 'production', env = process.env, check = false, root = ROOT } = {}) {
  const cfg = resolveConfig({ mode, env, root })
  const buildConfigPath = path.join(root, 'utils', 'buildConfig.ts')
  const projectConfigPath = path.join(root, 'project.config.json')
  const nextTs = renderBuildConfigTs(cfg)
  const projectConfig = JSON.parse(readFileSync(projectConfigPath, 'utf8'))

  if (check) {
    if (readFileSync(buildConfigPath, 'utf8') !== nextTs) {
      throw new Error('utils/buildConfig.ts 与当前构建配置不一致，请先执行 npm run build:production')
    }
    if (projectConfig.appid !== cfg.appid || projectConfig.setting?.urlCheck !== true) {
      throw new Error(`project.config.json 的 appid/urlCheck 与构建配置不一致（当前 appid=${projectConfig.appid}, urlCheck=${projectConfig.setting?.urlCheck}）`)
    }
    return { config: cfg, changed: false }
  }

  writeFileSync(buildConfigPath, nextTs, 'utf8')
  projectConfig.appid = cfg.appid
  projectConfig.setting = { ...projectConfig.setting, urlCheck: true }
  writeFileSync(projectConfigPath, `${JSON.stringify(projectConfig, null, 2)}\n`, 'utf8')
  return { config: cfg, changed: true }
}

function parseArgs(argv) {
  let mode = 'production'
  let check = false
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i]
    if (arg === '--mode') {
      mode = argv[i + 1] ?? ''
      i += 1
    } else if (arg.startsWith('--mode=')) {
      mode = arg.slice('--mode='.length)
    } else if (arg === '--check') {
      check = true
    } else {
      throw new Error(`未知参数：${arg}`)
    }
  }
  return { mode, check }
}

function main() {
  const { mode, check } = parseArgs(process.argv.slice(2))
  const { config } = runBuild({ mode, check })
  const domains = legalDomainEntries(config.baseUrl)
  console.log(`[build-config] mode=${mode} check=${check} appid=${config.appid} urlCheck=${config.urlCheck} baseUrl=${config.baseUrl || '(empty devMock)'}`)
  if (domains.length > 0) {
    console.log('[build-config] 微信公众平台「开发管理 -> 服务器域名」需配置以下合法域名：')
    for (const item of domains) {
      console.log(`  - ${item.kind}: ${item.domain}`)
    }
  }
}

const invokedDirectly =
  process.argv[1] !== undefined && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href
if (invokedDirectly) {
  try {
    main()
  } catch (err) {
    console.error(`[build-config] 失败：${err instanceof Error ? err.message : String(err)}`)
    process.exitCode = 1
  }
}
