// 造页面元素的小工具。整个网页只有这里调用 `document.createElement`。
// 文字一律经 `textContent` 写进去：事件消息是守护进程给的，不能当成 HTML 来解释。

/**
 * 一个元素。
 * @param string tag       标签名
 * @param string className 类名；不需要就传空字符串
 * @param string? text     文字；没有就是 `null`
 * @param Node[] children  子元素，按顺序接在后面；`null` 与 `undefined` 会被跳过
 */
export function el(tag, className, text, ...children) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text != null) node.textContent = text;
  node.append(...children.filter((child) => child != null));
  return node;
}

/** 按名字取页面里的元素。名字写错了在这里就抛，比悄悄拿到一个 `null`、随后在别处报错强。 */
export function byId(id) {
  const node = document.getElementById(id);
  if (!node) throw new Error(`页面里没有 id 为 ${id} 的元素`);
  return node;
}
