import json,sys,numpy as np
sys.path.insert(0,'/Volumes/Scratch/fotella-wt/logs-r4/autocolor')
from PIL import Image
from roistats import mask_of
STRICT=[1,4,5,10,16,29,30,37,43,55]
def orient_arr(a,o):
    if o==3: return a[::-1,::-1]
    if o==6: return np.rot90(a,-1)   # 90 CW
    if o==8: return np.rot90(a,1)
    return a
def load(p): return np.asarray(Image.open(p).convert('RGB'))
def roi_pixels(img,mask2d):
    return img[mask2d].astype(np.int32)
def stat(q):
    return {'mean':q.mean(0),'p5':np.percentile(q,5,axis=0,method='lower').astype(float),'p95':np.percentile(q,95,axis=0,method='lower').astype(float)}
def sel_masks(s):
    """ROI mask in original geometry (fixed from the INPUT), returns orig image, mask"""
    o=load('/Volumes/Scratch/fotella-wt/logs-r4/autocolor/tb/src/'+s['name']); x0,y0,x1,y1=s['roi']
    m=np.zeros(o.shape[:2],bool); m[y0:y1,x0:x1]=True
    p=o[m].astype(int); ok=mask_of(p); mm=m.copy(); mm[m]=ok
    return o,mm
def exif_o(s):
    return Image.open('/Volumes/Scratch/fotella-wt/logs-r4/autocolor/tb/src/'+s['name']).getexif().get(0x112) or 1
def picasa_geom(s,o,pic):
    """Return the orientation code Picasa applied: pick the transform that makes picasa-noedit closest to the input."""
    best=None
    for code in (1,3,6,8):
        t=orient_arr(o,code)
        if t.shape!=pic.shape: continue
        d=np.abs(t[::8,::8].astype(int)-pic[::8,::8].astype(int)).mean()
        if best is None or d<best[0]: best=(d,code)
    return best[1],best[0]
def spreads(st):
    return {k:float(np.ptp(v)) for k,v in st.items()}
