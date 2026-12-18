// Deliberate setup of a real project, and portable document templates.
'use strict';
function workStarters(a) {
  const {s,node,box,btn,label,input,select,toggle,modal,close,go,flash,warn,act,current,template,saveFile}=a;
  const hint=text=>node('p',text,'note');
  function delivery() {
    const {content,foot}=modal('创建项目交付团队');
    const aliases=current().portfolio.projects;
    content.append(node('h3','项目经理 → 研发工程师 → 交付负责人'),
      hint('先由你确认方案，再往登记目录发工单。现场接单后执行和独立验收，最后由你核对报告。'));
    if (!aliases.length) {
      content.append(box('grant-note',node('strong','先登记一个项目'),node('p','在项目目录里运行'),
        node('code','kiana work link my-project'),hint('回到工作台，刷新后再选择项目。登记不会启动任何任务。')));
      foot.append(btn('返回',close,'subtle'));
      return;
    }
    const project=select(aliases.map(p=>[p,p]),null,'交付项目');
    const name=input('','可留空，默认使用项目别名');
    const goal=input('','写清要产出的结果、范围和不能修改的内容',3);
    const checks=input('','file:README.md exists',3);
    const write=toggle('允许申请编辑与写入'), shell=toggle('允许申请命令行');
    content.append(box('two',label('项目',project),label('团队名称',name)),
      label('默认交付目标',goal),label('项目验收条件',checks,'每行一项。例如 file:report.md non-empty 或 tests_passed:cargo test。'),
      node('h3','研发工程师的工具上限'),hint('默认可读文件、列目录、查找和检索。项目自身的权限策略仍然生效。'),
      box('tool-list',write.item,shell.item),hint('命令行能运行程序和改动文件。仅在有需要并信任项目时启用。'));
    foot.append(btn('取消',close,'subtle'),btn('创建交付流程',()=>{
      if (!goal.value.trim() || !checks.value.trim()) return warn('请填写交付目标和验收条件。');
      return act({action:'create_delivery',setup:{project:project.value,name:name.value.trim(),
        goal:goal.value.trim(),checks:a.flows.checks(checks.value),write:write.el.checked,shell:shell.el.checked}},id=>{
        s.team=id;go('flows');flash('已创建项目交付团队。核对后再运行流程。');
      });
    },'primary','projects'));
  }

  function exportTeam(t) {
    const revision=s.data.revision;
    template({action:'export',team:t.id,revision},({file})=>{
      const {content,foot}=modal('导出团队模板',true);
      content.append(node('h3',file.team.name),hint('包含角色、职责、标准和纯文字流程。项目流程、成员资料、工具、带教人、任务和会话已移除。触发器均改为手动。'),
        node('strong','请检查团队背景和工作说明中是否含有私人信息，再决定是否分享文件。'));
      const raw=input(JSON.stringify(file,null,2),'',11);raw.readOnly=true;
      content.append(label('文件预览',raw));
      foot.append(btn('取消',close,'subtle'),btn('下载模板',()=>{
        saveFile(t.name+'.kiana-team.json',raw.value,'application/json');
        close();
      },'primary','download'));
    });
  }
  function importTeam() {
    const {content,foot}=modal('导入团队模板');
    const file=node('input');file.type='file';file.accept='.json,application/json';
    content.append(label('Kiana Work 模板',file,'仅在此工作台检查模板，不发给模型。'),
      hint('导入后可以改名。不会覆盖已有团队、启用工具、绑定项目或启动任务。'));
    foot.append(btn('取消',close,'subtle'),btn('检查模板',async()=>{
      const selected=file.files[0];
      if (!selected || selected.size>512*1024) return warn('请选一个 512 KiB 以内的 JSON 文件。');
      let data;
      try {data=JSON.parse(await selected.text());} catch {return warn('无法读取 JSON 文件。');}
      if (!file.isConnected) return;
      template({action:'preview',file:data},({team})=>{
        if (!file.isConnected) return;
        a.teams.editTeam(null,{...team,imported:true});
      });
    },'primary','book'));
  }
  return {delivery,importTeam,exportTeam};
}
