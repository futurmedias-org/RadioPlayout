import json,struct,sys
g=json.load(open(sys.argv[1]+'/golden.json'))
def walk(n,out):
    if n is None: out+=b'n'
    elif n is True: out+=b't'
    elif n is False: out+=b'f'
    elif isinstance(n,str): out+=b'"'+n.encode()+b'\0'
    elif isinstance(n,(int,float)): out+=b'#'+struct.pack('<d',float(n))
    elif isinstance(n,list):
        out+=b'['
        for x in n: walk(x,out)
        out+=b']'
    else:
        out+=b'{'
        for k,v in n.items():
            out+=k.encode()+b'\0'; walk(v,out)
        out+=b'}'
def h(n):
    out=bytearray(); walk(n,out); x=14695981039346656037
    for b in out: x=((x^b)*1099511628211)&(2**64-1)
    return '%016x'%x
r={}
for k,v in g.items():
    if k=='dateHash': continue
    clear = k in('random','order','words','peaks','media.plainFile','media.tags','media.detail.1','log.lists') or k.startswith('media.page.')
    r[k]= v if clear or isinstance(v,str) else h(v)
open(sys.argv[2],'w').write('{\n'+',\n'.join(json.dumps(k)+':'+json.dumps(v,ensure_ascii=False,separators=(',',':')) for k,v in r.items())+'\n}\n')
