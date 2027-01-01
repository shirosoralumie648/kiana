// Localize host interface strings only. User content and historic replies are data.
'use strict';
window.pmText = (zh,en) => document.documentElement.lang === 'en' ? en : zh;
document.addEventListener('DOMContentLoaded', () => {
  const copy = {
    '将这份草稿交给另一台已登录的浏览器':'Hand this draft to another signed-in browser',
    '仅主动选择的文字会以明文暂存在账号云数据库，30 分钟后不可领取；到期清理每 15 分钟尝试，故障时可能延迟。可在这里撤销。接收不等于发送，发送前须重新核对项目、设备和权限。':
      'Only text you choose to hand off is stored temporarily as plain text in your account’s cloud database. Pickup expires after 30 minutes. Cleanup runs every 15 minutes and may be delayed by service errors. You can revoke the handoff here. Picking up a draft does not send it. Review the project, device and permissions before sending.',
    '接收浏览器':'Receiving browser','核对并交接当前草稿':'Review and hand off this draft','刷新交接':'Refresh handoffs',
    '核对此前提交后解除交接限制':'Unlock handoffs after reviewing past submissions','恢复交接文字':'Restore handoff text',
    '恢复本机原稿':'Restore local original','查看已撤销的交接文字':'View revoked handoff text',
    '删除已保存的交接文字':'Delete saved handoff text','保留文字并解除失效交接':'Keep text and detach invalid handoff',
    '本次浏览器会话保留未发送草稿':'Keep unsent drafts for this browser session',
    '个人管家':'Assistant','连接中':'Connecting','你的个人管家':'Your assistant',
    '正在打开工作台…':'Opening your workspace…','使用 GitHub 登录':'Sign in with GitHub',
    '重新连接':'Reconnect','你好':'Hello','，从哪件事开始？':', what would you like to do?',
    '有哪些项目':'Which projects are available?','查看进度':'Check progress','帮助':'Help',
    '自动选择 · 只读':'Automatic · Read-only','任务由你授权的设备执行':'Work runs on your authorized devices',
    '工作清单':'Work list','进行中':'Active','需要你':'Needs attention','记录':'History','对话':'Conversation',
    '核对操作':'Review action','请向下滚动，核对完整内容后确认。':'Scroll down to review the full action before confirming.',
    '返回':'Back','确认':'Confirm','本次派工':'Dispatch settings','项目与设备':'Project and device','权限上限':'Permission ceiling',
    '只读':'Read-only','允许写入':'Allow writes','允许写入和执行':'Allow writes and commands',
    '允许写入、执行和联网':'Allow writes, commands and network access',
    '验收条件':'Acceptance criteria','提交后仅对这条消息生效。设备会再次核对权限和必要的审批。':
      'These settings apply to this message. The device will also check permissions and approvals.',
    '重置':'Reset','完成':'Done','管家设置':'Assistant settings','账号默认项目':'Default project',
    '管家规划模型':'Planning model','只读提案':'Read-only proposals','确认后派工':'Review before dispatch',
    '自动派工':'Auto-dispatch','检查通知设置…':'Checking notification settings…','通过验收的工单':'Accepted tickets',
    '逐项提醒':'Notify for each ticket','减少这类提醒，合并两分钟内的交付':'Group accepted tickets over two minutes',
    '稍后看，普通交付推迟十分钟':'Delay routine delivery notifications for ten minutes',
    '审批、失败和待复核仍会立即提醒。设置只对本次浏览器登录有效。':
      'Approvals, failures and review requests still notify immediately. Settings apply to this sign-in.',
    '订阅后，本次登录期间可接收审批、完成和复核提醒。':'Enable notifications for approvals, completion and review during this sign-in.',
    '启用模型后，近期对话、工单摘要、项目别名和简介、在线设备名与权限会发给托管模型，消耗账号额度。设置在账号内同步。写入、执行或联网的提案始终需要确认。':
      'When enabled, hosted planning can receive recent conversation, ticket summaries, project aliases and descriptions, and online device names and permissions. It uses your account quota. Proposals to write, run commands or connect to the network still require confirmation.',
    '账号用量':'Account usage','加密备份':'Encrypted backups','设备配对':'Pair device','退出登录':'Sign out',
    '和管家对话':'Talk to the assistant','消息':'Message','发送':'Send','工单':'Tickets','工作台':'Workspace','派工选项':'Dispatch options',
    '交代任务，或用 @项目名 指定项目…':'Describe a task or use @project to select it…',
    '每行一项，可留空。例如 file:README.md exists':'Optional, one per line. Example: file:README.md exists',
    '审批确认':'Approval confirmation','每次都要':'Every time','5 分钟':'5 minutes','15 分钟':'15 minutes','1 小时':'1 hour',
    '这台设备不支持通行密钥。':'This device does not support passkeys.',
    '在支持的设备上重新登录后再批准':'Sign in again on a supported device to approve',
    '或回到执行设备处理。':'Or handle it on the executor device.',
    '现在按规则派工，配上规划模型后能拆任务、挑设备。':'Dispatch follows the rules now; add a planning model to split tasks and pick devices.',
    '配置规划模型':'Set up a planning model','模型目录':'Model catalog','知道了':'Got it'
  };
  const staticRows = [];
  for (const root of [...document.body.children]) {
    if (root.matches('.console-side,.console-bar,.console-skip,script') || root.tagName === 'DIALOG' && root.className === 'console-palette') continue;
    const walk = document.createTreeWalker(root,NodeFilter.SHOW_TEXT);
    while (walk.nextNode()) {
      const node = walk.currentNode;
      const original = node.textContent.trim();
      if (Object.hasOwn(copy,original)) staticRows.push([node,original,null]);
    }
    for (const el of [root,...root.querySelectorAll('[aria-label],[title],[placeholder]')]) {
      for (const attr of ['aria-label','title','placeholder']) {
        const original = el.getAttribute(attr);
        if (Object.hasOwn(copy,original)) staticRows.push([el,original,attr]);
      }
    }
  }
  const render = () => {
    for (const [node,original,attr] of staticRows) {
      const value = pmText(original,copy[original]);
      if (attr) node.setAttribute(attr,value); else node.textContent = value;
    }
    document.title = pmText('个人管家 · Kiana Work','Assistant · Kiana Work');
  };
  document.addEventListener('console-preferences',render);
  render();
});
