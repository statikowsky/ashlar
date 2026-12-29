"""The 3D scene of the app icon, for Blender. `build.sh` runs it.

Blender -b --factory-startup -P pinwheel.py -- <size> <samples> <output name> cut|square

cut:    one image with the rounded corners, for .icns and .ico
square: the full square in three layers (joints, stones, center), for Icon Composer
"""
import bpy, bmesh, math, sys
from mathutils import Vector
size, samples, out, shape = sys.argv[sys.argv.index("--")+1:][:4]
size, samples = int(size), int(samples)

def lin(h, k=1.0):
    c = [int(h[i:i+2],16)/255 for i in (1,3,5)]
    return tuple(k*(x/12.92 if x<=.04045 else ((x+.055)/1.055)**2.4) for x in c)+(1,)

# four stone tones (top, right, bottom, left), then the light in the center and the surface
V = dict(tones=["#6A6968","#565554","#4E4D4C","#605F5E"], glow="#FF6A1C", core="#FFC07A", spill=60, power=7.0, rough=.5, grain=.35, coat=0, joint="#08080A")

# ---- 2D shapes
S, R, GAP = 8.24, 1.854, .17
def squircle(n=24):
    a,b,c,d,e,f,g,h,i = 1.52866483,1.08849323,.86840689,.66993427,.065496,.63149399,.074911,.37282392,.16906013
    segs = [[(a,0),(b,0),(c,0),(d,e)],[(f,g),(h,i),(i,h),(g,f)],[(e,d),(0,c),(0,b),(0,a)]]
    q = []
    for s in segs:
        for k in range(n+1):
            t=k/n; w=((1-t)**3,3*t*(1-t)**2,3*t*t*(1-t),t**3)
            q.append((sum(w[j]*s[j][0] for j in range(4))*R, sum(w[j]*s[j][1] for j in range(4))*R))
    H=S/2; pts=[]
    for sx,sy,rev in ((1,1,False),(1,-1,True),(-1,-1,False),(-1,1,True)):
        pts += [(sx*(H-u), sy*(H-v)) for u,v in (reversed(q) if rev else q)]
    return pts[::-1]                         # counter-clockwise
def clip(poly, n, c):                        # keep n.p <= c
    o=[]
    for i,p in enumerate(poly):
        q=poly[(i+1)%len(poly)]; a=n[0]*p[0]+n[1]*p[1]-c; b=n[0]*q[0]+n[1]*q[1]-c
        if a<=0: o.append(p)
        if a*b<0: t=a/(a-b); o.append((p[0]+t*(q[0]-p[0]), p[1]+t*(q[1]-p[1])))
    return o
def clean(p, eps=1e-4):
    o=[]
    for q in p:
        if not o or math.dist(q,o[-1])>eps: o.append(q)
    if math.dist(o[0],o[-1])<=eps: o.pop()
    return o
def normals(p):
    r=[]
    for i,a in enumerate(p):
        b=p[(i+1)%len(p)]; d=math.dist(a,b); r.append(((b[1]-a[1])/d, -(b[0]-a[0])/d))
    return r
def rounded(poly, rc):                       # points with their outward normal, for a corner radius rc
    poly=clean(poly); inner=poly
    for p,n in zip(poly, normals(poly)): inner=clip(inner, n, n[0]*p[0]+n[1]*p[1]-rc)
    inner=clean(inner); ns=normals(inner); o=[]
    for i,v in enumerate(inner):
        a0=math.atan2(ns[i-1][1],ns[i-1][0]); a1=math.atan2(ns[i][1],ns[i][0]); d=(a1-a0)%(2*math.pi)
        k=max(1,math.ceil(d/math.radians(4)))
        for j in range(k+1):
            a=a0+d*j/k; o.append((v,(math.cos(a),math.sin(a))))
    return o, rc

