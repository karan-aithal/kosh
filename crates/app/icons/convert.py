import json,sys,os
from fontTools.ttLib import TTFont
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.pens.recordingPen import RecordingPen
src,out=sys.argv[1:3]; os.makedirs(out,exist_ok=True)
f=TTFont(src+'/font/lucide.ttf'); gs=f.getGlyphSet(); cmap=f.getBestCmap()
info=json.load(open(src+'/font/info.json')); upm=f['head'].unitsPerEm; asc=f['hhea'].ascent
names="panel-left panel-right arrow-left arrow-right arrow-up house folder folder-open star search columns-2 command menu plus clipboard-paste scissors copy pencil trash-2 eye eye-off file-output file-input ellipsis arrow-up-down x pause play rotate-ccw hard-drive usb server monitor layers file file-text file-code database music image film archive disc type presentation sheet globe app-window download image camera chevron-right check list layout-grid columns-3 stretch-horizontal".split()
for n in dict.fromkeys(names):
    if n not in info: print("missing",n); continue
    cp=info[n]['encodedCode'].lstrip('\\'); g=cmap[int(cp,16)]
    k=24/upm
    def path(only=None):
        rec=RecordingPen(); gs[g].draw(rec); cs=[];cur=[]
        for op in rec.value:
            cur.append(op)
            if op[0] in('closePath','endPath'): cs.append(cur);cur=[]
        if only=='outer': cs=[max(cs,key=lambda c:max(p[0] for o in c for p in o[1] if p)-min(p[0] for o in c for p in o[1] if p))]
        p=SVGPathPen(gs,ntos=lambda v:('%.2f'%v).rstrip('0').rstrip('.')); t=TransformPen(p,(k,0,0,-k,0,asc*k))
        for c in cs:
            for o,a in c: getattr(t,o)(*a)
        return p.getCommands()
    def w(name,d): open(f'{out}/{name}-symbolic.svg','w').write(f'<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="{d}"/></svg>\n')
    w('fm-'+n,path())
    if n=='folder': w('fm-folder-full',path('outer'))
