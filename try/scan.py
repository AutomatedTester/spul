import re,sys,collections
c=collections.Counter(); shown=0
for l in open(sys.argv[1],errors='replace'):
    if 'DIAG' not in l or ' RAW ' not in l: continue
    ev=l.split(' RAW ')[1].strip().split(' | ')
    try: i=next(k for k,e in enumerate(ev) if 'spulInput' in e)
    except StopIteration: c['no input']+=1; continue
    j=next((k for k,e in enumerate(ev) if 'got "done"' in e),len(ev))
    mid=ev[i:j]
    early=[e for e in mid if '"idle"' in e]
    empty=[e for e in mid if '{"spulFrame":[]}' in e]
    k='idle before done' if early else 'empty report before done' if empty else 'clean'
    c[k]+=1
    if k!='clean' and shown<4: shown+=1; print(k,'\n  ','\n   '.join(ev[max(0,i-6):j+3]))
print(c)