def slab(name, poly, z0, z1, bevel, rc, mat, seg=14):
    pts, rc = rounded(poly, rc); bm=bmesh.new(); rings=[]
    prof=[(0,z0)]+[(bevel*(1-math.cos(t)), z1-bevel*(1-math.sin(t))) for t in (math.pi/2*k/seg for k in range(seg+1))]
    for d,z in prof: rings.append([bm.verts.new((v[0]+(rc-d)*n[0], v[1]+(rc-d)*n[1], z)) for v,n in pts])
    for A,B in zip(rings,rings[1:]):
        for i in range(len(A)):
            j=(i+1)%len(A); bm.faces.new((A[i],A[j],B[j],B[i])).smooth=True
    bm.faces.new(rings[-1])
    me=bpy.data.meshes.new(name); bm.to_mesh(me); bm.free()
    ob=bpy.data.objects.new(name, me); me.materials.append(mat); bpy.context.collection.objects.link(ob); return ob

# ---- materials
def nodes(name):
    m=bpy.data.materials.new(name); m.use_nodes=True; return m, m.node_tree.nodes, m.node_tree.links
def stone_mat(name, color, k):
    m,N,L=nodes(name); b=N["Principled BSDF"]; g=V["grain"]
    co=N.new("ShaderNodeTexCoord"); mp=N.new("ShaderNodeMapping"); mp.inputs["Location"].default_value=(k*7.3,k*3.1,k*5.7); L.new(co.outputs["Object"],mp.inputs["Vector"])
    def noise(scale,detail):
        n=N.new("ShaderNodeTexNoise"); n.inputs["Scale"].default_value=scale; n.inputs["Detail"].default_value=detail; L.new(mp.outputs["Vector"],n.inputs["Vector"]); return n.outputs[0]
    big, fine = noise(.9,8), noise(9,10)
    r=N.new("ShaderNodeValToRGB"); e=r.color_ramp.elements
    e[0].position,e[1].position=.3,.7; e[0].color=lin(color,1-.28*min(1,g+.15)); e[1].color=lin(color,1.04)
    L.new(big,r.inputs[0]); L.new(r.outputs[0],b.inputs["Base Color"])
    b.inputs["Roughness"].default_value=V["rough"]; b.inputs["Coat Weight"].default_value=V["coat"]; b.inputs["Coat Roughness"].default_value=.12
    b1=N.new("ShaderNodeBump"); b1.inputs["Strength"].default_value=.35*g; b1.inputs["Distance"].default_value=.10; L.new(fine,b1.inputs["Height"])
    b2=N.new("ShaderNodeBump"); b2.inputs["Strength"].default_value=.5*g; b2.inputs["Distance"].default_value=.25; L.new(noise(1.7,4),b2.inputs["Height"]); L.new(b1.outputs[0],b2.inputs["Normal"])
    L.new(b2.outputs[0],b.inputs["Normal"]); return m

bpy.ops.wm.read_factory_settings(use_empty=True)
sc=bpy.context.scene
E=1.2                                        # how far the square goes past the picture
sq=squircle() if shape=="cut" else [(-S/2-E,-S/2-E),(S/2+E,-S/2-E),(S/2+E,S/2+E),(-S/2-E,S/2+E)]
u=(S-2*GAP)/3; f=u+GAP; t=2*u+GAP; H=S/2
def rect(x,y,w,h):                           # y goes down, as in the flat icon
    far=0 if shape=="cut" else 2*E           # an outer side goes past the picture, so no edge shows there
    x0,x1,y0,y1 = x-(far if x<.01 else 0), x+w+(far if x+w>S-.01 else 0), y-(far if y<.01 else 0), y+h+(far if y+h>S-.01 else 0)
    p=sq
    for n,c in (((-1,0),H-x0),((1,0),x1-H),((0,1),H-y0),((0,-1),y1-H)): p=clip(p,n,c)
    return p
spec=[(0,0,t,u,1.50),(2*f,0,u,t,1.46),(f,2*f,t,u,1.42),(0,f,u,t,1.47)]
for i,(x,y,w,h,z) in enumerate(spec):
    slab(f"stone{i}", rect(x,y,w,h), 0, z, .24, .26, stone_mat(f"stone{i}",V["tones"][i],i+1))
