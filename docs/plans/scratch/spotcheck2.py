import re, os, json
ROOT='/home/ctyun/code/kiana'; REF=os.path.join(ROOT,'reference_project')
PROJ=('ClaudeCode','codex','qwen-code','opencode','oh-my-pi','goose','cline','gemini-cli','hermes-agent','kilocode')
files=['WP01-config-single-source.md','WP02-config-cli-profiles-env.md','WP03-config-diagnostics-hotreload.md','WP06-hooks.md','WP09-plan-todo-ask.md','WP11-memory.md','WP12-work-multiagent.md','WP16-tools-web-media.md','WP17-mcp-governance.md','WP22-desktop-mvp.md']
def expand(tok):
    # expand one-level {a,b}
    m=re.search(r'\{([^{}]+)\}',tok)
    if not m: return [tok]
    pre,post=tok[:m.start()],tok[m.end():]
    return [pre+x+post for x in m.group(1).split(',')]
def clean(tok):
    tok=tok.strip().strip('`').split('|')[0].strip()
    tok=re.sub(r':[0-9].*$','',tok)          # cut at :line...
    tok=re.sub(r',\s*[0-9].*$','',tok)       # cut trailing , 123
    tok=tok.rstrip('.,;')
    return tok
res={}
for f in files:
    txt=open('/tmp/kplan/plan/'+f,encoding='utf-8').read()
    toks=set()
    for m in re.finditer(r'`([^`\n]+)`',txt):
        raw=m.group(1).strip().split('|')[0].strip()
        for t in expand(raw):
            if t.startswith('reference_project/'): t=t[len('reference_project/'):]
            if any(t.startswith(p+'/') for p in PROJ):
                c=clean(t)
                if c and any(c.startswith(p+'/') for p in PROJ): toks.add(c)
    exact=[];abbrev=[];missing=[]
    for t in sorted(toks):
        if '...' in t or '*' in t:
            abbrev.append(t); continue
        p=os.path.join(REF,t)
        (exact if os.path.exists(p) else missing).append(t)
    res[f]={'unique_files':len(toks),'exact':len(exact),'abbrev':abbrev,'missing':missing}
print(json.dumps(res,ensure_ascii=False,indent=1))
print('TOTAL',sum(v['unique_files'] for v in res.values()),'exact',sum(v['exact'] for v in res.values()),'abbrev',sum(len(v['abbrev']) for v in res.values()),'missing',sum(len(v['missing']) for v in res.values()))
