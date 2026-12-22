/**
 * 首屏骨架时序（states-spec v1.2）：
 * - 最短展示 300ms：数据更早到达也要显示满 300ms 再退场；
 * - 弱网 800ms 阈值：加载超过 800ms 标记 weak（skeletonSlow），骨架继续保留；
 * - 最长 8s：仍未返回则切 E6（由页面 onTimeout 设置 timedOut / 错误态）。
 *
 * 与 styles/tokens.wxss 的 --skeleton-min-show / --skeleton-max-show 保持一致；
 * tests/skeleton.test.mjs 会读取 token 值做对齐校验。
 */

export type SkeletonState = 'loading' | 'exiting' | 'done'

export const SKELETON_MIN_SHOW_MS = 300
export const SKELETON_WEAK_NETWORK_MS = 800
export const SKELETON_MAX_SHOW_MS = 8000
export const SKELETON_EXIT_MS = 160

export interface SkeletonTimers {
  setTimeout: (handler: () => void, timeout: number) => number
  clearTimeout: (id: number) => void
  now: () => number
}

const DEFAULT_TIMERS: SkeletonTimers = {
  setTimeout: (handler, timeout) => setTimeout(handler, timeout) as unknown as number,
  clearTimeout: (id) => clearTimeout(id as unknown as ReturnType<typeof setTimeout>),
  now: () => Date.now(),
}

export interface SkeletonGateHooks {
  onState: (state: SkeletonState) => void
  onSlow?: () => void
  onTimeout: () => void
}

export interface SkeletonGate {
  start: () => void
  finish: () => boolean
  isTimedOut: () => boolean
  isSlow: () => boolean
  cancel: () => void
}

export function createSkeletonGate(
  hooks: SkeletonGateHooks,
  timers: SkeletonTimers = DEFAULT_TIMERS,
): SkeletonGate {
  let startedAt = 0
  let settled = true
  let timedOut = false
  let slow = false
  let slowTimer: number | null = null
  let maxTimer: number | null = null
  let exitTimer: number | null = null
  let doneTimer: number | null = null

  function clearTimer(id: number | null): null {
    if (id !== null) timers.clearTimeout(id)
    return null
  }

  function clearAllTimers(): void {
    slowTimer = clearTimer(slowTimer)
    maxTimer = clearTimer(maxTimer)
    exitTimer = clearTimer(exitTimer)
    doneTimer = clearTimer(doneTimer)
  }

  return {
    start() {
      clearAllTimers()
      startedAt = timers.now()
      settled = false
      timedOut = false
      slow = false
      hooks.onState('loading')

      slowTimer = timers.setTimeout(() => {
        slowTimer = null
        if (settled) return
        slow = true
        if (hooks.onSlow !== undefined) hooks.onSlow()
      }, SKELETON_WEAK_NETWORK_MS)

      maxTimer = timers.setTimeout(() => {
        maxTimer = null
        if (settled) return
        settled = true
        timedOut = true
        slowTimer = clearTimer(slowTimer)
        // 先通知超时再落 done 状态：skeletonGateFor 据此区分「成功退场」与「超时切 E6」，
        // 超时不得触发 onDone（否则会把 loaded/缓存标记置真，下拉重试时跳过骨架）。
        hooks.onTimeout()
        hooks.onState('done')
      }, SKELETON_MAX_SHOW_MS)
    },

    finish() {
      if (settled) return !timedOut
      settled = true
      slowTimer = clearTimer(slowTimer)
      maxTimer = clearTimer(maxTimer)

      const elapsed = timers.now() - startedAt
      // exiting 也计入最短展示时长，保证 loading + exiting 合计 ≥ 300ms
      const exitDelay = Math.max(0, SKELETON_MIN_SHOW_MS - SKELETON_EXIT_MS - elapsed)
      doneTimer = timers.setTimeout(() => {
        doneTimer = null
        hooks.onState('exiting')
        exitTimer = timers.setTimeout(() => {
          exitTimer = null
          hooks.onState('done')
        }, SKELETON_EXIT_MS)
      }, exitDelay)
      return true
    },

    isTimedOut() {
      return timedOut
    },

    isSlow() {
      return slow
    },

    cancel() {
      clearAllTimers()
      settled = true
    },
  }
}

export interface SkeletonHostPage {
  setData: (data: Record<string, unknown>) => void
}

const pageGates = new WeakMap<object, SkeletonGate>()

/** 每个页面实例复用一个 gate；onState/onSlow 自动写 skeletonState / skeletonSlow。 */
export function skeletonGateFor(
  page: SkeletonHostPage,
  onTimeout: () => void,
  onDone?: () => void,
): SkeletonGate {
  const key = page as object
  let gate = pageGates.get(key)
  if (gate === undefined) {
    let timedOut = false
    gate = createSkeletonGate({
      onState: (state) => {
        if (state === 'loading') timedOut = false
        page.setData({ skeletonState: state })
        if (state === 'done' && !timedOut && onDone !== undefined) onDone()
      },
      onSlow: () => page.setData({ skeletonSlow: true }),
      onTimeout: () => {
        timedOut = true
        onTimeout()
      },
    })
    pageGates.set(key, gate)
  }
  return gate
}
