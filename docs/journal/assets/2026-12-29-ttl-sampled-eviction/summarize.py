import csv, sys, statistics as S
from collections import defaultdict
rows=list(csv.DictReader(open(sys.argv[1])))
d=defaultdict(list)
for r in rows: d[(int(r['speedup']),int(r['cap']),int(r['ttl_s']))].append(r)
caps=[(25418,'50%'),(1525,'3%'),(508,'1%')]
def m(v): return S.mean(v)
def sd(v): return S.stdev(v) if len(v)>1 else 0
print("speedup cap ttl n hit%mean hit%sd hit%min hit%max gain_pp(mean) gain_se cached%mean evicted expired_act expired_lazy peak final")
for sp in sorted({k[0] for k in d}):
  for cap,name in caps:
    base=[float(r['hit_pct']) for r in d[(sp,cap,0)]]
    for ttl in (0,300,900):
      rs=d[(sp,cap,ttl)]; h=[float(r['hit_pct']) for r in rs]
      g=m(h)-m(base); se=(sd(h)**2/len(h)+sd(base)**2/len(base))**.5
      f=lambda k: m([float(r[k]) for r in rs])
      print(f"{sp:4d} {name:>3} {ttl:4d} {len(rs)} {m(h):7.3f} {sd(h):.3f} {min(h):7.3f} {max(h):7.3f} {g:+7.3f} {se:.3f} {f('cached_pct'):7.3f} {f('evicted'):9.0f} {f('expired_active'):9.0f} {f('expired_lazy'):8.0f} {max(int(r['peak_keys']) for r in rs):6d} {f('final_keys'):7.0f}")
