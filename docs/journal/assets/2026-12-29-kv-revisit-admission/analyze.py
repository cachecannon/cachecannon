import csv, sys
rows = list(csv.DictReader(open(sys.argv[1])))
I = lambda r, k: int(r[k])
base = {(r['trace'], r['cap_label']): r for r in rows if r['arm'] == 'admit-all'}
def hr(r): return 100.0 * I(r,'hit_chunks') / I(r,'touches')
order = ['50%','25%','10%','5%','2%','1%','unbounded']
def table(trace, arms):
    print(f"\n#### {trace}\n")
    print("| cap | D (chunks) | arm | missed chunks | chunk hit % | stored chunks | Δhit (pp) | Δstore (%) | gate-on % of requests | no-mark % of requests | requests with more misses than admit-all | with fewer |")
    print("|---|---|---|---|---|---|---|---|---|---|---|---|")
    for cap in order:
        b = base[(trace, cap)]
        for r in rows:
            if r['trace'] != trace or r['cap_label'] != cap or r['arm'] not in arms: continue
            dh = hr(r) - hr(b)
            ds = 100.0 * (I(r,'stored_chunks') - I(b,'stored_chunks')) / I(b,'stored_chunks')
            g = 100.0 * I(r,'gate_on_requests') / I(r,'requests')
            nm = 100.0 * I(r,'no_mark_requests') / I(r,'requests')
            reg = '–' if r['arm']=='admit-all' else f"{I(r,'regressed_requests'):,}"
            imp = '–' if r['arm']=='admit-all' else f"{I(r,'improved_requests'):,}"
            print(f"| {cap} | {r['cap_chunks']} | {r['arm']} | {I(r,'missed_chunks'):,} | {hr(r):.3f} | {I(r,'stored_chunks'):,} | {dh:+.3f} | {ds:+.2f} | {g:.2f} | {nm:.2f} | {reg} | {imp} |")
mode = sys.argv[2]
if mode == 'main':
    for t in ['coder','thinking','traceA','freeinference']:
        table(t, ['admit-all','revisit-gated','revisit-always'])
elif mode == 'diag':
    for t in ['coder','thinking','traceA','freeinference']:
        print(f"\n#### {t} (diagnostic arms; capacities where the gate turned on)\n")
        print("| cap | arm | chunk hit % | Δhit (pp) | Δstore (%) | gate-on % |")
        print("|---|---|---|---|---|---|")
        for cap in order:
            b = base[(t,cap)]
            g = [r for r in rows if r['trace']==t and r['cap_label']==cap and r['arm']=='revisit-gated'][0]
            if I(g,'gate_on_requests') == 0: continue
            for r in rows:
                if r['trace']==t and r['cap_label']==cap and r['arm'] in ('revisit-gated','diag-gated-nomark-only','diag-gated-suppress-all'):
                    dh = hr(r)-hr(b); ds = 100.0*(I(r,'stored_chunks')-I(b,'stored_chunks'))/I(b,'stored_chunks')
                    print(f"| {cap} | {r['arm']} | {hr(r):.3f} | {dh:+.3f} | {ds:+.2f} | {100.0*I(r,'gate_on_requests')/I(r,'requests'):.2f} |")
elif mode == 'traceB':
    print("| cap | D | gate-on % of requests, revisit-gated | gate-on % that admit-all's writes would give |")
    print("|---|---|---|---|")
    for cap in order:
        b = base[('traceB',cap)]
        g = [r for r in rows if r['trace']=='traceB' and r['cap_label']==cap and r['arm']=='revisit-gated'][0]
        print(f"| {cap} | {g['cap_chunks']} | {100.0*I(g,'gate_on_requests')/I(g,'requests'):.2f} | {100.0*I(b,'gate_on_requests')/I(b,'requests'):.2f} |")
elif mode == 'merged':
    print("| cap | capacity (chunks) | admit-all hit chunks (this run) |")
    print("|---|---|---|")
    for cap in order:
        b = base[('merged',cap)]
        print(f"| {cap} | {b['cap_chunks']} | {I(b,'hit_chunks'):,} |")
