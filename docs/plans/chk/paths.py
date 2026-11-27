import re,os,glob,collections
REF='/home/ctyun/code/kiana/reference_project'; K='/home/ctyun/code/kiana'
projs=set(os.listdir(REF))
tot=collections.Counter(); bad=collections.defaultdict(list)
lineck=collections.Counter()
for f in sorted(glob.glob('/tmp/kplan/plan/WP*.md')):
    t=open(f).read()
    for m in re.finditer(r'`([A-Za-z0-9_./\-]+?)(?::(\d+)(?:-(\d+))?)?`',t):
        p,a,b=m.group(1),m.group(2),m.group(3)
        p=p.rstrip('/')
        root=None
        if p.split('/')[0] in projs: root=os.path.join(REF,p)
        elif p.startswith('reference_project/'): root=os.path.join(K,p)
        elif p.startswith('crates/'): root=os.path.join(K,p)
        else: continue
        kind='ref' if 'reference_project' in root else 'kiana'
        tot[kind]+=1
        if not os.path.exists(root):
            # kiana new files planned are expected; record
            bad[kind].append((os.path.basename(f)[:4],p)); continue
        if a and os.path.isfile(root):
            n=sum(1 for _ in open(root,errors='ignore'))
            hi=int(b or a)
            lineck['ok' if hi<=n else 'over']+=1
            if hi>n: bad[kind+'_line'].append((os.path.basename(f)[:4],p,hi,n))
print(tot, lineck)
for k,v in bad.items():
    print(k,len(v))
    for x in v[:25]: print('  ',x)
print('---ref missing not abbreviated')
for x in bad['ref']:
    if '...' not in x[1]: print('  ',x)
