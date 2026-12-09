"""Re-grade the exact five unscored formal SWE-EVO patches using the original official grader."""
import argparse
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time
from urllib.parse import quote

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / 'tools'))
from evo_grade_review import DASK_ENV_TLS, original_setup_tls

ROOT = Path('/data/kiana-evals')
DATASET = ROOT/'datasets/engineering-public-reserve-b'
CHECKOUT = ROOT/'datasets/swe-evo-9b83d5a'
PYTHON = ROOT/'venvs/swe-evo-official/bin/python'
GRADER = Path(__file__).resolve().with_name('verify.py')
CASES = {'dvc': [('deepseek-v4.1-flash','kiana',2,'registry_500'),
                 ('deepseek-v4.1-flash','kiana',3,'registry_500'),
                 ('glm-5.3-flash','codex',2,'patch_apply_failed')],
         'dask':[('glm-5.3-flash','codex',1,'patch_apply_failed'),
                 ('glm-5.3-flash','claude-code',1,'patch_apply_failed')]}
IMAGE_IDS = {'dvc':'sha256:72c0971fc7d377ba46e3c0324c3e97ef4a01f789df368feb9c6674becfe46742',
             'dask':'sha256:a7c81ea80b9be15f560d7f6e6ee93df7baa7d8dd7b9b3fa3921affe8cff7e50b'}


def check(ok, message):
    if not ok:
        raise ValueError(message)


def ref(path):
    check(path.is_file() and not path.is_symlink(),'missing or redirected evidence: '+str(path))
    return {'path':str(path),'sha256':hashlib.sha256(path.read_bytes()).hexdigest()}


def read(path):
    return json.loads(path.read_bytes())


def write(path, payload):
    with tempfile.NamedTemporaryFile(mode='w',dir=path.parent,delete=False) as out:
        json.dump(payload,out,indent=2);out.write('\n')
    Path(out.name).replace(path)


def unique(files):
    values=list(files)
    check(len(values)==1,'expected exactly one matching artifact')
    return values[0]


def merged(test,change):
    parts=[s.replace('\r\n','\n').replace('\r','\n').rstrip('\n') for s in (test,change) if s]
    return ('\n'.join(parts)+'\n').encode() if parts else b''


def original_cause(directory, source_image, spec=None):
    upstream=directory/'upstream.log'
    if not upstream.is_file() or list((directory/'logs').rglob('report.json')):
        return None
    log=upstream.read_text(errors='replace')
    instance_logs=list((directory/'logs').rglob('run_instance.log'))
    if ('docker.errors.APIError: 500 Server Error' in log and 'images/create?' in log
            and 'fromImage='+quote(source_image,safe='') in log and not instance_logs):
        return 'registry_500'
    if ('>>>>> Patch Apply Failed:' in log and 'All instances run.' in log and len(instance_logs)==1
            and '>>>>> Patch Apply Failed:' in instance_logs[0].read_text(errors='replace')):
        return 'patch_apply_failed'
    if original_setup_tls(directory, spec):
        return DASK_ENV_TLS
    return None


def graded_inputs(directory, instance, package, change):
    staged=directory/'output_final'/(instance+'.json')
    preds=unique(directory.glob('candidate-*/preds.json'))
    check(read(staged)==package and read(preds)=={instance:{'model_patch':change}},'staged test or prediction changed')
    result=dict(task=ref(staged),preds=ref(preds),upstream_log=ref(directory/'upstream.log'))
    logs=list((directory/'logs').rglob('run_instance.log'))
    if logs:
        log=unique(logs)
        check(log.parent.name==instance and log.parent.parent.name==preds.parent.name and
              log.parent.parent.parent.name==preds.parent.name,'log belongs to another prediction')
        patch=log.parent/'patch.diff'
        check(patch.read_bytes()==merged(package['test_patch'],change),'official merged patch differs')
        result.update(run_log=ref(log),merged_patch=ref(patch))
    return result


def inspect_image(name, optional=False):
    p=subprocess.run(['docker','image','inspect',name],capture_output=True)
    if optional and p.returncode and re.search(rb'(No such image|No such object)',p.stderr,re.I):
        return None
    check(p.returncode==0,'failed to inspect '+name)
    return unique(json.loads(p.stdout))


def image_registration(project, meta, plan):
    src=meta['image']+':latest'
    inst='sweb.eval.x86_64.'+plan['instance']+':latest'
    control=plan['controls'][0]
    gold=Path(control['report'])
    check(ref(gold)['sha256']==control['sha256'] and read(gold)[plan['instance']]['resolved'] is True,
          'frozen gold control changed')
    gold_log=gold.parent/'run_instance.log'
    env=unique(re.findall(r'Environment image (sweb\.env\.py\.x86_64\.[a-z0-9]+:latest) found',gold_log.read_text()))
    base=inspect_image(src)
    actor=inspect_image(plan['image'])
    layers=base['RootFS']['Layers']
    original=IMAGE_IDS[project]
    check(base['Id']==original and base['Os']=='linux' and base['Architecture']=='amd64' and layers
          and actor['Id']==plan['image'] and actor['RootFS']['Layers'][:len(layers)]==layers
          and any(d.startswith(meta['image']+'@sha256:') for d in base['RepoDigests'])
          and inspect_image(env)['Id']==original,'verifier image is not bound to source, gold environment and actor')
    alias=inspect_image(inst,optional=True)
    check(alias is None or alias['Id']==original,'instance alias belongs to a different image')
    return dict(image_id=original,source_ref=src,repo_digests=sorted(base['RepoDigests']),
                env_ref=env,instance_ref=inst,instance_alias_initial_id=alias['Id'] if alias else None,
                gold_log=ref(gold_log),rootfs_layers=layers)


