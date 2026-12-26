// The normal read-only view never loads facts. Fetch them only on the
// private tab, and forget them on tab changes, disconnect and dismissal.
'use strict';
function setupSettings({$, node, request, refresh, disconnect, draft, composing}) {
  const dialog = $('#settings-panel');
  const body = $('#settings-body');
  const note = $('#settings-status');
  const tabs = ['runtime','preferences','memory','agenda'];
  let version = 0;

  function status(text = '', problem = false) {
    note.textContent = text;
    note.classList.toggle('problem', problem);
  }
  function clear() {
    version++;
    body.replaceChildren();
    status();
  }
  function close() {
    clear();
    dialog.close();
  }
  function button(text, onClick, cls) {
    const b = node('button', text, cls);
    b.type = 'button';
    b.onclick = onClick;
    return b;
  }
  function field(name, control) {
    const label = node('label', name);
    label.append(control);
    return label;
  }
  function input(options) {
    return Object.assign(node('input'), {autocomplete:'off', spellcheck:false}, options);
  }
  function table(heading, items) {
    const rows = node('dl');
    for (const [key, value] of items) {
      const label = typeof value === 'boolean' ? (value ? '开' : '关') : (value ?? '未知');
      rows.append(node('dt', key), node('dd', String(label)));
    }
    body.append(node('h3', heading), rows);
  }
  function runtime({model,telemetry,workEngagement}) {
    if (model) {
      const catalogs = {seed:'基础目录',discovered:'网关发现',override:'本机覆盖',define:'自定义模型',unlisted:'目录外'};
      table('当前模型', [
        ['渠道与模型',model.provider + ' / ' + model.id],['协议',model.api],
        ['目录来源',catalogs[model.catalogSource] ?? model.catalogSource],['上下文窗口',model.contextWindow],
        ['输出上限',model.maxTokens],['推理能力',model.reasoning == null ? '未知' : model.reasoning ? '支持' : '不支持'],
      ]);
      const a = model.adapter;
      if (a) {
        table('接口适配', [
          ['上限字段',a.outputLimitField ?? '省略'], ['严格工具格式',a.supportsStrictTools],
          ['长缓存',a.supportsLongCacheRetention], ['流式用量',a.supportsUsageInStreaming],
          ['工具搜索',a.supportsToolSearch], ['温度参数',a.supportsTemperature],
        ].filter(([,v]) => v !== undefined));
      }
    } else {
      body.append(node('h3','选择对话模型'),
        node('p','可以先查看项目进展。启用个人设置后，即使没有模型也能管理待办和记忆。'),
        node('p','1. 需要登录时，在工作台主机的终端把 PROVIDER 换成渠道名，例如 openai。已登录或使用免认证服务可跳过。请勿把密钥发到对话中。'),
        node('code','kiana auth login --provider PROVIDER'),
        node('p','2. 查看可用模型。前两列是渠道和模型名。'),
        node('code','kiana --list-models'),
        node('p','3. 复制要保留的草稿。关闭工作台后，用列表中的渠道和模型名重新启动，按需加回原来的授权参数。'),
        node('code','kiana work --web --model PROVIDER/MODEL_ID'));
    }
    const report = {offline:'离线跳过',disabled:'已关闭',no_endpoint:'未配置服务地址',allowed:'允许上报'};
    const attribution = telemetry.attributionSource === 'environment' ? '环境变量' : '本机设置';
    table('遥测与隐私', [
      ['OTLP 导出',telemetry.exportSignals.join('、') || '关闭'],
      ['内容采集',(telemetry.contentCapture ? '开' : '关') + '（上限 ' + telemetry.contentCaptureMaxChars + ' 字符）'],
      ['日志桥接',telemetry.logBridge],['安装统计偏好',telemetry.installPreference],
      ['安装上报策略',report[telemetry.installReportPolicy]],
      ['模型请求归因',(telemetry.attributionEnabled ? '开' : '关') + '（' + attribution + '）'],
      ['自动归因头',telemetry.attributionHeaders.join('、') || '无'],
      ['分析偏好',telemetry.analyticsPreference],
    ]);
    table('项目派工', [
      ['策略',workEngagement.policy],['项目 PM 预算',workEngagement.projectPmBudget + ' tokens'],
    ]);
    body.append(node('p','这些选项来自本机会话。模型服务和遥测接收方是否正常，仍需核对各自的回执。'));
  }
  function disabled() {
    body.append(node('p','要在网页修改偏好、管理记忆或个人安排，请在终端关闭本次服务，使用以下命令重新启动。'),
      node('code','kiana work --web --personal-settings'),
      node('p','开启后，持有本次链接的人可以阅读和更改个人记忆与安排。请只在自己的设备上使用。'));
  }
  function preferences(data) {
    const {report, inbox, revision} = data.preferences;
    const styles = {brief:'简短', balanced:'均衡', detailed:'详细'};
    if (!data.editable) {
      table('当前偏好', [['汇报风格', styles[report]], ['首页摘要', inbox + ' 项']]);
      return disabled();
    }
    const form = node('form');
    const style = node('select');
    for (const [key, label] of Object.entries(styles)) {
      const option = node('option', label);
      option.value = key;
      style.append(option);
    }
    style.value = report;
    const count = input({type:'number', value:inbox, min:1, max:24, required:true});
    form.append(field('汇报风格',style),field('每轮最多查看的工作摘要数（1 至 24）',count),
      node('p','新偏好从下一轮开始生效，在本机的个人工作台和项目 PM 首页共用。'),
      node('button','保存偏好','primary'));
    form.onsubmit = event => {
      event.preventDefault();
      save('preferences', {action:'preferences',revision:data.revision,version:revision,
        report:style.value, inbox:Number(count.value)});
    };
    body.append(form);
  }
  function memory(data, facts) {
    const fields = {revision:data.revision,version:facts.version};
    body.append(node('p','普通提问最多带入 4 条匹配事实。用“聊这个话题”单独续聊时，只把该条事实和同版本最近 4 组问答交给当前模型。更正或删除后不再带入旧讨论，聊天原件仍保留。'));
    const form = node('form');
    form.autocomplete = 'off';
    const topic = input({type:'text', required:true, placeholder:'例如 出行', maxLength:80});
    const text = input({type:'text', required:true, placeholder:'例如 周五 10 点出发', maxLength:768});
    const days = input({type:'number', min:1, max:3650, placeholder:'留空表示长期有效'});
    const submit = node('button','保存记忆','primary');
    const actions = node('div', undefined, 'actions');
    const title = node('div', undefined, 'fact-title');
    const add = button('新增记忆', () => edit(null));
    const cancel = button('取消', () => {
      topic.value = text.value = days.value = '';
      form.hidden = true;
      add.hidden = false;
      status();
      add.focus();
    });
    title.append(node('h3','有效记忆 · ' + facts.topics.length),add);
    form.hidden = facts.topics.length > 0;
    add.hidden = cancel.hidden = !form.hidden;
    actions.append(cancel, submit);
    form.append(field('话题',topic), field('内容',text), field('从保存起保留多少天',days), actions);
    body.append(title,form);
    function edit(row) {
      form.hidden = false;
      add.hidden = true;
      topic.readOnly = !!row;
      topic.value = row?.topic ?? '';
      text.value = row?.text ?? '';
      days.value = '';
      days.required = !!row?.expiresAt;
      days.placeholder = days.required ? '请重新指定保留天数' : '留空表示长期有效';
      submit.textContent = row ? '保存更正' : '保存记忆';
      cancel.hidden = false;
      status();
      body.scrollTop = 0;
      (row ? text : topic).focus({preventScroll:true});
    }
    form.onsubmit = event => {
      event.preventDefault();
      const key = topic.value.trim().toLowerCase();
      if (!topic.readOnly && facts.topics.some(row => row.topic === key)) {
        return status('已有同名话题。请从下方选择要更正的记录。',true);
      }
      if ([...key].length < 2 || [...key].length > 40 || !/^[\p{L}\p{N}_-]+$/u.test(key)
          || !text.value.trim() || new TextEncoder().encode(text.value.trim()).length > 768) {
        return status('话题限 2 至 40 个文字、数字、连字符或下划线。内容不能为空，最多 768 字节。',true);
      }
      save('memory', {...fields,action:'remember',topic:key,text:text.value.trim(),
        days:days.value ? Number(days.value) : null});
    };
    for (const row of facts.topics) {
      const entry = node('div', undefined, 'topic');
      const expiry = row.expiresAt ? '有效至 ' + new Date(row.expiresAt).toLocaleString('zh-CN') : '长期有效';
      entry.append(node('strong',row.topic), node('p',row.text), node('small',expiry));
      const choices = node('div', undefined, 'actions');
      function discuss() {
        if (composing()) return status('聊天框还有文字，请先处理原来的草稿。',true);
        close();
        draft('私事 ' + row.topic + ' ');
      }
      function normal() {
        choices.replaceChildren(button('聊这个话题',discuss),button('更正',() => edit(row)),button('删除',confirm,'danger'));
      }
      function confirm() {
        choices.replaceChildren(button('取消',normal),button('确认删除',() =>
          save('memory',{...fields,action:'forget',topic:row.topic}), 'danger'));
      }
      normal();
      entry.append(choices);
      body.append(entry);
    }
  }
  async function read(route, serial) {
    const result = await request(route);
    if (serial !== version) return;
    if (result.status === 401) return disconnect();
    if (!result.ok) throw new Error();
    return result.json();
  }
  async function show(tab, message = '') {
    clear();
    const serial = version;
    for (const id of tabs) $('#tab-' + id).setAttribute('aria-pressed', String(id === tab));
    status('正在读取…');
    try {
      const data = await read('settings',serial);
      if (serial !== version) return;
      if (tab === 'runtime') runtime(data.runtime);
      else if (tab === 'preferences') preferences(data);
      else if (data.editable) {
        const facts = await read(tab,serial);
        if (serial !== version) return;
        if (tab === 'agenda') {
          renderAgenda(data, facts, {body,node,button,input,field,save,status,close,draft,composing});
        } else {
          memory(data,facts);
        }
      } else disabled();
      body.scrollTop = 0;
      status(message);
    } catch {
      if (serial === version) status('未能读取当前设置，请检查本机档案和连接。',true);
    }
  }
  async function save(tab, fields) {
    const serial = ++version;
    for (const b of body.querySelectorAll('button,input,select')) b.disabled = true;
    status('正在保存…');
    try {
      const result = await request('settings',fields);
      if (serial !== version) return;
      if (result.status === 401) return disconnect();
      if (!result.ok) {
        status('未保存。请检查填写内容，等对话结束后重新核对最新设置。',true);
        body.append(button('重新读取',() => show(tab)));
        return;
      }
      await show(tab, fields.action === 'forget' ? '已从本机个人记忆删除。' : '已保存在本机。');
      refresh();
    } catch {
      if (serial === version) status('未确认保存结果，请重新读取后再操作。',true);
    }
  }
  function open(tab) {
    dialog.showModal();
    show(tab);
  }
  $('#settings').onclick = () => open('runtime');
  $('#settings-close').onclick = close;
  dialog.oncancel = close;
  for (const id of tabs) $('#tab-' + id).onclick = () => show(id);
  return {close,open};
}
