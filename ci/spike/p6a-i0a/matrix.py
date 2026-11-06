import json,subprocess,sys,os,hashlib
sys.dont_write_bytecode=True
d=os.path.dirname(os.path.abspath(__file__)); py=sys.executable; os.chdir(d); os.environ["PYTHONDONTWRITEBYTECODE"]="1"
subprocess.run([py,"fixture.py","paint","base","exp.png"],check=True,stdout=subprocess.DEVNULL)
print(json.dumps({"expected_png_sha256":hashlib.sha256(open("exp.png","rb").read()).hexdigest()}))
for p in ["base","win_band","win_base","neg_wrong_photo","neg_wrong_crop","neg_wrong_colour"]:
    r=subprocess.run([py,"raster.py",p+".pdf",p+".ppm","--dpi","100"],capture_output=True,text=True)
    c=subprocess.run([py,"compare.py","exp.png",p+".ppm","--spec","spec.json"],capture_output=True,text=True)
    print(json.dumps({"pdf":p,"raster":json.loads(r.stdout) if r.returncode==0 else r.stderr[-300:],"cmp":json.loads(c.stdout) if c.returncode==0 else c.stderr[-300:]}))