def registration(project, case, root, attempt):
    model,product,repeat,reason=case
    identity=f'{root.name}__{model}__{product}__r{repeat}'
    planfile=root/'plan.json'
    plan=read(planfile)
    job=unique(j for j in plan['jobs'] if j['trial_id']==identity)
    instance=plan['instance']
    check((job['product'],job['model'],job['repeat'])==(product,'workbuddy/'+model,repeat)
          and plan['stage']=='formal' and plan['effort']=='high' and len(plan['jobs'])==18,'wrong formal job')
    actor=root/identity; old=root/('grade-'+identity)
    check(not (actor/'scored.json').exists() and not list(old.rglob('report.json')),'already scored or grade appeared')
    manifest=read(DATASET/'manifest.json'); data=DATASET/'verifier'/instance/'task.json'
    meta=read(data);receipt=read(actor/'receipt.json');change=actor/'candidate.patch'
    check((receipt['wiretap_tag'],receipt['task'],receipt['model'],receipt['product'],receipt['image'])==
          (identity,instance,job['model'],product,plan['image']) and receipt['status'] in ('submitted','agent_timeout','product_error')
          and receipt['prompt_sha256']==plan['prompt_sha256'] and receipt['base_commit']==meta['base_commit']
          and receipt['timeout']==plan['timeout_seconds'] and receipt['requested_effort']==receipt['effective_effort']=='high',
          'actor receipt does not match frozen trial')
    check(ref(data)['sha256']==plan['verifier_sha256'] and ref(GRADER)['sha256']==plan['files']['verify.py']
          and subprocess.check_output(['git','-C',str(CHECKOUT),'rev-parse','HEAD'],text=True).strip()==
          manifest['revision']==plan['revision'],'frozen verifier revision or test package differs')
    subprocess.run(['git','-C',str(CHECKOUT),'diff','--quiet','HEAD','--','SWE-bench'],check=True)
    old_inputs=graded_inputs(old,instance,meta,change.read_text())
    check(original_cause(old,meta['image'],meta)==reason,'original did not stop for the registered cause')
    argv=[str(PYTHON),'-B',str(GRADER),'--checkout',str(CHECKOUT),'--dataset',str(DATASET),'--instance',instance,
          '--patch',str(change),'--output',str(attempt/'official')]
    return dict(schema=1,**job,instance=instance,actor_status=receipt['status'],plan=ref(planfile),patch=ref(change),
                receipt=ref(actor/'receipt.json'),grader=ref(GRADER),test_package=ref(data),original_log=ref(old/'upstream.log'),
                original_artifacts=old_inputs,original_failure=reason,actor_image=plan['image'],source_revision=plan['revision'],
                upstream_entrypoint=ref(CHECKOUT/'SWE-bench/evaluate_instance.py'),verifier_image=image_registration(project,meta,plan),
                invocation=argv,candidate_attempts_added=0)


def original_test_sets(gold, instance):
    raw=read(Path(gold['report']))[instance]['tests_status']
    return {k:set(raw[k]['success'])|set(raw[k]['failure']) for k in ('FAIL_TO_PASS','PASS_TO_PASS')}


def summary(directory,reg,rc):
    instance=reg['instance'];plan=read(Path(reg['plan']['path']));meta=read(Path(reg['test_package']['path']))
    artifacts=graded_inputs(directory,instance,meta,Path(reg['patch']['path']).read_text())
    reports=list((directory/'logs').rglob('report.json'))
    grade=None
    status='review_error'
    if rc==0 and len(reports)==1:
        path=reports[0];d=read(path)[instance]
        check(path.parent==Path(artifacts['run_log']['path']).parent and type(d['resolved']) is bool,'wrong official report')
        tests={}
        for k,labels in original_test_sets(plan['controls'][0],instance).items():
            grouped=d['tests_status'][k]
            check(set(grouped)=={'success','failure'} and all(isinstance(v,list) for v in grouped.values())
                  and set(grouped['success'])|set(grouped['failure'])==labels
                  and sum(map(len,grouped.values()))==len(labels),'official test population differs from gold')
            tests[k]={s:len(v) for s,v in grouped.items()}
        grade=dict(report=str(path),sha256=ref(path)['sha256'],resolved=d['resolved'],tests=tests)
        status='graded'
    elif rc!=0 and not reports and 'run_log' in artifacts and '>>>>> Patch Apply Failed:' in Path(artifacts['run_log']['path']).read_text(errors='replace'):
        status='patch_apply_failed'
    return status,artifacts,grade


