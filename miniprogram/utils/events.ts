/**
 * 页面事件类型别名：把 `e.detail` 与 `e.currentTarget.dataset` 收敛成具体类型，
 * 避免每个页面各写一遍 `WechatMiniprogram.CustomEvent<...>`。
 */

/** 输入类事件（input / textarea）。 */
export type InputEvent = WechatMiniprogram.CustomEvent<{ value: string }>

/** 点击类事件，`D` 是 `data-*` 属性组成的对象类型。 */
export type DatasetEvent<D extends WechatMiniprogram.IAnyObject> = WechatMiniprogram.CustomEvent<
  WechatMiniprogram.IAnyObject,
  WechatMiniprogram.IAnyObject,
  D
>
