// 「只认最新一次」：定时刷新时请求会重叠——上一次还没回来，下一次已经发出去了。
// 晚回来的旧应答不能覆盖新数据，旧请求的失败也不该盖住新请求的结果。

/**
 * 一种数据一个闸门。
 *
 * @returns {{ send(pull: () => Promise, use: (answer: any) => void, fail: (error: Error) => void): Promise<void> }}
 *   `pull` 发请求。应答到手时如果它仍是最新的一次，就调 `use(应答)`；
 *   出错时如果它仍是最新的一次，就调 `fail(错误)`。`send` 自己从不拒绝。
 */
export function latestRequests() {
  let sent = 0;
  return {
    async send(pull, use, fail) {
      const current = ++sent;
      try {
        const answer = await pull();
        if (current === sent) use(answer);
      } catch (error) {
        if (current === sent) fail(error);
      }
    },
  };
}
