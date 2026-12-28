import re,sys
v=[];late=0;n=0
for l in sys.stdin:
    if 'pressed @' not in l: continue
    n+=1; late+='LATE' in l
    m=re.search(r'started [^"]*elsewhere[^"]*@([\d.]+)',l)
    if m: v.append(float(m[1])-float(re.search(r'pressed @([\d.]+)',l)[1]))
v.sort(); q=lambda x:round(v[int(x*(len(v)-1))]) if v else None
print(sys.argv[1],'n',n,'late',late,'started after press: median',q(.5),'p90',q(.9),'max',q(1))
