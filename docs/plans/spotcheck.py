import re, os, json, sys
ROOT='/home/ctyun/code/kiana'
REF=os.path.join(ROOT,'reference_project')
PROJ=('ClaudeCode','codex','qwen-code','opencode','oh-my-pi','goose','cline','gemini-cli','hermes-agent','kilocode')
files=['WP01-config-single-source.md','WP02-config-cli-profiles-env.md','WP03-config-diagnostics-hotreload.md','WP06-hooks.md','WP09-plan-todo-ask.md','WP11-memory.md','WP12-work-multiagent.md','WP16-tools-web-media.md','WP17-mcp-governance.md','WP22-desktop-mvp.md']
out={}
for f in files:
    txt=open('/tmp/kplan/plan/'+f,encoding='utf-8').read()
    refs=set()
    for m in re.finditer(r'`([^`\n]+)`',txt):
        s=m.group(1).strip()
        s=s.split('|')[0].strip()
        s=re.sub(r':[0-9]+(-[0-9]+)?$','',s)
        s=s.rstrip('.,;')
        if s.startswith('reference_project/'):
            s=s[len('reference_project/'):]
        if not any(s.startswith(p+'/') for p in PROJ):
            continue
        refs.add(s)
    exact=[]; abbrev=[]; missing=[]
    for r in sorted(refs):
        if '...' in r or '*' in r:
            abbrev.append(r); continue
        p=os.path.join(REF,r)
        (exact if os.path.exists(p) else missing).append(r)
    out[f]={'unique':len(refs),'exact':len(exact),'abbrev':abbrev,'missing':missing}
print(json.dumps(out,ensure_ascii=False,indent=1))
print('TOTAL unique',sum(v['unique'] for v in out.values()),'exact',sum(v['exact'] for v in out.values()),'abbrev',sum(len(v['abbrev']) for v in out.values()),'missing',sum(len(v['missing']) for v in out.values()))