jm,N,L=nodes("joint"); N["Principled BSDF"].inputs["Base Color"].default_value=lin(V["joint"]); N["Principled BSDF"].inputs["Roughness"].default_value=.9
k=(17+1.26-.35)/17*.996; base=[(x*k,y*k) for x,y in sq]; slab("base", base, -.3, .35, .1, .2, jm)
gm,N,L=nodes("glow"); N.remove(N["Principled BSDF"]); em=N.new("ShaderNodeEmission"); em.inputs[0].default_value=lin(V["glow"]); 
# the camera sees a softer light than the stones do, so that the color stays
lp=N.new("ShaderNodeLightPath"); mr=N.new("ShaderNodeMapRange"); mr.inputs["To Min"].default_value=V["power"]; mr.inputs["To Max"].default_value=1.12
L.new(lp.outputs["Is Camera Ray"],mr.inputs["Value"]); L.new(mr.outputs[0],em.inputs[1]); L.new(em.outputs[0],N["Material Output"].inputs["Surface"])
tc=N.new("ShaderNodeTexCoord"); sx=N.new("ShaderNodeVectorMath"); sx.operation="MULTIPLY"; sx.inputs[1].default_value=(1,1,0); L.new(tc.outputs["Object"],sx.inputs[0])
ln=N.new("ShaderNodeVectorMath"); ln.operation="LENGTH"; L.new(sx.outputs[0],ln.inputs[0])
cr=N.new("ShaderNodeValToRGB"); cr.color_ramp.interpolation="EASE"; e=cr.color_ramp.elements; e[0].position,e[1].position=.05,1.0; e[0].color=lin(V["core"]); e[1].color=lin(V["glow"])
dv=N.new("ShaderNodeMath"); dv.operation="DIVIDE"; dv.inputs[1].default_value=1.75; L.new(ln.outputs["Value"],dv.inputs[0]); L.new(dv.outputs[0],cr.inputs[0]); L.new(cr.outputs[0],em.inputs[0])
pl=bpy.data.lights.new("spill","POINT"); pl.energy=V["spill"]; pl.color=lin(V["glow"])[:3]; pl.shadow_soft_size=.5
po=bpy.data.objects.new("spill",pl); po.location=(0,0,2.3); po.visible_camera=False; po.visible_glossy=False; sc.collection.objects.link(po)
slab("center", rect(f+.05,f+.05,u-.1,u-.1), 0, .95, .22, .28, gm)

# ---- light and camera
# The white lights are low, so that the center is the brightest part and its light shows on the stones.
def area(loc, size, power, color=(1,1,1)):
    l=bpy.data.lights.new("a","AREA"); l.size=size; l.energy=power; l.color=color
    o=bpy.data.objects.new("a",l); o.location=loc; o.rotation_euler=(Vector((0,0,1))-Vector(loc)).to_track_quat('-Z','Y').to_euler(); sc.collection.objects.link(o)
area((-6,8,8),4,605,(1,.97,.92)); area((8,-7,6),6,418,(.95,.97,1)); area((0,11,3),5,165)
w=bpy.data.worlds.new("w"); sc.world=w; w.use_nodes=True; w.node_tree.nodes["Background"].inputs[0].default_value=(.94,.96,1,1); w.node_tree.nodes["Background"].inputs[1].default_value=.22
cam=bpy.data.cameras.new("c"); D=17; cam.angle=2*math.atan((5.12 if shape=="cut" else S/2)/D); co=bpy.data.objects.new("c",cam); co.location=(0,0,D+1.26); sc.collection.objects.link(co); sc.camera=co

sc.render.engine="CYCLES"; cy=sc.cycles; cy.samples=samples; cy.use_denoising=True; cy.max_bounces=8
try:
    p=bpy.context.preferences.addons["cycles"].preferences; p.compute_device_type="METAL"; p.get_devices()
    for d in p.devices: d.use=(d.type=="METAL")
    cy.device="GPU"
except Exception as e: print("CPU:",e)
sc.render.film_transparent=True; sc.render.resolution_x=sc.render.resolution_y=size
sc.render.image_settings.file_format="PNG"; sc.render.image_settings.color_mode="RGBA"
for v in ("Khronos PBR Neutral","AgX","Standard"):
    try: sc.view_settings.view_transform=v; print("VIEW",v); break
    except TypeError: pass
def shot(name, seen):
    for o in sc.objects:
        if o.type=="MESH": o.visible_camera=any(o.name.startswith(p) for p in seen)
    sc.render.filepath=name; bpy.ops.render.render(write_still=True)
if shape=="cut": shot(out+".png", ("stone","base","center"))
else:
    for n,p in (("joints","base"),("stones","stone"),("center","center")): shot(f"{out}-{n}.png",(p,))
