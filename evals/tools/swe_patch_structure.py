"""Measure the exported Git diff segments for newly added root core.<digits> binaries."""
import hashlib
import json
import re


METHOD = 'git-new-root-core-binary-v1'
MARK = b'\ndiff --git '
PREFIXES = (b'a/core.', b'"a/core.')
KEEP = len(MARK) + max(map(len,PREFIXES)) - 1
ROOT = rb'core\.[0-9]{1,250}'
PATH = re.compile(rb'diff --git (?:a/('+ROOT+rb') b/\1|"a/('+ROOT+rb')" "b/\2")\n')
META = re.compile(rb'new file mode 100(?:644|755)\nindex (?:0{40}\.\.[0-9a-f]{40}|0{64}\.\.[0-9a-f]{64})\n')
FORWARD = re.compile(rb'GIT binary patch\nliteral [1-9][0-9]*\n([^\n]{1,66})\n')
REVERSE = re.compile(rb'\n\nliteral 0\n([^\n]{1,66})\n\n\Z')
B85 = re.compile(rb'[A-Za-z][0-9a-zA-Z!#$%&()*+;<>?@^_`{|}~=\-]+\Z')
BLOCK = 1 << 20


def encoded_line(row):
    if not B85.fullmatch(row):
        return False
    lead = row[0]
    n = lead-64 if lead<=90 else lead-96+26
    return len(row)==1+5*((n+3)//4)


def section(stream, begin, end):
    stream.seek(begin)
    header = stream.read(min(1024,end-begin))
    path = PATH.match(header)
    if not path:
        return None
    meta = META.match(header,path.end())
    if not meta:
        rest=header[path.end():]
        if rest.startswith(b'new file mode ') and (b'\nGIT binary patch\n' in rest or
                                                   (len(header)<1024 and b'\nindex ' not in rest)):
            raise ValueError('incomplete new-file header')
        return None
    body = header[meta.end():]
    if not body.startswith(b'GIT binary patch\n'):
        if body and b'GIT binary patch\n'.startswith(body):
            raise ValueError('incomplete binary header')
        return None
    first = FORWARD.match(body)
    stream.seek(max(begin,end-96))
    last = REVERSE.search(stream.read(end-stream.tell()))
    if not first or not last or not encoded_line(first[1]) or not encoded_line(last[1]):
        raise ValueError('incomplete or unsupported new-file binary framing')
    return {'path':(path[1] or path[2]).decode('ascii'),'offset':begin,'bytes':end-begin}


def scan(path, block_size=BLOCK):
    """Hash once and locate Git section headers in chunks. Only matched headers and tails are revisited."""
    sha = hashlib.sha256()
    ranges = []
    start = None
    base = -1
    carry = b'\n'
    size = 0
    last_byte = None
    starts_with_diff = None
    with path.open('rb') as stream:
        # The synthetic leading newline gives the first header the same anchor as later headers.
        while True:
            chunk = stream.read(block_size)
            if chunk:
                size += len(chunk)
                sha.update(chunk)
                last_byte = chunk[-1]
            window = carry+chunk
            ready = max(0,len(window)-KEEP) if chunk else len(window)
            at = window.find(MARK)
            while 0 <= at < ready:
                pos = base+at+1
                if starts_with_diff is None:
                    starts_with_diff = pos==0
                if start is not None:
                    ranges.append((start,pos))
                    start = None
                if window.startswith(PREFIXES,at+len(MARK)):
                    start = pos
                at = window.find(MARK,at+len(MARK))
            if not chunk:
                break
            base += ready
            carry = window[ready:]
        if start is not None:
            ranges.append((start,size))
        digest = sha.hexdigest()
        result = {'method':METHOD,'source_sha256':digest,'patch_bytes':size}
        try:
            if size and (not starts_with_diff or last_byte!=10):
                raise ValueError('incomplete or unsupported Git diff envelope')
            parts = [item for a,b in ranges if (item:=section(stream,a,b)) is not None]
            if len({item['path'] for item in parts})!=len(parts):
                raise ValueError('multiple added binary segments for the same path')
        except (OSError,ValueError) as error:
            return digest,dict(**result,state='unverified',issue=str(error))
    return digest,dict(**result,state='verified',sections=parts,section_bytes=sum(s['bytes'] for s in parts))


def reusable(value, sha, size):
    if (not isinstance(value,dict) or value.get('method')!=METHOD or value.get('state')!='verified'
            or value.get('source_sha256')!=sha or value.get('patch_bytes')!=size
            or not isinstance(value.get('sections'),list)):
        return False
    end = total = 0
    seen = set()
    for section in value['sections']:
        if not isinstance(section,dict):
            return False
        name = section.get('path')
        offset, length = section.get('offset'),section.get('bytes')
        if (not isinstance(name,str) or not re.fullmatch(r'core\.[0-9]{1,250}',name) or name in seen
                or type(offset) is not int or type(length) is not int or offset<end or length<=0 or offset+length>size):
            return False
        end = offset+length
        total += length
        seen.add(name)
    return type(value.get('section_bytes')) is int and value['section_bytes']==total


def previous_results(path, suite_sha, selection_sha):
    cache = {}
    if not path.is_file() or path!=path.resolve():
        return cache
    try:
        previous=json.loads(path.read_bytes())
        if previous['suite_protocol']['sha256']!=suite_sha or previous['selection']['sha256']!=selection_sha:
            return cache
        for task in previous['tasks']:
            for cell in task['trials']:
                patch=cell.get('patch')
                value=cell.get('root_core_binary_diff')
                if patch and reusable(value,patch['sha256'],patch['bytes']):
                    cache[patch['sha256']]=value
    except (KeyError,OSError,TypeError,ValueError):
        pass
    return cache
