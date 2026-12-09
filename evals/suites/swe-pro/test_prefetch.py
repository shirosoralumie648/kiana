import gzip
import io
import json
from contextlib import contextmanager
from pathlib import Path
import tarfile
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import prefetch as p


class Response(io.BytesIO):
    def __init__(self,data,status,headers):
        super().__init__(data)
        self.status=status
        self.headers=headers

    def getheader(self,key,default=None):
        return self.headers.get(key,default)


class Registry:
    def __init__(self):
        self.objects={}
        self.downloads=[]
        self.ranges=True

    def anonymous_login(self):pass

    @contextmanager
    def open(self,url,accept=None,byte_range=None):
        blob=url.rsplit('/',1)[1]
        data=self.objects[blob]
        status=200
        headers={}
        if byte_range and self.ranges:
            a,b=byte_range
            headers['Content-Range']=f'bytes {a}-{b}/{len(data)}'
            data=data[a:b+1]
            status=206
        headers['Content-Length']=str(len(data))
        self.downloads.append((blob,byte_range))
        yield Response(data,status,headers),'ghcr.io'


class PrefetchTests(unittest.TestCase):
    def setUp(self):
        self.temp=tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root=Path(self.temp.name)
        self.cache=self.root/'cache'
        self.run=self.root/'runs'
        self.run.mkdir()
        self.reg=Registry()
        self.layer=gzip.compress(b'tiny fixture',mtime=0)
        self.layer_digest=p.sha(self.layer)
        self.images={}
        for task in ('a','b','c'):
            config=json.dumps(dict(architecture='amd64',os='linux',rootfs=dict(type='layers',diff_ids=[p.sha(b'tiny fixture')]),
                                   config={'Labels':{'fixture':task}})).encode()
            cd=p.sha(config)
            manifest=json.dumps(dict(schemaVersion=2,mediaType=p.MANIFEST_TYPES[0],
                   config=dict(mediaType='application/vnd.oci.image.config.v1+json',size=len(config),digest=cd),
                   layers=[dict(mediaType='application/vnd.oci.image.layer.v1.tar+gzip',size=len(self.layer),digest=self.layer_digest)])).encode()
            md=p.sha(manifest)
            self.reg.objects.update({md:manifest,cd:config,self.layer_digest:self.layer})
            self.images[task]={'image_digest':md,'compressed_layer_bytes':len(self.layer)}
        (self.run/'protocol.json').write_text(json.dumps({'images':{t:v['image_digest'] for t,v in self.images.items()}}))
        self.choice=patch.object(p,'choices',side_effect=lambda tasks:{t:self.images[t] for t in tasks})
        self.choice.start()
        self.addCleanup(self.choice.stop)

    def fetch(self,*ids,cap=0.01):
        return p.fetch(SimpleNamespace(task=ids,run=self.run,cache=self.cache,cap_gib=cap,reserve_gib=0),self.reg)

    def test_cache_reuse_rotation_and_exact_digest_only_oci(self):
        self.fetch('a','b')
        self.assertEqual(sum(d==self.layer_digest for d,_ in self.reg.downloads),1)
        self.reg.downloads=[]
        self.fetch('a','b')
        self.assertFalse(self.reg.downloads)
        data=io.BytesIO()
        with self.assertRaisesRegex(ValueError,'dispatcher digest'):
            p.emit(self.cache,'a',data,self.images['b']['image_digest'])
        self.assertFalse(data.getvalue())
        p.emit(self.cache,'a',data)
        with tarfile.open(fileobj=io.BytesIO(data.getvalue())) as t:
            descriptor=json.load(t.extractfile('index.json'))['manifests'][0]
            md=self.images['a']['image_digest']
            canonical=p.REGISTRY+'@'+md
            self.assertEqual(set(descriptor['annotations'].values()),{canonical})
            self.assertEqual(p.sha(t.extractfile('blobs/sha256/'+md[7:]).read()),md)
        self.fetch('b','c')
        self.assertFalse((self.cache/'blobs'/self.images['a']['image_digest'][7:]).exists())
        with self.assertRaisesRegex(ValueError,'does not contain'):
            p.emit(self.cache,'a',io.BytesIO())

    def test_resume_requires_exact_range_and_verifies_completed_bytes(self):
        with p.locked_root(self.cache,True) as store:
            partial=store/(self.layer_digest[7:]+'.partial')
            partial.write_bytes(self.layer[:4])
            self.reg.ranges=False
            with self.assertRaisesRegex(ValueError,'exact resume'):
                p.fetch_blob(store,self.reg,self.layer_digest,len(self.layer),0,lambda:None)
            self.assertEqual(partial.read_bytes(),self.layer[:4])
            self.reg.ranges=True
            partial.write_bytes(b'bad!')
            with self.assertRaisesRegex(ValueError,'SHA-256'):
                p.fetch_blob(store,self.reg,self.layer_digest,len(self.layer),0,lambda:None)
            self.assertFalse(partial.exists())
            partial.write_bytes(self.layer[:4])
            self.assertEqual(p.fetch_blob(store,self.reg,self.layer_digest,len(self.layer),0,lambda:None),'resumed')

    def test_budget_active_dispatch_and_corrupt_hits(self):
        with self.assertRaisesRegex(ValueError,'cache cap'):
            self.fetch('a',cap=1e-10)
        self.fetch('a')
        path=self.cache/'blobs'/self.layer_digest[7:]
        path.write_bytes(bytes(len(self.layer)))
        stream=io.BytesIO()
        with self.assertRaisesRegex(ValueError,'SHA-256'):
            p.emit(self.cache,'a',stream)
        self.assertFalse(stream.getvalue())
        (self.run/'queue.json').write_text(json.dumps({'a':{'status':'running_controls_or_matrix'}}))
        with self.assertRaisesRegex(RuntimeError,'reached'):
            self.fetch('a')

    def test_first_image_remains_importable_during_and_after_interrupted_second_transfer(self):
        md=self.images['b']['image_digest']
        config=json.loads(self.reg.objects[md])['config']['digest']
        original=self.reg.open
        @contextmanager
        def interrupt(url,**options):
            if url.endswith(config):
                archive=io.BytesIO()
                p.emit(self.cache,'a',archive)
                self.assertGreater(len(archive.getvalue()),0)
                raise TimeoutError('fixture second pull interrupted')
            with original(url,**options) as pair:
                yield pair
        self.reg.open=interrupt
        with self.assertRaises(TimeoutError):
            self.fetch('a','b')
        self.assertEqual(list(json.loads((self.cache/'window.json').read_text())['images']),['a'])
        p.emit(self.cache,'a',io.BytesIO())


if __name__=='__main__':
    unittest.main()
