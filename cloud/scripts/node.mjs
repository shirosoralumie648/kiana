// deploy.mjs / doctor.mjs / package.mjs 用 import.meta.main 判断自己是不是 CLI 入口。
// Node 24.2 之前没有这个属性，脚本被加载后会静默退出 0，什么都不做。
export const MIN_NODE = '24.2';

export function nodeVersionProblem(
  version = process.versions.node,
  hasMain = import.meta.main !== undefined,
) {
  if (!hasMain) {
    return (
      '需要 Node.js ' +
      MIN_NODE +
      ' 或更高版本（当前 Node ' +
      version +
      ' 不支持 import.meta.main）。请升级 Node.js 后再运行。'
    );
  }
  const [major, minor] = version.split('.').map(Number);
  if (!(major > 24 || (major === 24 && minor >= 2))) {
    return (
      '需要 Node.js ' + MIN_NODE + ' 或更高版本（当前 Node ' + version + '）。请升级 Node.js 后再运行。'
    );
  }
  return null;
}

export function requireNode() {
  const problem = nodeVersionProblem();
  if (problem) {
    console.error(problem);
    process.exit(1);
  }
}
