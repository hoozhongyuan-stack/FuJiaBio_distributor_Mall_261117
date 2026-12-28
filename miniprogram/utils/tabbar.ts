/**
 * 底部 TabBar 公共逻辑（W-22 / MP-M19）：4 个主 Tab + 购物车角标。
 *
 * 自定义 tabBar 组件读取这里的常量与角标缓存；页面在 onShow 调 `syncTabBar` 同步选中项。
 * 角标数由购物车相关页面在拿到最新购物车后写入，不在 tabBar 内额外发请求。
 */

export const TAB_BAR_LIST = [
  {
    pagePath: '/pages/index/index',
    text: '首页',
    iconNormal: '/assets/tabbar/tab-home-normal.png',
    iconActive: '/assets/tabbar/tab-home-active.png',
  },
  {
    pagePath: '/pages/category/index',
    text: '分类',
    iconNormal: '/assets/tabbar/tab-category-normal.png',
    iconActive: '/assets/tabbar/tab-category-active.png',
  },
  {
    pagePath: '/pages/cart/index',
    text: '购物车',
    iconNormal: '/assets/tabbar/tab-cart-normal.png',
    iconActive: '/assets/tabbar/tab-cart-active.png',
  },
  {
    pagePath: '/pages/profile/index',
    text: '我的',
    iconNormal: '/assets/tabbar/tab-profile-normal.png',
    iconActive: '/assets/tabbar/tab-profile-active.png',
  },
]

const CART_BADGE_KEY = 'b2b_cart_badge_count'

interface TabBarLike {
  setData: (patch: Record<string, unknown>) => void
}

interface TabPageLike {
  getTabBar?: () => TabBarLike | null | undefined
}

export function readCartBadge(): number {
  try {
    const stored = wx.getStorageSync(CART_BADGE_KEY)
    if (typeof stored === 'number' && Number.isFinite(stored) && stored > 0) {
      return Math.trunc(stored)
    }
  } catch {
    // 读缓存失败按 0 处理
  }
  return 0
}

export function setCartBadge(count: number): void {
  const value = Number.isFinite(count) && count > 0 ? Math.trunc(count) : 0
  try {
    wx.setStorageSync(CART_BADGE_KEY, value)
  } catch {
    // 写缓存失败不影响主流程
  }
}

/** 页面 onShow 同步 TabBar 选中项与购物车角标；非 tab 页面/单测环境无 getTabBar 时静默跳过。 */
export function syncTabBar(page: unknown, selected: number): void {
  const target = page as TabPageLike
  if (typeof target.getTabBar !== 'function') return
  try {
    const bar = target.getTabBar()
    if (bar !== null && bar !== undefined && typeof bar.setData === 'function') {
      bar.setData({ selected, cartCount: readCartBadge() })
    }
  } catch {
    // 组件尚未挂载时忽略
  }
}
