/**
 * 会话与权限（模块级单例）。
 *
 * 权限只用于**渲染菜单与按钮**，真正的判定在后端（AGENTS.md R12：
 * 前端隐藏不算权限，未授权路由必须由后端返回 403）。路由守卫也只挡「未登录」，
 * 不把权限拷贝成本地的真假源。
 */

import { computed, reactive, readonly } from 'vue'

import { fetchMe, logoutStaff } from '@/api/endpoints'
import { clearToken, getToken } from '@/api/http'
import type { MeResponse } from '@/api/types'

interface SessionState {
  me: MeResponse | null
  loading: boolean
  loaded: boolean
}

const state = reactive<SessionState>({ me: null, loading: false, loaded: false })

/** 当前身份是否有某个授权项。 */
export function hasPermission(code: string): boolean {
  return state.me?.permissions.includes(code) ?? false
}

/** 拉取（或复用）当前会话；失败时清空本地会话并抛给调用方。 */
export async function loadSession(force = false): Promise<MeResponse | null> {
  if (!getToken()) {
    state.me = null
    state.loaded = true
    return null
  }
  if (state.loaded && !force) return state.me
  state.loading = true
  try {
    state.me = await fetchMe()
    state.loaded = true
    return state.me
  } catch (error) {
    state.me = null
    state.loaded = true
    throw error
  } finally {
    state.loading = false
  }
}

/** 清空本地会话（退出登录失败也要清，避免停留在半登录态）。 */
export function resetSession(): void {
  clearToken()
  state.me = null
  state.loaded = false
}

/** 退出登录：先撤销服务端会话，再清本地。 */
export async function signOut(): Promise<void> {
  try {
    await logoutStaff()
  } finally {
    resetSession()
  }
}

/** 供组件读取的只读会话视图。 */
export function useSession() {
  return {
    state: readonly(state),
    permissions: computed(() => state.me?.permissions ?? []),
    groupName: computed(() => state.me?.group_name ?? ''),
  }
}
