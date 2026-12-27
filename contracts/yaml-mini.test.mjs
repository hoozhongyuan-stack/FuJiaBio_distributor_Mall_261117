// yaml-mini 回归用例（无第三方依赖）：确认超出子集的写法会抛错，不静默产出假结构。
import assert from 'node:assert/strict'
import { parseYaml } from './yaml-mini.mjs'

// P2-4：等缩进多行纯量必须抛错，而不是生成假键 {"第二行": null}
assert.throws(
  () => parseYaml('a:\n  description: 第一行\n  第二行\n'),
  /不是合法的键值行/,
  '等缩进多行纯量必须抛错（不能静默生成假键）',
)

// 顶层裸文本同样必须抛错
assert.throws(() => parseYaml('a: 1\nb\n'), /不是合法的键值行/)

// 合法子集：缩进映射、序列、多行 flow、块标量
assert.deepEqual(
  parseYaml('a:\n  b: 1\n  c:\n    - x: y\n      z: 2\n    - k\n'),
  { a: { b: 1, c: [{ x: 'y', z: 2 }, 'k'] } },
)

assert.deepEqual(
  parseYaml('enum: [a, b,\n  c]\nrequired: [x, y]\n'),
  { enum: ['a', 'b', 'c'], required: ['x', 'y'] },
)

assert.deepEqual(
  parseYaml('desc: |\n  第一行\n  第二行\nnext: 1\n'),
  { desc: '第一行\n第二行', next: 1 },
)

// R-1：未加引号的锚点/别名/合并键必须显式抛错（块/行内/flow 均覆盖）
for (const [label, source, pattern] of [
  ['块锚点', 'a: &anchor 1\n', /锚点\/别名\/合并键/],
  ['块别名', 'a: *alias\n', /锚点\/别名\/合并键/],
  ['块合并键', 'child:\n  <<: *base\n', /锚点\/别名\/合并键/],
  ['行内 flow 锚点', 'a: { b: &x 1, c: 2 }\n', /锚点\/别名\/合并键/],
  ['行内 flow 别名', 'a: [*alias]\n', /锚点\/别名\/合并键/],
  ['flow 合并键', 'a: { <<: *base, x: 1 }\n', /锚点\/别名\/合并键/],
]) {
  assert.throws(() => parseYaml(source), pattern, `${label}必须显式抛错`)
}

// 引号包裹的普通文本不算锚点/别名/标签（例如 image/* 不误伤）
assert.deepEqual(
  parseYaml("a: '&kept'\nb: \"*kept\"\nc: image/*\nd: '!kept'\ne: \"!<tag>\"\n"),
  {
    a: '&kept',
    b: '*kept',
    c: 'image/*',
    d: '!kept',
    e: '!<tag>',
  },
)

// N-2：普通说明文字中的 `*` / `&` 不得误判为别名/锚点（无合法名称或非 token 起始）
assert.deepEqual(parseYaml('a: 2 * 3\nb: Tom & Jerry\n'), {
  a: '2 * 3',
  b: 'Tom & Jerry',
})

// R-1：所有未加引号、token 起始的 `!` 标签（含裸 !、!<...>、!!str、局部标签）必须显式抛错
for (const [label, source] of [
  ['块值裸 !', 'a: !\n'],
  ['块值 !<tag>', 'a: !<tag:yaml.org,2002:str> x\n'],
  ['块值 !!str', 'a: !!str x\n'],
  ['块值 !foo', 'a: !foo x\n'],
  ['块值局部标签', 'a: !local-tag:x\n'],
  ['块键标签', '!foo key: v\n'],
  ['块键裸 !', '! key: v\n'],
  ['块键 !<tag>', '!<tag:yaml.org,2002:str> key: v\n'],
  ['块键 !!str', '!!str key: v\n'],
  ['块序列项标签', 'a:\n  - !foo\n'],
  ['flow 键标签', 'a: {!foo: v}\n'],
  ['flow 键裸 !', 'a: {! : v}\n'],
  ['flow 键 !<tag>', 'a: {!<tag:yaml.org,2002:str> k: v}\n'],
  ['flow 值标签', 'a: {b: !foo x}\n'],
  ['flow 值 !<tag>', 'a: {b: !<tag:yaml.org,2002:str> x}\n'],
  ['flow 值 !!str', 'a: {b: !!str x}\n'],
  ['flow 序列项标签', 'a: [!foo]\n'],
  ['flow 序列项裸 !', 'a: [!]\n'],
  ['行内值标签', 'a: !<tag:yaml.org,2002:str> x\n'],
]) {
  assert.throws(() => parseYaml(source), /标签/, `${label}必须显式抛错`)
}

// 映射重复键（块/flow，含普通键与 __proto__）必须抛错，不静默 last-wins
for (const [label, source] of [
  ['块映射普通重复键', 'a: 1\na: 2\n'],
  ['块映射嵌套重复键', 'root:\n  a: 1\n  a: 2\n'],
  ['flow 映射重复键', 'a: {b: 1, b: 2}\n'],
  ['块映射 __proto__ 重复键', '__proto__: 1\n__proto__: 2\n'],
  ['flow 映射 __proto__ 重复键', 'a: {__proto__: 1, __proto__: 2}\n'],
]) {
  assert.throws(() => parseYaml(source), /映射存在重复键/, `${label}必须显式抛错`)
}

// 引号闭合后仍有未加引号 token 必须抛错，不留静默字符串
for (const [label, source] of [
  ['双引号后跟别名', 'a: "ok" &x\n'],
  ['单引号后跟文本', "a: 'ok' extra\n"],
  ['quoted 键后跟 token', '"ok" extra: 1\n'],
]) {
  assert.throws(() => parseYaml(source), /引号闭合后存在未加引号内容/, `${label}必须显式抛错`)
}

// R-1：映射键用自有属性写入，__proto__ 等键不丢且不污染原型
{
  const block = parseYaml('__proto__: 1\nsafe: 2\n')
  assert.equal(Object.prototype.hasOwnProperty.call(block, '__proto__'), true, '__proto__ 键不得丢失')
  assert.equal(block['__proto__'], 1)
  assert.equal(block.safe, 2)

  const nested = parseYaml('__proto__:\n  polluted: true\nsafe: 1\n')
  assert.equal(Object.prototype.hasOwnProperty.call(nested, '__proto__'), true)
  assert.equal(nested['__proto__'].polluted, true)
  assert.equal({}.polluted, undefined, '__proto__ 不得污染 Object.prototype')

  const flow = parseYaml('root: {__proto__: 3, x: 4}\n').root
  assert.equal(Object.prototype.hasOwnProperty.call(flow, '__proto__'), true)
  assert.equal(flow['__proto__'], 3)
  assert.equal(flow.x, 4)
}

console.log('yaml-mini 回归用例通过：超子集语法抛错、__proto__ 键保留且合法子集解析一致')
