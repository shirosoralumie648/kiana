// 管理后台托管模型表单的纯逻辑：保留表单不展示的字段、按原 ID 替换、清理引用。
const OPTIONAL=['thinkingLevelMap','images','webSearch','searchCostPer1000','pricing'];

export function hostedModelFromForm(base,values) {
  const model={id:values.id,name:values.name,api:values.api,
    contextWindow:values.contextWindow,maxTokens:values.maxTokens,
    structuredOutput:values.structuredOutput,
    cost:{...(base?.cost ?? {}),input:values.input,output:values.output},
    endpoint:values.endpoint,secret:values.secret};
  for(const field of OPTIONAL) if(base?.[field]!==undefined) model[field]=base[field];
  return model;
}

export function replaceHosted(list,editingId,model) {
  if(editingId==null) return [...list,model];
  return list.map(entry=>entry.id===editingId?model:entry);
}

export function renameHostedRefs(ids,oldId,newId) {
  if(newId===oldId) return [...ids];
  return ids.map(id=>id===oldId?newId:id).filter(id=>Boolean(id)&&id!==oldId);
}
