from pathlib import Path
from subprocess import CompletedProcess
from tempfile import TemporaryDirectory
import json
import unittest

from native_work import NativeClient
from swe_native_outcome import attempt, attribute, transport_evidence


class AttributionTests(unittest.TestCase):
    def setUp(self):
        self.tmp=TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root=Path(self.tmp.name)
        self.model='tested-model'
        self.tag=self.root.name

    def evidence(self,http=200,broken=False):
        name='turn-0001'
        req=dict(turn=name,model=self.model,effort='high',http_status=http,returned_model=self.model)
        meta=dict(turn=1,trial_id=self.tag,status_code=http,response_summary={
            'model':self.model,'usage_status':'complete','stop_reason':'end_turn'})
        if broken:
            meta['error']='stream broken'
        (self.root/(name+'.meta.json')).write_text(json.dumps(meta))
        return transport_evidence(self.root,self.tag,self.model,[req])

    def test_unsuccessful_process_and_host_diagnostic_cannot_establish_product_failure(self):
        client=NativeClient('codex',self.model,lambda a,_:CompletedProcess(a,125,'','private diagnostic'))
        status,turn,native=attempt(client,'private prompt')
        self.assertEqual((status,turn),('unclassified_error',None))
        self.assertEqual(native,{'schema':1,'exit_code':125,'kind':'native_nonzero_exit'})
        self.assertEqual(attribute(native,self.evidence()),'unclassified_error')
        self.assertEqual(attribute(native,self.evidence(401)),'unclassified_error')
        self.assertEqual(attribute(native,self.evidence(503)),'infra_error')
        self.assertEqual(attribute(native,{'schema':1,'requests':0}),'unclassified_error')
        self.assertEqual(attribute(None,self.evidence()),'unclassified_error')

    def test_only_clean_upstream_and_locally_proven_session_violation_establish_product_failure(self):
        def invoke(a,_):
            result={'type':'result','subtype':'success','session_id':'invalid-secret','result':'private result'}
            return CompletedProcess(a,0,json.dumps(result),'private stderr')
        client=NativeClient('claude-code',self.model,invoke)
        _,_,native=attempt(client,'private prompt')
        self.assertEqual(native,{'schema':1,'exit_code':0,'kind':'successful_terminal_invalid_session'})
        self.assertEqual(attribute(native,self.evidence()),'product_error')
        self.assertEqual(attribute(native,self.evidence(broken=True)),'unclassified_error')
        (self.root/'turn-0002.req.raw').write_bytes(b'')
        self.assertEqual(attribute(native,self.evidence()),'unclassified_error')
        self.assertIs(client.invoke,invoke)

    def test_happy_path_unchanged(self):
        def invoke(a,_):
            return CompletedProcess(a,0,json.dumps({'type':'result','subtype':'success',
                                                     'session_id':a[a.index('--session-id')+1]}),'')
        client=NativeClient('kiana',self.model,invoke)
        status,turn,native=attempt(client,'private')
        self.assertEqual((status,native),('completed',None))
        self.assertEqual(turn['product'],'kiana')


if __name__=='__main__':
    unittest.main()
