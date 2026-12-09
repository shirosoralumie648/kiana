"""Sample the two registered models' gateway metadata without generating completions."""
from datetime import datetime, timezone
import fcntl
import hashlib
import json
from urllib.parse import urlsplit
from urllib.request import build_opener, HTTPRedirectHandler, ProxyHandler, Request


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


def sample(data, *, minimum_interval=1800):
    baseline = data/'runs/model-effort-probe-dec01-a/gateway-models.json'
    expected = {row['id']:row for row in json.loads(baseline.read_bytes())['models']}
    archive = data/'reports/gateway-metadata-observations.jsonl'
    with (archive.parent/'gateway-metadata-observations.lock').open('a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        now = datetime.now(timezone.utc)
        if archive.is_file():
            last = json.loads(archive.read_bytes().splitlines()[-1])
            age = (now-datetime.fromisoformat(last['at_utc'])).total_seconds()
            if 0 <= age < minimum_interval:
                return last
        env = dict(line.split('=', 1) for line in (data/'eval.env').read_text().splitlines()
                   if line and not line.startswith('#') and '=' in line)
        base = env['EVAL_BASE_URL'].rstrip('/')
        target = urlsplit(base)
        if target.hostname not in ('127.0.0.1', 'localhost', '::1') or target.scheme not in ('http', 'https'):
            raise ValueError('expected the registered local evaluation gateway')
        req = Request(base+'/v1/models', headers={'Authorization':'Bearer '+env['OPENAI_API_KEY']})
        with build_opener(ProxyHandler({}), NoRedirect()).open(req, timeout=10) as resp:
            rows = json.load(resp)['data']
        models = {}
        for row in rows:
            key = row['id']
            if key in expected:
                if key in models:
                    raise ValueError('duplicate registered model in gateway catalog')
                models[key] = {field:row.get(field) for field in expected[key]}
        def digest(obj):
            return hashlib.sha256(json.dumps(obj, sort_keys=True, separators=(',', ':')).encode()).hexdigest()
        result = dict(at_utc=now.isoformat(), baseline=str(baseline), match=models == expected, models=models,
                      sha256=digest(models), reference_sha256=digest(expected))
        with archive.open('a') as log:
            log.write(json.dumps(result, ensure_ascii=False)+'\n')
        return result
