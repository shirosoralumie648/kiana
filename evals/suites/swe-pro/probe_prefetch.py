"""Read at most 8 MiB from public GitHub Container Registry. Never load Docker configuration."""
import argparse
from contextlib import contextmanager
import hashlib
from http.client import HTTPSConnection
import json
from pathlib import Path
import re
import ssl
import time
from urllib.parse import urlencode, urljoin, urlsplit

REPO='scaleapi/swe-bench_pro-v2'
BASE='https://ghcr.io/v2/'+REPO
MAXIMUM=8*1024**2
CAP=64*1024
MANIFESTS='application/vnd.oci.image.manifest.v1+json, application/vnd.docker.distribution.manifest.v2+json'
PIN=re.compile(r'sha256:[0-9a-f]{64}')
GITHUB_HOSTS={'ghcr.io','pkg-containers.githubusercontent.com','objects.githubusercontent.com'}


class PublicRegistry:
    def __init__(self):
        self.read_bytes=0
        self.token=None

    @contextmanager
    def open(self, url, *, accept=None, byte_range=None):
        headers={'User-Agent':'kiana-public-registry-probe/1','Accept-Encoding':'identity'}
        if accept:
            headers['Accept']=accept
        if byte_range:
            headers['Range']='bytes='+str(byte_range[0])+'-'+str(byte_range[1])
        for _ in range(4):
            u=urlsplit(url)
            if u.scheme!='https' or u.hostname not in GITHUB_HOSTS or u.port not in (None,443) or u.username or u.password:
                raise ValueError('registry redirect outside the HTTPS GitHub host allowlist')
            if u.hostname=='ghcr.io' and self.token and u.path.startswith('/v2/'+REPO+'/'):
                headers['Authorization']='Bearer '+self.token
            else:
                headers.pop('Authorization',None)
            conn=HTTPSConnection(u.hostname, timeout=25, context=ssl.create_default_context())
            try:
                conn.request('GET',u.path+('?'+u.query if u.query else ''),headers=headers)
                resp=conn.getresponse()
                if resp.status in (301,302,303,307,308):
                    url=urljoin(url,resp.getheader('Location') or '')
                    continue
                yield resp,u.hostname
                return
            finally:
                conn.close()
        raise ValueError('registry redirect limit exceeded')

    def get(self, url, limit, *, accept=None, byte_range=None):
        start=time.monotonic()
        with self.open(url,accept=accept,byte_range=byte_range) as (resp,hostname):
            info={'status':resp.status,'elapsed_seconds':round(time.monotonic()-start,4),'host':hostname}
            if byte_range:
                interval=resp.getheader('Content-Range','')
                info['content_range']=interval if re.fullmatch(r'bytes \d+-\d+/\d+',interval) else None
                if resp.status!=206 or not interval.startswith(f'bytes {byte_range[0]}-{byte_range[1]}/'):
                    return b'',info
            elif resp.status!=200:
                return b'',info
            length=resp.getheader('Content-Length')
            if length is not None and (not length.isdecimal() or int(length)>limit):
                raise ValueError('declared response exceeds limit')
            if self.read_bytes+limit>MAXIMUM:
                raise ValueError('probe byte budget exhausted')
            body=resp.read(limit)
            self.read_bytes+=len(body)
            if length is not None and len(body)!=int(length):
                raise ValueError('truncated response')
            info['bytes']=len(body)
            info['elapsed_seconds']=round(time.monotonic()-start,4)
            info['mib_per_second']=round((len(body)/2**20)/max(info['elapsed_seconds'],0.0001),3)
            return body,info

    def anonymous_login(self):
        query=urlencode({'service':'ghcr.io','scope':'repository:'+REPO+':pull'})
        body,info=self.get('https://ghcr.io/token?'+query,CAP)
        if info['status']!=200:
            raise RuntimeError('public token service HTTP '+str(info['status']))
        self.token=json.loads(body)['token']
        return info


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('digests',nargs='+')
    p.add_argument('--json',type=Path)
    a=p.parse_args()
    if len(a.digests)>2 or len(set(a.digests))!=len(a.digests) or not all(PIN.fullmatch(s) for s in a.digests):
        p.error('pass one or two distinct sha256 manifest digests')
    registry=PublicRegistry()
    result={'schema':1,'budget_bytes':MAXIMUM,'manifest_samples':[],'range_samples':[]}
    try:
        result['anonymous_token_service']=registry.anonymous_login()
        layers=[]
        for digest in a.digests:
            body,info=registry.get(BASE+'/manifests/'+digest,CAP,accept=MANIFESTS)
            if info['status']!=200 or 'sha256:'+hashlib.sha256(body).hexdigest()!=digest:
                raise ValueError('manifest HTTP/digest mismatch')
            m=json.loads(body)
            if not isinstance(m.get('layers'),list) or not m['layers']:
                raise ValueError('expected pinned image manifest')
            items=[(layer['digest'],layer['size']) for layer in m['layers']]
            if not all(PIN.fullmatch(d) and type(size) is int and size>0 for d,size in items):
                raise ValueError('invalid layer descriptor')
            result['manifest_samples'].append({'digest':digest,**info,'layer_count':len(items),
                'compressed_bytes':sum(n for _,n in items),'media_type':m.get('mediaType'),
                'descriptor_verified':True})
            layers.append(dict(items))
        if len(layers)==2:
            result['shared_layers']=len(layers[0].keys() & layers[1].keys())
            result['shared_compressed_bytes']=sum(layers[0][d] for d in layers[0].keys()&layers[1].keys())
        chosen=[]
        for store in layers:
            unique=[(size,d) for d,size in store.items() if d not in chosen]
            if not unique:
                continue
            size,d= max(unique)
            chosen.append(d)
            # Include a nonzero offset so a front end that always serves byte zero cannot pass.
            length=min(2*2**20,size)
            offset=min(4*2**20,size-length)
            body,info=registry.get(BASE+'/blobs/'+d,length,byte_range=(offset,offset+length-1))
            result['range_samples'].append(dict(blob_digest=d,blob_size=size,offset=offset,
                range_verified=bool(len(body)==length and info.get('content_range')==f'bytes {offset}-{offset+length-1}/{size}'),
                sample_sha256=hashlib.sha256(body).hexdigest() if body else None,**info))
    except (OSError,ValueError,RuntimeError,KeyError,TypeError) as e:
        result['error_type']=type(e).__name__
        if type(e) in (ValueError,RuntimeError):
            result['diagnostic']=str(e) if 'token' not in str(e).lower() else 'public registry response rejected'
    result['response_body_bytes_read']=registry.read_bytes
    payload=json.dumps(result,indent=2)+'\n'
    if a.json:
        a.json.write_text(payload)
    print(payload,end='')
    return 0 if 'error_type' not in result else 1


if __name__=='__main__':
    raise SystemExit(main())
