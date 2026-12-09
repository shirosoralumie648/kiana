"""Run six same-gateway high-effort SWE-Pro candidates and replay each patch on a fresh official image."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time

SUITE = Path(__file__).resolve().parent
sys.path.insert(0, str(SUITE.parents[1] / 'tools'))
sys.path.insert(0, str(SUITE.parent / 'engineering/swe-evo'))
from controls import controls_verifier, frozen_verifier, run_verifier
import public_verifier
from eval_manifest import generate_plan, reconcile
from harbor_receipts import write_json
from harbor_snapshot import file_sha256, task_sha256
from native_work import DockerTrial, MODEL_CATALOG
from probe_efforts import get_requests
from run_candidate import docker_git_diff
from swe_native_outcome import attempt, attribute, transport_evidence
from swe_export_timeout import export_original
from wiretap_proxy import analyze_trial_dir


def text(command):
    return subprocess.check_output(command, text=True).strip()


def dispatch_schedule(selection, selected, plan, selection_sha256, frozen):
    """Freeze submission order separately from the six native trial identities."""
    if selected['split'] != 'formal' or (frozen is not None and 'dispatch_schedule' not in frozen):
        return None

    formal = [task for task in selection['tasks'] if task['split'] == 'formal']
    projects = list(dict.fromkeys(task['project'] for task in formal))
    project = selected['project']
    local = [task['id'] for task in formal if task['project'] == project]
    project_index = projects.index(project)
    within_project = local.index(selected['id'])
    offset = project_index + within_project
    direction = 1 if 2 * within_project < len(local) else -1

    trials = plan['trials']
    models = list(dict.fromkeys(row['condition'] for row in trials))
    products = list(dict.fromkeys(row['product'] for row in trials))
    ids = {(row['condition'], row['product']): row['trial_id'] for row in trials}
    if len(models) != 2 or len(products) != 3 or len(ids) != 6 or len(trials) != 6:
        raise ValueError('SWE-Pro dispatch requires two models and three products')
    first = [products[(offset + direction * position) % 3] for position in range(3)]
    # Shift the within-project index by two and reflect its product rotation. Across
    # the six repositories this covers all 36 pairs of three-product orders.
    shifted_rank = (within_project + 2) % len(local)
    second_direction = -1 if 2 * shifted_rank < len(local) else 1
    second = [products[(project_index + 1 - shifted_rank + second_direction * position) % 3]
              for position in range(3)]
    model_index = offset % 2
    order = [ids[models[model_index], product] for product in first]
    order.extend(ids[models[1 - model_index], product] for product in second)
    return {
        'version': 1, 'selection_sha256': selection_sha256,
        'formal_index': next(i for i, task in enumerate(formal) if task['id'] == selected['id']),
        'project': project, 'project_index': project_index, 'index_within_project': within_project,
        'trial_ids': order,
    }


def submission_rows(plan, schedule):
    if schedule is None:
        return plan['trials']
    by_id = {row['trial_id']: row for row in plan['trials']}
    return [by_id[trial_id] for trial_id in schedule['trial_ids']]


def seed_from_git_archive(archive, stage):
    """Build a fresh Git worktree; archive symlinks become literal tree objects, then filesystem links."""
    stage.mkdir(mode=0o700)  # An existing directory can already contain links.
    with tarfile.open(archive, 'r:') as tar:
        entries = {}
        directories = set()
        for member in tar:
            parts = member.name.split('/')
            if (any(p in ('', '.', '..') or p.lower() == '.git' for p in parts)
                    or member.name in entries or member.sparse is not None
                    or member.type not in (tarfile.DIRTYPE, tarfile.REGTYPE, tarfile.AREGTYPE, tarfile.SYMTYPE)):
                raise ValueError(f'invalid Git archive member: {member.name!r}')
            if member.issym() and (not member.linkname or '\x00' in member.linkname):
                raise ValueError(f'invalid Git symlink: {member.name!r}')
            entries[member.name] = member
            directories.update('/'.join(parts[:n]) for n in range(1,len(parts)))
            if member.isdir():
                directories.add(member.name)
        # Validate the entire namespace before writing a file. A symlink is always a leaf,
        # even when the archive puts a descendant before the symlink declaration.
        if any(name in entries and not entries[name].isdir() for name in directories):
            raise ValueError('Git archive uses a non-directory as a parent')
        for name in sorted(directories):
            (stage/name).mkdir()
        links = []
        for name, member in entries.items():
            if member.issym():
                links.append((name, member.linkname))
            elif member.isreg():
                dest = stage/name
                with tar.extractfile(member) as src, dest.open('xb') as out:
                    shutil.copyfileobj(src, out)
                dest.chmod(0o644 | (member.mode & 0o111))

    git = ['git','-C',str(stage),'-c','user.name=Eval','-c','user.email=eval@localhost',
           '-c','core.hooksPath=/dev/null','-c','core.fileMode=true','-c','core.symlinks=true']
    env = {'PATH':os.defpath, 'GIT_CONFIG_GLOBAL':os.devnull, 'GIT_CONFIG_NOSYSTEM':'1', 'GIT_ATTR_NOSYSTEM':'1'}
    subprocess.run(git+['init','-q','--template='],env=env,check=True)
    # With an empty template Git may omit info/. Node-based actors add a local
    # exclude there for the image's dependency tree after the seed is built.
    (stage / '.git/info').mkdir(exist_ok=True)
    subprocess.run(git+['add','-f','.'],env=env,check=True)
    # No tracked symlinks exist at git-add time. Store their target strings directly,
    # including absolute paths and dangling paths outside the original checkout.
    index = bytearray()
    for name, target in links:
        oid = subprocess.check_output(git+['hash-object','-w','--stdin'],input=os.fsencode(target),env=env).strip()
        index.extend(b'120000 ' + oid + b'\t' + os.fsencode(name) + b'\0')
    if index:
        subprocess.run(git+['update-index','-z','--index-info'],input=index,env=env,check=True)
    subprocess.run(git+['-c','commit.gpgSign=false','commit','-qm','Frozen SWE-Pro base'],env=env,check=True)
    for name, target in links:
        (stage/name).symlink_to(target)


def replay(task, image, patch, out, timeout, verifier, *, registration=None):
    kwargs={"registration":registration} if registration is not None else {}
    verdict = run_verifier(task, image, "patch", patch, out, timeout, verifier,**kwargs)
    if not verdict["consistent"]:
        raise ValueError("missing or inconsistent independent verdict")
    verdict["reward"] = int(verdict["reward"])
    write_json(out/"result.json", verdict)
    return verdict["reward"]


def main(args):
    controls = [json.loads((args.controls / name / 'result.json').read_text()) for name in ('oracle', 'nop')]
    verifier = controls_verifier(controls)
    image = controls[0]['image']
    if not re.fullmatch(r'ghcr\.io/scaleapi/swe-bench_pro-v2@sha256:[0-9a-f]{64}', image):
        raise ValueError('expected pinned upstream image')
    selection_bytes = (SUITE / 'selection.json').read_bytes()
    selection = json.loads(selection_bytes)
    task_id = controls[0]['task']
    selected = next(t for t in selection['tasks'] if t['id'] == task_id)
    task = (args.checkout / 'v2/tasks' / task_id).resolve()
    tree = text(['git', '-C', str(args.checkout), 'rev-parse', f"{selection['revision']}:v2/tasks/{task_id}"])
    if tree != selected['task_tree']:
        raise ValueError('task tree differs from frozen selection')
    # The official checkout can be materialized from a no-checkout clone; compare
    # file bytes to Git blobs instead of assuming the index is populated.
    expected = {}
    for line in text(['git', '-C', str(args.checkout), 'ls-tree', '-r', tree]).splitlines():
        meta, name = line.split('\t', 1)
        expected[name] = meta.split()[2]
    observed = {}
    for file in task.rglob('*'):
        if file.is_file():
            data = file.read_bytes()
            observed[file.relative_to(task).as_posix()] = hashlib.sha1(f'blob {len(data)}\0'.encode() + data).hexdigest()
    if observed != expected:
        raise ValueError('task bytes differ from frozen Git objects')
    for control, reward, kind in zip(controls, ('1','0'), ('oracle','nop')):
        if not (control['verified'] and control['image'] == image and control['task'] == task_id
                and control['reward'] == reward and control['control'] == kind):
            raise ValueError('official controls mismatch')
    root=args.output.resolve()
    work=root.parent
    binding={}
    if verifier==public_verifier.PUBLIC_VERIFIER or (work/public_verifier.NAME).exists():
        reg,reg_hash=public_verifier.read_registration(work,task_id,image)
        admitted,both,observed_hash=public_verifier.validated_pair(work,task_id,image)
        if (verifier!=public_verifier.PUBLIC_VERIFIER or Path(reg["matrix"])!=root
                or Path(reg["task_toml"])!=task/"task.toml" or reg["actor_network"]!=args.network
                or args.controls.resolve()!=admitted or controls!=both or reg_hash!=observed_hash):
            raise ValueError('new candidates require the exact registered public control pair')
        binding={"verifier_registration_sha256":reg_hash}
    if text(['docker', 'network', 'inspect', '--format', '{{.Internal}}', args.network]) != 'true':
        raise ValueError('actor network must be internal')
    for line in args.env_file.read_text().splitlines():
        key, sep, value = line.partition('=')
        if sep and key.strip() in ('OPENAI_API_KEY','ANTHROPIC_AUTH_TOKEN'):
            os.environ.setdefault(key.strip(), value.strip())
    profiles = json.loads(MODEL_CATALOG.read_text())
    models = ['workbuddy/deepseek-v4.1-flash','workbuddy/glm-5.3-flash']
    if not all('high' in profiles[m]['reasoningLevels'] for m in models):
        raise ValueError('missing high-effort gateway profile')
    root = args.output.resolve()
    root.mkdir(mode=0o700, exist_ok=True, parents=True)
    lock = (root / '.lock').open('a')
    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    protocol_path = root / 'protocol.json'
    frozen = json.loads(protocol_path.read_text()) if protocol_path.exists() else {}
    archived_recipe = SUITE / 'Dockerfile.actor'
    recipe = (archived_recipe if frozen.get('actor_recipe_sha256') == file_sha256(archived_recipe)
              else SUITE / 'Dockerfile.actor-layered')
    recipe_hash = file_sha256(recipe)
    actor_tag = args.actor_tag or ('kiana-swe-pro-actor:' + image[-16:])
    build = ['docker', 'build', '--network', 'none', '--build-arg', f'TOOLS_IMAGE={args.tools_image}',
             '--build-arg', f'TASK_IMAGE={image}', '-t', actor_tag]
    if recipe == archived_recipe:
        subprocess.run(build + ['-f', str(recipe), str(SUITE)], check=True)
    else:
        with tempfile.TemporaryDirectory() as build_directory:
            context = Path(build_directory)
            shutil.copyfile(recipe, context / 'Dockerfile')
            shutil.copyfile(args.patchelf_deb, context / 'patchelf.deb')
            subprocess.run(build + [str(context)], check=True)
    actor = text(['docker','image','inspect','--format','{{.Id}}',actor_tag])
    seed = root/'seed'
    if seed.is_symlink():
        raise ValueError('expected an ordinary frozen seed directory')
    if not seed.exists():
        with tempfile.TemporaryDirectory(dir=root) as temp:
            temp = Path(temp)
            archive = temp / 'base.tar'
            with archive.open('wb') as output:
                subprocess.run(['docker','run','--rm','--network','none','--entrypoint','/bin/sh',image,'-ec',
                                'cd /app 2>/dev/null || cd /testbed; git -c safe.directory="*" archive HEAD'], stdout=output,check=True)
            stage = temp / 'seed'
            seed_from_git_archive(archive, stage)
            if (recipe != archived_recipe and selected['language'] in {'JavaScript', 'TypeScript'}
                    and not os.path.lexists(stage / 'node_modules')):
                # Expose dependency binaries at the path used by npm scripts.
                # The synthetic index excludes this image-local runtime link.
                (stage / 'node_modules').symlink_to('/node_modules')
                with (stage / '.git/info/exclude').open('a') as excludes:
                    excludes.write('\n/node_modules\n')
            stage.rename(seed)
    generated_inputs = {}
    if selected['project'] == 'NodeBB/NodeBB' and recipe != archived_recipe:
        # NodeBB's installer copies this tracked manifest to an ignored root file.
        # The installed benchmark and loader.js both use the root copy.
        source_manifest = seed / 'install/package.json'
        installed_manifest = seed / 'package.json'
        if any(path.is_symlink() for path in (source_manifest.parent, source_manifest, installed_manifest)):
            raise ValueError('NodeBB generated manifest requires ordinary seed files')
        if not installed_manifest.exists():
            installed_manifest.write_bytes(source_manifest.read_bytes())
        if file_sha256(installed_manifest) != file_sha256(source_manifest):
            raise ValueError('NodeBB runtime manifest differs from the checked-in installer input')
        generated_inputs['package.json'] = file_sha256(installed_manifest)
    if recipe == archived_recipe:
        audit = """set -eu
