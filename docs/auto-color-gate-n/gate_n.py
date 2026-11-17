# Gate N (see GATE-N.md). usage: gate_n.py <fotella-tag> <set: tune|hold|all> [picasa_dir_tune picasa_dir_hold]
import json,sys,numpy as np
sys.path.insert(0,'/Volumes/Scratch/fotella-wt/logs-r4/autocolor')
from gatelib import *
N1_LIMIT=5.0; N2_FLOOR=2.0
NOISE={'mean':0.04,'p5':1.0,'p95':1.0}          # measured on the tune 9 (picasa/tune/k*ne.jpg vs original, ROI), see GATE-N.md
MARGIN={k:(0.5 if v<=0.5 else v+0.5) for k,v in NOISE.items()}
def run(tag,which):
    sel=json.load(open('/Volumes/Scratch/fotella-wt/logs-r4/autocolor/tb/sel.json')); rows=[]
    for s in sel:
        if which=='tune' and s['hold']: continue
        if which=='hold' and not s['hold']: continue
        k=s['k']; d='tune' if not s['hold'] else 'hold'
        o,mm=sel_masks(s); ne=load(f"picasa/{d}/k{k:03d}ne.jpg"); code,_=picasa_geom(s,o,ne)
        mo=orient_arr(mm,code); oo=orient_arr(o,code)
        P=stat(load(f"picasa/{d}/k{k:03d}ac.jpg")[mo].astype(int))
        import os
        fp=f"tb/out/{tag}-{k:03d}.v5.png"
        Fimg=orient_arr(load(fp),code) if os.path.exists(fp) else oo      # no op stored -> output = input
        F=stat(Fimg[mo].astype(int)); I=stat(oo[mo].astype(int)); N=stat(ne[mo].astype(int))
        n1=max(float(np.abs(F[st]-P[st]).max()) for st in F)
        sF,sP=spreads(F),spreads(P)
        n2d={st:(sF[st],max(N2_FLOOR,sP[st]+MARGIN[st])) for st in sF}
        n2=all(a<=b for a,b in n2d.values())
        castF,castI=sF['mean'],spreads(I)['mean']
        rows.append({'k':k,'hold':s['hold'],'strict':k in STRICT,'n1_max':n1,'n1':n1<=N1_LIMIT,'F_spread':sF,'P_spread':sP,'I_spread':spreads(I),'n2_limits':{st:b for st,(a,b) in n2d.items()},'n2':n2,'castF':castF,'castI':castI,'n3':castF<=castI+1e-9,
            'F':{x:np.round(v,1).tolist() for x,v in F.items()},'P':{x:np.round(v,1).tolist() for x,v in P.items()}})
        rows[-1]['pass']=rows[-1]['n1'] and rows[-1]['n2'] and rows[-1]['n3']
    return rows
def show(rows,label):
    print(f'--- {label}: N1 parity (<=5.0) | N2 floor-relative Q5 | N3 no harm | all')
    for r in rows:
        print(f"#{r['k']:3d} {'H' if r['hold'] else 'T'} {'S' if r['strict'] else '-'} N1 {r['n1_max']:5.2f} {'ok ' if r['n1'] else 'NO '}| N2 F(mean,p5,p95)={r['F_spread']['mean']:.1f},{r['F_spread']['p5']:.0f},{r['F_spread']['p95']:.0f} P={r['P_spread']['mean']:.1f},{r['P_spread']['p5']:.0f},{r['P_spread']['p95']:.0f} lim={r['n2_limits']['mean']:.2f},{r['n2_limits']['p5']:.2f},{r['n2_limits']['p95']:.2f} {'ok ' if r['n2'] else 'NO '}| N3 cast {r['castI']:.1f}->{r['castF']:.1f} {'ok ' if r['n3'] else 'NO '}| {'PASS' if r['pass'] else 'FAIL'}")
    for nm,f in (('all',lambda r:True),('strict10',lambda r:r['strict'])):
        l=[r for r in rows if f(r)]
        if l: print(f"{label} {nm}: n={len(l)} N1 {sum(r['n1'] for r in l)} N2 {sum(r['n2'] for r in l)} N3 {sum(r['n3'] for r in l)} all {sum(r['pass'] for r in l)}  GATE {'PASS' if all(r['pass'] for r in l) else 'FAIL'}")
if __name__=='__main__':
    rows=run(sys.argv[1],sys.argv[2]); show(rows,f"{sys.argv[1]} {sys.argv[2]}")
    json.dump(rows,open(f"/Volumes/Scratch/fotella-wt/logs-r4/autocolor/tb/gate-{sys.argv[1]}-{sys.argv[2]}.json",'w'),indent=1)
