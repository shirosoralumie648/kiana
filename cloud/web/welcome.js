const id = name => document.getElementById(name);
const text = (zh,en) => document.documentElement.lang === 'en' ? en : zh;
const platform = id('platform');
const family = navigator.platform.toLowerCase();
platform.value = /win/u.test(family) ? 'windows' : /mac/u.test(family) ? 'macos'
  : /linux/u.test(family) && !/android/u.test(navigator.userAgent.toLowerCase()) ? 'linux' : 'unsupported';
const base = 'https://github.com/shirosoralumie648/kiana/releases/latest/download/';
const command = () => {
  if (platform.value === 'unsupported') return '';
  const origin = location.origin;
  if (platform.value === 'windows') return [
    "Invoke-WebRequest -Uri '" + base + "install.ps1' -OutFile install.ps1",
    '.\\install.ps1', "$env:KIANA_API_BASE_URL = '" + origin + "'", 'kiana login --device-code'
  ].join('\n');
  return [
    'curl -fL ' + base + 'install.sh -o install.sh',
    'bash install.sh',
    "KIANA_API_BASE_URL='" + origin + "' kiana login --device-code"
  ].join('\n');
};
function render() {
  for (const [key,zh,en] of [
    ['intro','在网页里交代任务、确认审批并查看工作进度。','Dispatch work, review approvals, and follow progress in your browser.'],
    ['start','使用 GitHub 登录','Sign in with GitHub'],['installation','安装终端','Install the terminal'],
    ['install-title','安装终端','Install the terminal'],['platform-label','系统','Operating system'],
    ['privacy-link','隐私说明','Privacy'],['privacy-title','隐私说明','Privacy'],
    ['privacy-copy','执行发生在你授权的设备和项目目录内。云端保存账号、设备、对话、工单和回执摘要，用于跨设备工作。项目目录、执行日志和上游模型密钥不对网页公开。备份内容在终端加密后上传。使用联网搜索时，搜索词会发送给你所选的模型服务商（如 Anthropic、OpenAI 或 Google）；Kiana 只记录搜索次数和费用，不保存搜索词、网址和搜索结果。',
      'Work runs on the devices and project directories you authorize. The cloud stores account and device records, conversations, tickets and receipt summaries for use across devices. The console has no access to project directories, execution logs or upstream model keys. The terminal encrypts backups before upload. When web search is used, search terms are sent to the model provider you chose (such as Anthropic, OpenAI or Google); Kiana records only the search count and cost, not search terms, URLs or search results.'],
    ['copy','复制','Copy'],['language-toggle','English','简体中文']
  ]) id(key).textContent = text(zh,en);
  const current = command();
  id('command').textContent = current || text('请选择一台 Linux、macOS 或 Windows 工作机安装。','Install on a Linux, macOS, or Windows computer.');
  id('copy').hidden = !current;
}
platform.addEventListener('change',render);
id('copy').addEventListener('click',async () => {
  try {
    await navigator.clipboard.writeText(command());
    id('copy-status').textContent = text('已复制。','Copied.');
  } catch {
    id('copy-status').textContent = text('请选中命令并手动复制。','Select and copy the commands.');
  }
});
id('language-toggle').addEventListener('click',() => document.dispatchEvent(new CustomEvent('console-set-preferences',{
  detail:{lang:text('en','zh-CN'),localOnly:true}
})));
document.addEventListener('console-preferences',render);
render();
