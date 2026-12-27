# dev helper: show.py [target-substring] [verdict-substring]
import json,glob,os,sys
F=os.path.join(os.path.dirname(os.path.abspath(__file__)),'../../../../build/abi-fuzz/findings/*.json')
pat=sys.argv[1] if len(sys.argv)>1 else ''
import re
for f in sorted(glob.glob(F)):
    d=json.load(open(f)); c=d['case']; k=d['kind']
    if not any(p in c['target'] for p in pat.split(',')): continue
    n=next(iter(k)) if isinstance(k,dict) else k; v=k[n]
    fails=v[1] if n=='Crash' else v if isinstance(v,list) else []
    s=' '.join(f"{x['dir']}:{x['path']}" for x in fails[:4])[:200]
    if n=='Signature': s=fails[0]['path'][:260]
    extra=('('+str(v[0])+')' if n=='Crash' else '' if isinstance(v,list) else ' '+str(v)[:200])
    ct=d.get('controls'); w={True:'ok',False:'BAD',None:'?'}; ct=f"C2C={w[ct['c']]} R2R={w[ct['rust']]}"
    if 'known-' in f and 'known' not in pat: continue
    print(f"## {f.split('/')[-1][:-5]} x{d['count']} {ct} {n}{extra} {s}")
    if 'known-' in f and 'known' not in pat: continue
    for x in c['funcs']:
        if x['params'] or x.get('ret') or x.get('va'): print('   ',x['conv'],json.dumps(x['params']).replace('"',''),'...'+json.dumps(x['va']).replace('"','') if x.get('va') is not None else '','->',json.dumps(x.get('ret')).replace('"',''))
    for x in c.get('extras',[]): print('    X',json.dumps(x['kind']),json.dumps(x['tys']).replace('"',''))
    for l in d.get('llvm',[]):
        if 'llvm.mem' in l or '= type' in l: continue
        if 'define' in l and re.search(r'_\d+(@@?\d+)?"?\(',l): print('     ',re.sub(r'dso_local |noundef |define |dead_on_unwind |noalias |writable |unnamed_addr','',l.strip())[:190])