for path in /app /testbed /tests /solution /logs /build.sh /preprocess.sh; do test ! -e "$path"; done
test -z "$(find / -xdev -name .git -print -quit)"
test -z "$(find / -xdev -type f \( -name gold_patch.diff -o -name test_patch.patch \) -print -quit)"
for cli in kiana claude codex git; do command -v "$cli"; done"""
        language_probe = {
            'JavaScript': 'node --version && npm --version && node -p "require.resolve(\'mocha\')"',
            'TypeScript': 'node --version && node -p "require.resolve(\'typescript\')"',
            'Python': 'python3 --version && python3 -m pytest --version',
            'Go': 'go version && go env GOMODCACHE && test -d "$(go env GOMODCACHE)"',
        }
        probe = language_probe[selected['language']]
        runtime_checks = text(['docker', 'run', '--rm', '--read-only', '--network', 'none', '--user', '0',
                               '--tmpfs', '/tmp', '--entrypoint', '/bin/sh', actor, '-ec', audit + '\n' + probe])
    else:
        audit_file = SUITE / 'actor_audit.sh'
        audit_text = audit_file.read_text()
        common = ['docker', 'run', '--pull=never', '--rm', '-i', '--read-only', '--network', 'none',
                  '--cap-drop', 'ALL', '--security-opt', 'no-new-privileges', '--tmpfs', '/tmp:mode=1777']
        def inspect_view(options, phase, *params):
            command = [*common, *options, '--entrypoint', '/bin/sh', actor, '-s', '--', phase, *params]
            diagnostic = subprocess.run(command, input=audit_text, text=True, capture_output=True)
            (root / f'preflight-{phase}.log').write_text(diagnostic.stdout + diagnostic.stderr)
            diagnostic.check_returncode()
            return diagnostic.stdout.strip()
        runtime_checks = {
            'image': inspect_view(['--user', '0', '--cap-add', 'DAC_OVERRIDE'], 'isolation'),
            'workspace': inspect_view(['--user', f'{os.getuid()}:{os.getgid()}', '--env', 'HOME=/tmp',
                                       '--workdir', '/workspace', '--mount',
                                       f'type=bind,src={seed},dst=/workspace,readonly'], 'workspace',
                                      selected['language'], selected['project'].split('/')[-1]),
            'audit_sha256': file_sha256(audit_file),
        }
    plan = generate_plan(dict(run_id=root.name, products=['kiana','codex','claude-code'], suites=[
        dict(suite='swe-pro-v2-'+selected['split'], tasks=[task_id], conditions=models, repeats=1)]))
    protocol = dict(plan=plan, effort='high', actors_image=actor, official_image=image, controls=controls,
                    task_tree=tree, task_input_sha256=task_sha256(task), profile_sha256=file_sha256(MODEL_CATALOG),
                    runtime_checks=runtime_checks, actor_recipe_sha256=recipe_hash,
                    timeout_sec=args.timeout, network=args.network, gateway=args.base_url, wall_clock_cap=args.timeout, **binding)
    if generated_inputs:
        protocol['generated_runtime_inputs'] = generated_inputs
    schedule = dispatch_schedule(selection, selected, plan, hashlib.sha256(selection_bytes).hexdigest(),
                                 frozen if protocol_path.exists() else None)
    if schedule is not None:
        protocol['dispatch_schedule'] = schedule
    if protocol_path.exists() and json.loads(protocol_path.read_text()) != protocol:
        raise ValueError('frozen protocol changed')
    write_json(protocol_path, protocol)
    prompt = (task / 'instruction.md').read_text().replace('/app', '/workspace')

    def report():
        rows = [json.loads(f.read_text()) for f in sorted(root.glob('*/receipt.json'))]
        write_json(root/'execution_report.json', reconcile(plan, rows))

    def execute(row):
        id_ = row['trial_id']; product = row['product']; model = row['condition']
        out = root/id_; tag = product+'__'+id_; patch = out/'candidate.patch'
        if (out/'receipt.json').is_file():
            return
        if not (out/'submitted.json').exists():
            out.mkdir(mode=0o700, exist_ok=False)
            start=time.monotonic()
            trial = DockerTrial(seed, out/'actor', product, model, actor, args.base_url+'/trial/'+tag,
                                args.timeout, args.network, 'high')
            trial.deadline=start+args.timeout
            status,turn,native=attempt(trial.client,prompt)
            if not export_original(docker_git_diff,out,row,actor,status):
                return
            write_json(out/'submitted.json', dict(status=status, turn=turn, actor_seconds=time.monotonic()-start,
                                                  patch_sha256=file_sha256(patch), model=model, product=product, tag=tag,
                                                  **({'native_error':native} if native is not None else {})))
        submission=json.loads((out/'submitted.json').read_text())
        if file_sha256(patch) != submission['patch_sha256']:
            raise ValueError('candidate digest changed')
        grades=out/'grade'; grade=grades/'result.json'
        if not grade.exists():
            # Keep partial verifier evidence on retry; only successful independent verdicts can be reused.
            if grades.exists(): grades.rename(out/('partial-grade-'+str(time.time_ns())))
            replay(task,image,patch,grades,3000,verifier,registration=work if binding else None)
        verdict = json.loads(grade.read_text())
        if frozen_verifier(verdict) != verifier or any(verdict.get(k)!=v for k,v in binding.items()):
            raise ValueError('existing grade uses a different verifier protocol from the controls')
        reward=verdict['reward']; trace=args.wiretap_root/tag
        requests=get_requests(trace)
        evidence=analyze_trial_dir(trace) if trace.is_dir() else {}
        write_json(out/'wiretap_summary.json',evidence)
        write_json(out/'request_profile.json',requests)
        profile_ok=bool(requests) and all(r['model']==model and r['effort']=='high' for r in requests)
        status=submission['status'] if profile_ok else 'unclassified_error'
        attribution={}
        if submission.get('native_error') or submission['status']=='product_error':
            native=submission.get('native_error')
            transport=transport_evidence(trace,tag,model,requests)
            status=attribute(native,transport)
            proof=out/'attribution.json'
            write_json(proof,dict(trial_id=id_,model=model,product=product,status=status,native=native,transport=transport,
                                  request_profile_sha256=file_sha256(out/'request_profile.json'),
                                  wiretap_summary_sha256=file_sha256(out/'wiretap_summary.json')))
            attribution['attribution_sha256']=file_sha256(proof)
        write_json(out/'receipt.json',dict(trial_id=id_, attempt=1, status=status,
                                          actor_status=submission['status'], reward=reward, cost_usd=None, evidence=str(grade),
                                          wiretap_tag=tag, profile_observed=profile_ok, patch_sha256=submission['patch_sha256'],
                                          **attribution))
        print(product,model,submission['status'],'reward',reward,'profile',profile_ok,flush=True)
    report()
    with ThreadPoolExecutor(max_workers=args.workers) as pool:
        futures=[pool.submit(execute,row) for row in submission_rows(plan,schedule)]
        try:
            for future in futures:
                future.result();report()
        finally:
            pool.shutdown(wait=True);report()

if __name__ == '__main__':
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--checkout', type=Path, default='/data/kiana-evals/datasets/swe-bench-pro-66f9276')
    p.add_argument('--controls',type=Path,required=True);p.add_argument('--output',type=Path,required=True)
    p.add_argument('--patchelf-deb', type=Path, default='/data/kiana-evals/patchelf_0.14.3-1_amd64.deb',
                   help='Pinned packaging utility for the private Kiana ELF runtime')
    p.add_argument('--actor-tag', help='optional run-owned actor tag for suite scheduling')
    p.add_argument('--tools-image',default='kiana-eval-native:20261201');p.add_argument('--workers',type=int,default=2)
    p.add_argument('--timeout',type=int,default=3000);p.add_argument('--network',default='kiana-eval-actors')
    p.add_argument('--wiretap-root',type=Path,default='/data/kiana-evals/wiretap/isolated-actors-dec01')
    p.add_argument('--base-url',default='http://172.23.0.1:3437');p.add_argument('--env-file',type=Path,default='/data/kiana-evals/eval.env')
    os.umask(0o077);main(p.parse_args())
