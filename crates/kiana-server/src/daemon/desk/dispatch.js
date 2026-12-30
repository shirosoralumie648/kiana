// Owner-only desk controls. Rendering the timeline, polling or opening a
// proposal never submits it. Confirmation sends only the opaque review token.
'use strict';
function setupDispatch({$, node, pair, request, refresh, current, disconnect, draft, plan, composing, warn, run, project}) {
  const dialog = $('#dispatch-dialog'), body = $('#dispatch-body'), actions = $('#dispatch-actions');
  const stream = $('#messages'), review = $('#dispatch-review'), summary = $('#progress-toggle');
  const result = $('#dispatch-result');
  const stamp = n => new Date(n).toLocaleString('zh-CN',{hour12:false});
  const liveProgress = report => {
    const status = {
      starting:'由工具报告 · 准备中',running:'由工具报告 · 运行中',
      finalizing:'由工具报告 · 收尾中，等待结果',
      settling:'本次工具调用已结束，等待 Work 结果',
      inconsistent:'工具回报不一致，当前进度未知',
      stale:'工具回报已过期，当前进度未知',unknown:'运行中，进度未知'
    }[report?.status];
    if (!status) return '';
    const count = Number.isInteger(report.current) && Number.isInteger(report.total)
      ? ' · ' + report.current + '/' + report.total : '';
    const updated = Number.isInteger(report.updatedAtMs) ? ' · 最近更新 ' + stamp(report.updatedAtMs) : '';
    return status + count + updated;
  };
  let pending = null, busy = false, previous = '', showing = '', focusId = '', latest = '';
  const labels = {accepted:'已通过验收',accepted_manual:'人工收下记录',needs_review:'需要核对',failed:'派工失败'};
  const button = (text, perform, primary = false) => {
    const b = node('button',text,primary ? 'dispatch-primary' : '');
    b.type = 'button';
    b.onclick = perform;
    return b;
  };
  const ticket = id => current().view?.portfolio.tickets.find(t => t.id === id);
  function deliveryText(card) {
    const lines = [];
    for (const item of [card, ...(card.parallel || [])]) {
      const plan = item.delivery;
      if (!plan) continue;
      if (item !== card) lines.push('并行项目 ' + item.project + ' · ' + item.objective, '验收要求 ' + item.checks.join('、'));
      lines.push('交付物　' + plan.deliverable);
      if (Array.isArray(plan.userExclusions)) {
        lines.push('你明确禁止　' + (plan.userExclusions.join('、') || '无'));
        const guarded = item => item.trim().startsWith('protect-file:') || item.trim() === 'protect-tests:v1';
        const protectedFiles = plan.outOfScope.filter(guarded);
        const guidance = plan.outOfScope.filter(item => !guarded(item) && !plan.userExclusions.includes(item.trim()));
        if (protectedFiles.length) lines.push('额外文件保护（参与验收）　' + protectedFiles.join('、'));
        if (guidance.length) lines.push('管家补充（仅提示助手）　' + guidance.join('、'));
      } else {
        lines.push('不做　' + (plan.outOfScope.join('、') || '无'));
      }
      lines.push(plan.explanation);
      if (plan.sources.length) lines.push('参考资料（不授予权限）　' + plan.sources.join('、'));
    }
    return lines.join('\n');
  }
  function close() {
    pending = null;
    showing = focusId = '';
    body.replaceChildren();
    actions.replaceChildren();
    dialog.close();
  }
  function clear() {
    close();
    busy = false;
    previous = latest = '';
    stream.replaceChildren();
    summary.hidden = result.hidden = review.hidden = true;
    result.textContent = summary.textContent = '';
  }
  function page(mode,title) {
    showing = mode;
    $('#dispatch-status').textContent = '';
    $('#dispatch-title').textContent = title;
    body.replaceChildren();
    actions.replaceChildren();
    if (!dialog.open) dialog.showModal();
    body.scrollTop = 0;
  }
  function field(label,value) {
    body.append(node('h3',label),node('p',value));
  }
  function coverage(rows,checks,receipt,project) {
    if (!rows?.length) return;
    body.append(node('h3','要求与检查' + (project ? ' · ' + project : '')));
    for (const row of rows) {
      const details = document.createElement('details');
      const ref = row.checkNumber;
      details.append(node('summary',row.label + ' · ' + row.requirement),node('p',row.reason));
      if (ref) details.append(node('p','验收 ' + ref + '　' + checks[ref-1]));
      if (row.clause) details.append(node('p',row.clause));
      if (receipt?.runId && (ref || row.clause)) {
        const p = receipt.progress;
        const result = ref ? p?.checkResults?.[ref-1] : null;
        details.append(node('p','本次 Run　' + receipt.runId + '\nWork 修订　' + (p?.revision ?? '缺失') +
          '\n工作区版本　' + (p?.workspaceRevision || '未记录') +
          '\n检查结果　' + (result ? result.family + ' · ' + result.status : row.clause ? row.label : '未收到')));
      }
      body.append(details);
    }
  }
  async function post(fields,success) {
    if (busy || !current().view) return;
    const start = current().connection;
    busy = true;
    warn('');
    try {
      const response = await request('dispatch',fields);
      if (current().connection !== start) return;
      if (response.status === 401) return disconnect();
      if (!response.ok) {
        if (fields.action === 'edit') {
          $('#dispatch-status').textContent = await response.text();
          return;
        }
        if (fields.action !== 'preview' || showing !== 'note') close();
        warn('派工卡不可用。请核对会话、项目约定和工单状态。');
        return;
      }
      const data = await response.json();
      if (current().connection === start) success(data);
    } catch {
      if (current().connection === start && fields.action === 'edit' && pending) {
        const {revision,recoveryToken,note} = pending;
        try {
          const response = await request('dispatch',{action:'recover',revision,recovery_token:recoveryToken});
          if (current().connection !== start) return;
          if (response.status === 401) return disconnect();
          if (response.ok) {
            const data = await response.json();
            if (current().connection !== start) return;
            if (data.revision !== current().view?.revision) { close(); return; }
            showCard(data,note);
            $('#dispatch-status').textContent = '当前卡已重新读取，编辑请求可能仍在处理，请核对后再确认。';
            return;
          }
        } catch { /* The result remains unknown. */ }
        close();
        warn('编辑结果不明，未启动派工。请重新打开派工卡并核对；未确认的编辑可能丢失。');
      } else if (current().connection === start) {
        close();
        warn('无法确认请求结果，请查看进行中。不会自动重试。');
      }
    } finally {
      if (current().connection === start) {
        busy = false;
        if (fields.action !== 'preview' && fields.action !== 'edit') await refresh();
      }
    }
  }
  function decide(choice,edit) {
    if (!pending || busy) return;
    if (edit && !pending.card.parent && composing()) {
      $('#dispatch-status').textContent = '对话输入框中已有草稿，请先处理。';
      return;
    }
    const {card,revision,token,note} = pending;
    post({action:'resolve',choice,token,revision}, data => {
      close();
      result.textContent = data.message;
      result.hidden = false;
      if (edit && card.parent) {
        const original = ticket(card.parent);
        if (original) follow(original,note);
        else warn('原工单已不可用。');
      } else if (edit) {
        const text = '项目 ' + card.project + '，目标为 ' + card.objective +
          '\n验收要求为 ' + card.checks.join('、') + '\n前置工单为 ' + (card.after.join('、') || '无') + '\n' + deliveryText(card);
        if (edit === 'plan') plan('只读，请只出计划，不要派工。' + text);
        else draft(text + '\n请按以下要求调整派工卡。');
      }
    });
  }
  function preview(id,note) {
    const view = current().view;
    if (!view || view.pending != null) return warn('请等待当前对话完成。');
    post({action:'preview',revision:view.revision,id,note},data => {
      if (data.revision !== current().view?.revision) return;
      showCard(data,note);
    });
  }
  function showCard(data,note) {
      pending = {...data,note};
      const {card,policy,deferred} = data;
      page('card','核对派工卡');
      $('#dispatch-status').textContent = '尚未启动 · 本次核对两分钟内有效';
      field('项目',card.project);
      if (!card.linked) field('尚未登记','先在项目目录运行 kiana work link ' + card.project + '，然后重新提出要求。');
      else if (data.modelBindingUnavailable) field('无法开始','当前执行器不支持绑定所选模型，可仅入队。');
      else if (!data.model) field('尚未选择模型','请先选择模型，再打开派工卡。');
      else if (!policy) field('未授权执行','请在终端用 --project-dir 指定接单项目，并按需提供上游目录。');
      else {
        if (data.permissionWarning) body.append(node('p',data.permissionWarning,'dispatch-warning'));
        if (data.model) field('接单会话模型',data.model.provider + ' / ' + data.model.id);
        field('执行权限与预算',policy.mode + ' · 会话上限 ' + policy.budget + ' · 路由 ' + policy.engagement +
          '\n走项目 PM 时，规划和执行共享 ' + policy.projectPmBudget + ' token 上限。');
      }
      if (card.assignment) field('团队分工',card.assignment.member + ' · 仅限工具 ' + card.assignment.tools.join('、'));
      if (card.parent) field('关联原工单',card.parent);
      field('目标',card.objective);
      if (!card.ticket && !card.parent && !card.parallel?.length && card.objectiveItem) {
        const objective = card.objectiveItem;
        const applyObjective = kind => {
          const text = window.prompt(kind === 'edit_objective' ? '修改目标' : '写下对目标的意见', kind === 'edit_objective' ? objective.text : '');
          if (text === null) return;
          const {revision,token,note} = pending;
          post({action:'edit',revision,token,operation:{kind,id:objective.id,text}}, updated => showCard(updated,note));
        };
        body.append(button('修改目标',()=>applyObjective('edit_objective')),button('批注目标',()=>applyObjective('note_objective')));
      }
      if (card.delivery) field('交付范围',deliveryText(card));
      field('验收条件',card.checks.map((v,i) => (i+1) + '. ' + v).join('\n'));
      if (!card.ticket && !card.parent && !card.parallel?.length && card.checkItems) {
        const apply = operation => {
          const {revision,token,note} = pending;
          post({action:'edit',revision,token,operation}, updated => showCard(updated,note));
        };
        body.append(button('新增验收条件',()=>{
          const text = window.prompt('填写新的验收条件');
          if (text !== null) apply({kind:'add',text});
        }));
        card.checkItems.forEach((item,i,items) => {
          const row = node('div');
          row.append(node('p',(i+1) + '. ' + item.text));
          row.append(button('修改',()=>{
            const text = window.prompt('修改这条验收条件',item.text);
            if (text !== null) apply({kind:'edit',id:item.id,text});
          }),button('批注',()=>{
            const text = window.prompt('写下对这条的意见');
            if (text !== null) apply({kind:'note',id:item.id,text});
          }),button('删除',()=>{
            if (window.confirm('删除这条验收条件？意见会保留。')) apply({kind:'delete',id:item.id});
          }));
          if (i > 0) row.append(button('上移',()=>apply({kind:'move',id:item.id,before:items[i-1].id})));
          if (i+1 < items.length) row.append(button('下移',()=>apply({kind:'move',id:item.id,before:items[i+2]?.id || null})));
          body.append(row);
        });
        for (const opinion of card.opinions || []) body.append(node('p','意见：' + (opinion.note || opinion.before + ' → ' + (opinion.after || '已删除'))));
      }
      coverage(card.coverage,card.checks);
      (card.parallelCoverage || []).forEach((rows,i) => coverage(rows,card.parallel[i].checks,null,card.parallel[i].project));
      field('前置工单',card.after.join('\n') || '无');
      if (card.parallel) field('本次仅入队','逐项授权后才可接单。批量执行还要检查目录和工作树。');
      else if (deferred) field('本次仅入队','前置通过后，请在进行中再次确认。');
      if (card.charter?.goal) {
        field('项目约定',card.charter.goal);
        field('约束',card.charter.constraints.join('\n') || '无');
        field('禁止事项',card.charter.mustNot.join('\n') || '无');
      }
      actions.append(button(card.ticket ? '返回' : '放弃',()=>decide('discard')));
      if (card.parent) {
        actions.append(button('修改要求',()=>decide('discard','edit')));
      } else if (!card.ticket) {
        actions.append(button('改一下',()=>decide('discard','edit')),button('只出计划',()=>decide('discard','plan')));
      }
      if (card.linked && policy) {
        if (!deferred && !card.ticket) actions.append(button('仅加入清单',()=>decide('queue')));
        actions.append(button(deferred ? '入队等待' : '开始',()=>decide('start'),true));
      } else if (card.linked && !card.ticket) {
        actions.append(button('仅加入清单',()=>decide('queue'),true));
      }
  }
  function follow(row,initial = '') {
    if (row.assignment) { close(); run(row.assignment.run); return; }
    const retry = row.state === 'failed';
    page('note', retry ? '重试要求' : '返工要求');
    field('原工单',row.project + ' · ' + row.id + '\n' + row.objective);
    const note = node('textarea');
    note.placeholder = '写明这次需要完成什么…';
    note.rows = 4;
    note.value = initial;
    note.maxLength = 2048;
    note.setAttribute('aria-label','追加要求');
    body.append(note);
    actions.append(button('取消',close),button('生成新派工卡',() => {
      if (!note.value.trim() || new TextEncoder().encode(note.value).length > 2048) {
        $('#dispatch-status').textContent = '请填写不超过 2048 字节的要求。';
        return;
      }
      preview(row.id,note.value.trim());
    },true));
    note.focus();
  }
  function reportLabel(row,state) {
    return state === 'accepted_manual' && row.activity?.deskConfirmation ? '由你确认收下' : labels[state];
  }
  function options(row,container,detail) {
    if (detail) container.append(button('项目进展',()=>{close();project(row.id);}));
    if (row.state === 'queued' && !row.waitingFor.length && !row.outdated) {
      container.append(button('核对派工卡',()=>preview(row.id),true));
    }
    if (!labels[row.state]) return;
    if (row.state === 'accepted_manual') {
      if (!detail) container.append(button('查看详情',()=>details(row.id)));
      return;
    }
    const delivered = row.state === 'accepted';
    if (!detail) container.append(button(delivered ? '查看改动' : row.state === 'failed' ? '查看日志' : '查看原因',()=>details(row.id)));
    if (!row.outdated) container.append(button(row.assignment ? '团队处理' : row.state === 'failed' ? '重试…' : '返工…',()=>follow(row)));
    if (row.activity?.reports?.some(r => r.state === row.state && !r.read)) {
      container.append(button(delivered ? '收下' : '放弃',() => post({action:'read',id:row.id,state:row.state},()=>{
        close();
        result.hidden = false;
        result.textContent = '已标为已读，项目验收结论保持不变。';
      }),delivered));
    }
  }
  function details(id) {
    const row = ticket(id);
    if (!row) return close();
    page('detail','工单详情');
    focusId = id;
    field(row.project + ' · ' + row.delivery, row.objective);
    field('工单',row.id);
    if (row.activity?.parent) field('关联原工单',row.activity.parent);
    field('验收要求',row.checks.join('\n'));
    coverage(row.coverage,row.checks,row.receipt);
    const events = [stamp(row.createdAtMs) + '  已入队'];
    if (row.activity?.startedAtMs) events.push(stamp(row.activity.startedAtMs) + '  项目已接单');
    for (const r of row.activity?.reports || []) events.push(stamp(r.atMs) + '  ' + reportLabel(row,r.state));
    field('时间线',events.join('\n'));
    if (row.waitingFor.length) field('等待前置验收',row.waitingFor.join('\n'));
    const reported = liveProgress(row.toolProgress);
    if (reported) field('执行进度',reported);
    const p = row.receipt?.progress;
    if (p?.operations) {
      const {writes,edits,commands,failed} = p.operations;
      field('改动摘要','内置工具成功写入 ' + writes + ' 次、编辑 ' + edits + ' 次、运行命令 ' + commands +
        ' 次。工具失败、中断或超时 ' + failed + ' 次。');
    }
    if (p?.checkResults?.length) field('验收结果',p.checkResults.map((r,i) => (i+1) + '. ' + r.family + ' · ' + r.status).join('\n'));
    if (p?.workspaceRevision) field('候选版本',p.workspaceRevision);
    if (row.state === 'needs_review' || row.state === 'failed') field('下一步','请检查项目记录中的拒绝、澄清或故障原因。重试需要再次确认。');
    if (row.receipt) field('项目回执与验收记录',JSON.stringify(row.receipt,null,2));
    else if (row.state !== 'queued') field('执行记录','项目尚未提供执行记录。');
    options(row,actions,true);
  }
  function approval(card) {
    page('approval','需要你 · 项目审批');
    focusId = card.requestId;
    field('项目和工具',card.project + ' · ' + card.tool);
    field('参数摘要',card.summary);
    field('原因',card.reason);
    field('工单',card.ticketId);
    field('Work 和 Run',card.workId + ' · ' + card.runId);
    field('请求编号',card.requestId);
    field('超时自动拒绝',stamp(card.expiresAt));
    if (card.allowTicket) field('本次派工范围','限这一张工单的当前 Run，高风险操作仍需单独确认。');
    const reason = document.createElement('input');
    reason.placeholder = '拒绝时请填写说明';
    reason.setAttribute('aria-label','拒绝说明');
    reason.maxLength = 512;
    body.append(reason);
    async function answer(decision) {
      if (busy || showing !== 'approval' || focusId !== card.requestId) return;
      const text = reason.value.trim();
      if (decision === 'deny' && (!text || new TextEncoder().encode(text).length > 512)) {
        $('#dispatch-status').textContent = '请填写拒绝说明，限 512 字节。';
        reason.focus();
        return;
      }
      const start = current().connection;
      busy = true;
      try {
        const response = await request('approvals', {requestId:card.requestId, ticketId:card.ticketId,
          decision, reason:decision === 'deny' ? text : undefined});
        if (current().connection !== start) return;
        if (response.status === 401) return disconnect();
        if (showing === 'approval' && focusId === card.requestId) close();
        if (!response.ok) warn('请求已变化或无法处理。请重新核对审批。');
        else {
          result.textContent = {deny:'已拒绝，原因已送达执行者。',once:'已允许这一次。',ticket:'已允许本次派工，授权随本次运行结束。'}[decision];
          result.hidden = false;
        }
      } catch {
        if (current().connection === start) warn('无法确认审批结果，请刷新后核对。不会自动重试。');
      } finally {
        if (current().connection === start) { busy = false; await refresh(); }
      }
    }
    actions.append(button('稍后处理',close),button('拒绝并说明',()=>answer('deny')));
    if (card.allowTicket) actions.append(button('本次派工都允许',()=>answer('ticket')));
    if (card.allowOnce) actions.append(button('允许这一次',()=>answer('once'),true));
  }
  function progress() {
    const data = current().view?.progress;
    if (!data) return;
    page('progress','进行中');
    for (const [group,label] of [['action','需要你'],['working','在做'],['delivered','已交付 · 近 7 天']]) {
      const items = data.items.filter(row => row.group === group);
      const cards = group === 'action' ? current().view?.approvals || [] : [];
      body.append(node('h3',label + '  ' + (items.length + cards.length)));
      for (const card of cards) {
        const control = button(card.project + ' · ' + card.tool + ' 需要审批',()=>approval(card));
        control.append(node('small',card.summary));
        body.append(control);
      }
      for (const item of items) {
        const control = button(item.title,()=> {
          if (item.project) details(item.id);
          else { close(); run(item.id); }
        });
        control.append(node('small',item.detail));
        body.append(control);
      }
    }
    if (!data.items.length && !current().view?.approvals?.length) field('暂无工作','向管家交代一件事，或在团队里创建任务。');
  }
  function update(view) {
    review.hidden = !view.dispatch;
    if (pending && (pending.revision !== view.revision || !pending.card.ticket && !pending.card.parent && !view.dispatch)) close();
    const p = view.progress;
    summary.hidden = !p;
    const cards = view.approvals || [];
    if (showing === 'approval' && !cards.some(card => card.requestId === focusId)) close();
    if (p) summary.textContent = '需要你 ' + (p.action + cards.length) + ' · 在做 ' + p.working + ' · 今天交付 ' + p.today + '  ›';
    const now = JSON.stringify([p,view.portfolio.tickets,cards]);
    if (latest !== now && (showing === 'progress' || showing === 'detail')) {
      const scroll = body.scrollTop;
      if (showing === 'progress') progress();
      else details(focusId);
      body.scrollTop = scroll;
    }
    latest = now;
    const events = view.portfolio.tickets.flatMap(row => (row.activity?.reports || [])
      .filter(r => !r.read).map(r => ({row,r}))).sort((a,b)=>a.r.atMs-b.r.atMs);
    const signature = JSON.stringify([view.revision,events.map(({row,r})=>[row.id,r.state,r.atMs,row.state,row.outdated])]);
    if (previous !== signature) {
      previous = signature;
      const items = view.messages.map(([q,a],i)=>({at:view.messageTimes[i],el:pair(q,a)}));
      for (const {row,r} of events) {
        const card = node('article',undefined,'job delivery');
        card.append(node('strong','系统 · ' + row.project + ' · ' + reportLabel(row,r.state)),node('small',stamp(r.atMs)),node('p',row.objective));
        const controls = node('div',undefined,'actions');
        if (r.state === row.state) options(row,controls,false);
        else controls.append(button('知道了',()=>post({action:'read',id:row.id,state:r.state},()=>{})));
        card.append(controls);
        items.push({at:r.atMs,el:card});
      }
      stream.replaceChildren(...items.sort((a,b)=>a.at-b.at).map(item=>item.el));
      if (view.pending != null) stream.append(pair(view.pending,null,view.stopping));
      requestAnimationFrame(()=>{ $('#scroll').scrollTop = $('#scroll').scrollHeight; });
    }
    $('#welcome').hidden = events.length > 0 || !!view.messages.length || view.pending != null;
  }
  const exit = () => pending ? decide('discard') : close();
  $('#dispatch-close').onclick = exit;
  dialog.oncancel = e => { e.preventDefault(); exit(); };
  review.onclick = () => preview();
  summary.onclick = progress;
  return {clear,update};
}
