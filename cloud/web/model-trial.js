/** The browser uses the existing, metered, authenticated hosted routes. */
export function trialRequest(model, prompt, search = false) {
  const cap = Math.min(512, model.maxTokens);
  const common = {model:model.id,stream:true};
  if (search && model.webSearch !== true) throw new Error('web_search_unavailable');
  switch (model.api) {
    case 'openai-completions':
      return ['/v1/chat/completions',
        {...common,max_tokens:cap,messages:[{role:'user',content:prompt}],
          ...(search ? {web_search_options:{}} : {})}];
    case 'anthropic-messages':
      return ['/v1/messages',
        {...common,max_tokens:cap,messages:[{role:'user',content:prompt}],
          ...(search ? {tools:[{type:'web_search_20250305',name:'web_search'}]} : {})}];
    case 'openai-responses':
      return ['/v1/responses',
        {...common,max_output_tokens:cap,input:prompt,store:false,
          ...(search ? {tools:[{type:'web_search'}]} : {})}];
    case 'google-generative-ai':
      if (/^[\w.-]+$/u.test(model.id) && !['.','..'].includes(model.id))
        return ['/v1beta/models/' + model.id + ':streamGenerateContent?alt=sse',
          {contents:[{role:'user',parts:[{text:prompt}]}],generationConfig:{maxOutputTokens:cap},
            ...(search ? {tools:[{google_search:{}}]} : {})}];
  }
  throw new Error('model_unavailable');
}

function source(url, title) {
  return typeof url === 'string' && url ? {url,title:typeof title === 'string' ? title : ''} : null;
}

function annotationSources(annotations) {
  return (Array.isArray(annotations) ? annotations : []).map(item => {
    const citation = item?.url_citation ?? item?.citation ?? item;
    return source(citation?.url, citation?.title);
  }).filter(Boolean);
}

function geminiSources(candidates) {
  return (Array.isArray(candidates) ? candidates : []).flatMap(candidate =>
    (candidate?.groundingMetadata?.groundingChunks ?? []).map(chunk =>
      source(chunk?.web?.uri, chunk?.web?.title))).filter(Boolean);
}

export function trialEvent(api,event) {
  const row = {text:'',input:null,output:null,error:!!event.error,sources:[]};
  if (api === 'openai-completions') {
    row.text = event.choices?.[0]?.delta?.content ?? event.choices?.[0]?.message?.content ?? '';
    row.input = event.usage?.prompt_tokens ?? null;
    row.output = event.usage?.completion_tokens ?? null;
    row.sources = [
      ...annotationSources(event.choices?.[0]?.delta?.annotations),
      ...annotationSources(event.choices?.[0]?.message?.annotations)
    ];
  } else if (api === 'anthropic-messages') {
    row.text = event.delta?.type === 'text_delta' ? event.delta.text : '';
    row.input = event.message?.usage?.input_tokens ?? event.usage?.input_tokens ?? null;
    row.output = event.usage?.output_tokens ?? null;
    row.error ||= event.type === 'error';
    if (event.delta?.type === 'citations_delta') {
      const citation = event.delta.citation ?? {};
      row.sources = [source(citation.url, citation.title)].filter(Boolean);
    }
    if (event.content_block?.type === 'web_search_tool_result') {
      row.sources = (Array.isArray(event.content_block.content) ? event.content_block.content : [])
        .map(item => source(item?.url, item?.title)).filter(Boolean);
    }
  } else if (api === 'openai-responses') {
    row.text = event.type === 'response.output_text.delta' ? event.delta : '';
    row.input = event.response?.usage?.input_tokens ?? null;
    row.output = event.response?.usage?.output_tokens ?? null;
    row.error ||= ['error','response.failed','response.incomplete'].includes(event.type);
    if (event.type === 'response.output_text.annotation.added') {
      row.sources = annotationSources([event.annotation]);
    }
    if (event.type === 'response.completed') {
      row.sources = (event.response?.output ?? []).flatMap(item =>
        (item?.content ?? []).flatMap(content => annotationSources(content?.annotations)));
    }
  } else {
    row.text = event.candidates?.[0]?.content?.parts
      ?.filter(part => !part.thought).map(part => part.text ?? '').join('') ?? '';
    row.input = event.usageMetadata?.promptTokenCount ?? null;
    row.output = event.usageMetadata?.candidatesTokenCount ?? null;
    row.sources = geminiSources(event.candidates);
  }
  return row;
}

export async function streamTrial(model,prompt,signal,onEvent,search=false) {
  const [path, payload] = trialRequest(model,prompt,search);
  const response = await fetch(path,{method:'POST',cache:'no-store',credentials:'same-origin',
    redirect:'error',headers:{'Content-Type':'application/json'},body:JSON.stringify(payload),signal});
  if (!response.ok) {
    const body = await response.json().catch(() => null);
    throw Object.assign(new Error(body?.message || 'trial_unavailable'),
      {status:response.status,quota:body?.error,code:body?.error});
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