def run_case(project,case,root):
    identity=f'{root.name}__{case[0]}__{case[1]}__r{case[2]}'
    attempt=root/'grading-reviews'/identity/'attempt-001'
    done=attempt/'result.json';regpath=attempt/'registration.json'
    if done.is_file():
        outcome=read(done)
        check(outcome['trial_id']==identity and outcome['registration_sha256']==ref(regpath)['sha256'],
              'existing registration changed')
        for artifact in outcome['artifacts'].values():
            check(artifact==ref(Path(artifact['path'])),'existing review artifact changed')
        grade=outcome['official_grade']
        if grade:
            check(ref(Path(grade['report']))['sha256']==grade['sha256'],'existing official report changed')
        print(identity,outcome['status'],flush=True)
        return
    new=registration(project,case,root,attempt)
    if regpath.exists():
        reg=read(regpath)
        check(all(reg[k]==v for k,v in new.items() if k!='verifier_image') and
              all(reg['verifier_image'][k]==v for k,v in new['verifier_image'].items()
                  if k not in ('instance_alias_initial_id','repo_digests')),'review registration changed')
    else:
        attempt.mkdir(parents=True,exist_ok=False)
        reg={**new,'registered_unix':time.time()}
        write(regpath,reg)
    image=reg['verifier_image'];directory=attempt/'official'
    rcfile=attempt/'verifier-exit.json'
    if not directory.exists():
        alias=inspect_image(image['instance_ref'],optional=True)
        if alias is None:
            subprocess.run(['docker','image','tag',image['image_id'],image['instance_ref']],check=True)
        check(inspect_image(image['instance_ref'])['Id']==image['image_id'],'instance alias changed')
        print(identity,'official verifier started',flush=True)
        with (attempt/'review.log').open('xb') as log:
            rc=subprocess.run(reg['invocation'],stdout=log,stderr=subprocess.STDOUT).returncode
        write(rcfile,{'exit_code':rc})
    check(rcfile.is_file(),'incomplete prior verifier execution needs separate review')
    rc=read(rcfile)['exit_code']
    check(all(ref(Path(reg[k]['path']))==reg[k] for k in ('plan','receipt','patch','grader','test_package','original_log')),
          'original evidence changed during grading')
    status,artifacts,grade=summary(directory,reg,rc)
    write(done,dict(schema=1,trial_id=identity,registration_sha256=ref(regpath)['sha256'],status=status,exit_code=rc,
                    official_grade=grade,artifacts=artifacts,candidate_attempts_added=0,finished_unix=time.time()))
    print(identity,status,grade['tests'] if grade else '',flush=True)


def discover(root, plan):
    final_path=root/'report.json'
    final=None
    if final_path.is_file():
        final=read(final_path)['rows']
        check(len(final)==len(plan['jobs'])==len({r['trial_id'] for r in final})
              and {r['trial_id'] for r in final}=={r['trial_id'] for r in plan['jobs']},'invalid final matrix')
        final={r['trial_id']:r for r in final}
    spec=read(DATASET/'verifier'/plan['instance']/'task.json')
    ready=[];unknown=[]
    for j in plan['jobs']:
        identity=j['trial_id']
        if (root/identity/'scored.json').exists() or (root/'grading-reviews'/identity/'attempt-001/result.json').exists():
            continue
        reason=original_cause(root/('grade-'+identity),spec['image'],spec)
        if reason:
            ready.append((j['model'].split('/')[-1],j['product'],j['repeat'],reason))
        elif final is not None:
            unknown.append((identity,final[identity]['status']))
    return ready,unknown,final is not None


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--project',choices=CASES,required=True)
    p.add_argument('--watch',action='store_true',help='review new proven failures until this original matrix ends')
    p.add_argument('--interval',type=int,default=45)
    args=p.parse_args()
    root=ROOT/'runs'/f'evo-{args.project}-high-formal-dec01-a'
    os.umask(0o077)
    folder=root/'grading-reviews';folder.mkdir(exist_ok=True)
    with (folder/'.project.lock').open('a') as lock:
        fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
        if not args.watch:
            for case in CASES[args.project]:
                run_case(args.project,case,root)
            return
        check(1<=args.interval<=600,'invalid poll interval')
        plan=read(root/'plan.json')
        seen=None
        while True:
            cases,unknown,final=discover(root,plan)
            for case in cases:
                run_case(args.project,case,root)
            state=(len(list(root.glob('*/scored.json'))),len(list(folder.glob('*/attempt-001/result.json'))),unknown,final)
            if state!=seen:
                print(json.dumps(dict(original_scores=state[0],reviews=state[1],unclassified=unknown,
                                      original_matrix_closed=final)),flush=True)
                seen=state
            if final:
                return
            time.sleep(args.interval)


if __name__=='__main__':
    main()
