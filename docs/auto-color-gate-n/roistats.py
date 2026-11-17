import json, sys, numpy as np
from PIL import Image
def stats(path,roi):
    a=np.asarray(Image.open(path).convert('RGB'))
    x0,y0,x1,y1=roi; p=a[y0:y1,x0:x1].reshape(-1,3).astype(np.int32)
    return a,p
def pstat(p,mask):
    q=p[mask]
    m=q.mean(0); p5=np.percentile(q,5,axis=0,method='lower'); p95=np.percentile(q,95,axis=0,method='lower')
    return m,p5,p95
def spread(v): return float(np.max(v)-np.min(v))
def mask_of(p0):  # fixed from INPUT only
    lum=p0@np.array([.2126,.7152,.0722])
    return (p0.max(1)<250)&(lum>=20)
