/**
 * 自定义底部 TabBar（W-22 / MP-M19）：首页 / 分类 / 购物车 / 我的，带购物车角标。
 *
 * 样式只用 tokens 语义变量（见 index.wxss），不使用原生 tabBar 的颜色硬编码；
 * 选中项由各 Tab 页 onShow 调 `syncTabBar` 写入，角标来自 `utils/tabbar` 的本地缓存。
 */

import { readCartBadge, TAB_BAR_LIST } from '../utils/tabbar'

Component({
  options: {
    styleIsolation: 'apply-shared',
  },

  data: {
    selected: 0,
    cartCount: 0,
    list: TAB_BAR_LIST,
  },

  lifetimes: {
    attached() {
      this.setData({ cartCount: readCartBadge() })
    },
  },

  pageLifetimes: {
    show() {
      this.setData({ cartCount: readCartBadge() })
    },
  },

  methods: {
    onSwitch(event: WechatMiniprogram.TouchEvent) {
      const index = Number(event.currentTarget.dataset.index)
      const item = TAB_BAR_LIST[index]
      if (item === undefined || index === this.data.selected) return
      wx.switchTab({ url: item.pagePath })
    },
  },
})
