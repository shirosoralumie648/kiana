/** The browser uses the existing, metered, authenticated hosted routes. */
export function trialRequest(model, prompt) {
  const cap = Math.min(512, model.maxTokens);
  const common = {model:model.id,stream:true};
  switch (model.api) {
    case 'openai-completions':
    case 'anthropic-messages':
      return [model.api === 'openai-completions' ? '/v1/chat/completions' : '/v1/messages',
        {...common,max_tokens:cap,messages:[{role:'user',content:prompt}]}];
    case 'openai-responses':
      return ['/v1/responses',{...common,max_output_tokens:cap,input:prompt,store:false}];
    case 'google-generative-ai':
      if (/^[\w.-]+$/u.test(model.id) && !['.','..'].includes(model.id))
        return ['/v1beta/models/' + model.id + ':streamGenerateContent?alt=sse',
          {contents:[{role:'user',parts:[{text:prompt}]}],generationConfig:{maxOutputTokens:cap}}];
  }
  throw new Error('model_unavailable');
}

export function trialEvent(api,event) {
  const row = {text:'',input:null,output:null,error:!!event.error};
  if (api === 'openai-completions') {
    row.text = event.choices?.[0]?.delta?.content ?? '';
    row.input = event.usage?.prompt_tokens ?? null;
    row.output = event.usage?.completion_tokens ?? null;
  } else if (api === 'anthropic-messages') {
    row.text = event.delta?.type === 'text_delta' ? event.delta.text : '';
    row.input = event.message?.usage?.input_tokens ?? event.usage?.input_tokens ?? null;
    row.output = event.usage?.output_tokens ?? null;
    row.error ||= event.type === 'error';
  } else if (api === 'openai-responses') {
    row.text = event.type === 'response.output_text.delta' ? event.delta : '';
    row.input = event.response?.usage?.input_tokens ?? null;
    row.output = event.response?.usage?.output_tokens ?? null;
    row.error ||= ['error','response.failed','response.incomplete'].includes(event.type);
  } else {
    row.text = event.candidates?.[0]?.content?.parts
      ?.filter(part => !part.thought).map(part => part.text ?? '').join('') ?? '';
    row.input = event.usageMetadata?.promptTokenCount ?? null;
    row.output = event.usageMetadata?.candidatesTokenCount ?? null;
  }
  return row;
}

export async function streamTrial(model,prompt,signal,onEvent) {
  const [path, payload] = trialRequest(model,prompt);
  const response = await fetch(path,{method:'POST',cache:'no-store',credentials:'same-origin',
    redirect:'error',headers:{'Content-Type':'application/json'},body:JSON.stringify(payload),signal});
  if (!response.ok) {
    const body = await response.json().catch(() => null);
    throw Object.assign(new Error('trial_unavailable'),{status:response.status,quota:body?.error});
  }
  const reader = response.body.pipeThrough(new TextDecoderStream()).getReader();
  let pending = '';
  let observed = 0;
  try {
    while (true) {
      const {value,done} = await reader.read();
      if (done) break;
      observed += value.length;
      if (observed > 256 * 1024) throw new Error('trial_limit');
      pending += value;
      let at;
      while ((at = pending.indexOf('\n')) >= 0) {
        const line = pending.slice(0,at).trimEnd();
        pending = pending.slice(at+1);
        if (!line.startsWith('data:') || line.slice(5).trim() === '[DONE]') continue;
        const row = trialEvent(model.api,JSON.parse(line.slice(5)));
        if (row.error) throw new Error('trial_unavailable');
        onEvent(row);
      }
    }
  } finally {
    await reader.cancel().catch(() => {});
  }
}
