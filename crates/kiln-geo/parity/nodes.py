"""Values of `tests/data/nodes.json`: small node graphs evaluated by Blender 5.3.1.
   blender -b --factory-startup --python nodes.py -- nodes.json"""
import bpy, json, sys
out={}
me=bpy.data.meshes.new("m"); ob=bpy.data.objects.new("o",me); bpy.context.scene.collection.objects.link(ob)
mod=ob.modifiers.new("g","NODES")
def run(name, build):
    t=bpy.data.node_groups.new("x","GeometryNodeTree")
    t.interface.new_socket("Geometry",in_out="OUTPUT",socket_type="NodeSocketGeometry")
    go=t.nodes.new("NodeGroupOutput")
    def N(k,props={},**ins):
        n=t.nodes.new(k)
        for a,b in props.items(): setattr(n,a,b)
        for a,b in ins.items():
            a=a.replace("_"," ")
            s=[x for x in n.inputs if x.enabled and x.name==a][0]
            if hasattr(b,"is_output"): t.links.new(b,s)
            else: s.default_value=b
        return n
    o=lambda n,k=0: ([x for x in n.outputs if x.enabled][k] if isinstance(k,int) else [x for x in n.outputs if x.enabled and x.name==k][0])
    t.links.new(build(N,o), go.inputs[0])
    mod.node_group=t
    dg=bpy.context.evaluated_depsgraph_get(); dg.update()
    gs=ob.evaluated_get(dg).evaluated_geometry()
    r={}
    f=lambda v:[round(x,6) for x in v]
    def at(d):
        a={}
        for x in d.attributes:
            if x.name in("pc","v","w"):
                a[x.name]=[ [round(y,6) for y in e.vector] if hasattr(e,"vector") else round(e.value,6) for e in x.data]
        return a
    if gs.mesh and len(gs.mesh.vertices): r["pos"]=[f(v.co) for v in gs.mesh.vertices]; r["faces"]=[list(p.vertices) for p in gs.mesh.polygons]; r["at"]=at(gs.mesh)
    if gs.curves: r["curve"]=[f(p.position) for p in gs.curves.points]; r["cyc"]=[bool(x.value) for x in gs.curves.attributes["cyclic"].data] if "cyclic" in gs.curves.attributes else []
    if gs.pointcloud: r["pts"]=[f(p.co) for p in gs.pointcloud.points]; r["at"]=at(gs.pointcloud)
    ip=gs.instances_pointcloud()
    if ip: r["inst"]=[[round(x,6) for row in e.value for x in row] for e in ip.attributes["instance_transform"].data]
    out[name]=r
G="GeometryNode"
def store(N,o,geo,val,name="v",ty="FLOAT_VECTOR"): return o(N(G+"StoreNamedAttribute",{"data_type":ty},Geometry=geo,Name=name,Value=val))
run("spiral",lambda N,o:o(N(G+"CurveSpiral",Resolution=5,Rotations=1.3,Start_Radius=1.0,End_Radius=2.0,Height=2.0)))
run("spiral_r",lambda N,o:o(N(G+"CurveSpiral",Resolution=5,Rotations=1.3,Start_Radius=1.0,End_Radius=2.0,Height=2.0,Reverse=True)))
run("star",lambda N,o:o(N(G+"CurveStar",Points=3,Inner_Radius=1.0,Outer_Radius=2.0,Twist=0.3)))
run("rect",lambda N,o:o(N(G+"CurvePrimitiveQuadrilateral",Width=3.0,Height=2.0)))
run("arc",lambda N,o:o(N(G+"CurveArc",Resolution=5,Radius=2.0,Start_Angle=0.4,Sweep_Angle=2.0)))
# control points only: the evaluated points through Curve to Points
run("bezier",lambda N,o:o(N(G+"CurveToPoints",{"mode":"EVALUATED"},Curve=o(N(G+"CurvePrimitiveBezierSegment",Resolution=5,Start=(-1,0,0),Start_Handle=(-.5,.5,0),End_Handle=(0,0,1),End=(1,0,0))))))
def pts(N,o):
    c=N(G+"CurveToPoints",Curve=o(N(G+"CurveSpiral",Resolution=5,Rotations=1.3)),Count=4)
    return store(N,o,store(N,o,o(c),o(c,"Tangent"),"v"),o(c,"Normal"),"w")
run("to_points",pts)
run("to_points_rot",lambda N,o:(lambda c:store(N,o,o(c),o(c,"Rotation"),"v"))(N(G+"CurveToPoints",Curve=o(N(G+"CurveSpiral",Resolution=5,Rotations=1.3)),Count=4)))
run("trim",lambda N,o:o(N(G+"TrimCurve",Curve=o(N(G+"CurveSpiral",Resolution=5,Rotations=1.3)),Start=0.2,End=0.7)))
grid=lambda N,o:o(N(G+"MeshGrid",Size_X=2.0,Size_Y=2.0,Vertices_X=3,Vertices_Y=3))
for nm,kw in {"noise":{}, "noise_b":dict(Scale=3.3,Detail=3.4,Roughness=.7,Lacunarity=2.2,Distortion=.8)}.items():
    run(nm,lambda N,o,kw=kw:(lambda n:store(N,o,store(N,o,grid(N,o),o(n,"Color"),"v"),o(n,"Factor"),"w","FLOAT"))(N("ShaderNodeTexNoise",**kw)))
al=lambda ax,pv:(lambda N,o:store(N,o,grid(N,o),o(N("FunctionNodeAlignRotationToVector",{"axis":ax,"pivot_axis":pv},Rotation=(.2,.3,.4),Factor=.8,Vector=o(N(G+"InputPosition"))))))
run("align_z",al("Z","AUTO")); run("align_x_z",al("X","Z"))
sel=lambda N,o:o(N("FunctionNodeCompare",{"data_type":"INT","operation":"LESS_THAN"},A=o(N(G+"InputIndex")),B=2))
run("extrude",lambda N,o:o(N(G+"ExtrudeMesh",Mesh=grid(N,o),Selection=sel(N,o),Offset_Scale=.5,Individual=False)))
run("extrude_i",lambda N,o:o(N(G+"ExtrudeMesh",Mesh=grid(N,o),Selection=sel(N,o),Offset_Scale=.5,Individual=True)))
run("extrude_cube",lambda N,o:o(N(G+"ExtrudeMesh",Mesh=o(N(G+"MeshCube")),Selection=sel(N,o),Offset_Scale=.5,Individual=False)))
run("scale_el",lambda N,o:o(N(G+"ScaleElements",Geometry=grid(N,o),Selection=sel(N,o),Scale=.5)))
run("subdiv",lambda N,o:o(N(G+"SubdivideMesh",Mesh=o(N(G+"MeshCircle",{"fill_type":"NGON"},Vertices=5)),Level=1)))
run("fill",lambda N,o:o(N(G+"FillCurve",Curve=o(N(G+"CurvePrimitiveQuadrilateral",Width=3.0,Height=2.0)))))
run("ico",lambda N,o:o(N(G+"MeshIcoSphere",Radius=1.0,Subdivisions=1)))
def ins(k,**kw):
    def f(N,o):
        g=N(G+"InstanceOnPoints",Points=o(N(G+"MeshLine",Count=2,Start_Location=(1,2,3),Offset=(0,0,1))),Instance=o(N(G+"MeshCube")),Rotation=(.2,.3,.4),Scale=(1,2,3))
        return o(N(k,Instances=o(g),**kw))
    return f
for l in (True,False):
    s="_l" if l else "_w"
    run("tr"+s,ins(G+"TranslateInstances",Translation=(.5,.6,.7),Local_Space=l))
    run("ro"+s,ins(G+"RotateInstances",Rotation=(.5,.6,.7),Pivot_Point=(.1,.2,.3),Local_Space=l))
    run("sc"+s,ins(G+"ScaleInstances",Scale=(.5,.6,.7),Center=(.1,.2,.3),Local_Space=l))
run("prox",lambda N,o:(lambda p:store(N,o,store(N,o,o(N(G+"MeshLine",Count=3,Start_Location=(2,0,0),Offset=(-1.3,.4,.9))),o(p,"Position"),"v"),o(p,"Distance"),"w","FLOAT"))(N(G+"Proximity",Geometry=o(N(G+"MeshCube")))))
def mr(it):
    return lambda N,o:store(N,o,grid(N,o),o(N("ShaderNodeMapRange",{"interpolation_type":it},Value=o(N("ShaderNodeSeparateXYZ",Vector=o(N(G+"InputPosition")))),From_Min=-.7,From_Max=1.4,To_Min=2.0,To_Max=5.0)),"w","FLOAT")
for it in "LINEAR","SMOOTHSTEP","SMOOTHERSTEP": run("map_"+it.lower(),mr(it))
run("del_pt",lambda N,o:o(N(G+"DeleteGeometry",{"domain":"POINT"},Geometry=grid(N,o),Selection=sel(N,o))))
run("del_face",lambda N,o:o(N(G+"DeleteGeometry",{"domain":"FACE"},Geometry=grid(N,o),Selection=sel(N,o))))
run("curve_circle_fill_tris",lambda N,o:o(N(G+"FillCurve",Curve=o(N(G+"CurvePrimitiveCircle",Resolution=5)))))
def vor(**kw):
    ps={k:kw.pop(k) for k in ("feature","distance") if k in kw}
    edge=ps.get("feature")=="DISTANCE_TO_EDGE"
    def f(N,o):
        n=N("ShaderNodeTexVoronoi",ps,**kw); x=store(N,o,grid(N,o),o(n,"Distance"),"w","FLOAT")
        return x if edge else store(N,o,x,o(n,"Color"),"v")
    return f
def vor_pos(N,o): return store(N,o,grid(N,o),o(N("ShaderNodeTexVoronoi",Scale=2.3),"Position"),"v")
run("vor",vor()); run("vor_pos",vor_pos); run("vor_f2",vor(feature="F2",distance="MANHATTAN",Scale=2.3))
run("vor_smooth",vor(feature="SMOOTH_F1",Scale=1.7,Smoothness=.6)); run("vor_edge",vor(feature="DISTANCE_TO_EDGE",Scale=1.7,Randomness=.8))
run("vor_oct",vor(distance="MINKOWSKI",Scale=1.3,Exponent=1.7,Detail=2.4,Roughness=.6,Lacunarity=2.1))
ico=lambda N,o:o(N(G+"MeshIcoSphere",Radius=1.3,Subdivisions=2))
def ray(k,ty,a):
    def f(N,o):
        n=N(G+"Raycast",{"data_type":"FLOAT_VECTOR"},Target_Geometry=ico(N,o),Attribute=o(N(G+"InputPosition")),Source_Position=o(N(G+"InputPosition")),Ray_Direction=(.3,.2,-1),Ray_Length=1.6)
        return store(N,o,grid(N,o),o(n,k),a,ty)
    return f
for k,ty,a in (("Hit Position","FLOAT_VECTOR","v"),("Hit Normal","FLOAT_VECTOR","v"),("Hit Distance","FLOAT","w"),("Attribute","FLOAT_VECTOR","v")): run("ray_"+k.split()[-1].lower(),ray(k,ty,a))
run("s_index",lambda N,o:store(N,o,grid(N,o),o(N(G+"SampleIndex",{"data_type":"FLOAT_VECTOR","domain":"FACE"},Geometry=o(N(G+"MeshCube")),Value=o(N(G+"InputPosition")),Index=o(N("ShaderNodeMath",{"operation":"MULTIPLY"},Value=o(N(G+"InputIndex")))))),"v"))
run("s_near",lambda N,o:store(N,o,grid(N,o),o(N(G+"SampleNearest",{"domain":"FACE"},Geometry=o(N(G+"MeshCube")),Sample_Position=o(N("ShaderNodeCombineXYZ",X=.31,Y=.2,Z=o(N(G+"InputIndex")))))),"w","INT"))
run("s_surf",lambda N,o:store(N,o,grid(N,o),o(N(G+"SampleNearestSurface",{"data_type":"FLOAT_VECTOR"},Mesh=ico(N,o),Value=o(N(G+"InputPosition")),Sample_Position=o(N("ShaderNodeCombineXYZ",X=.31,Y=.2,Z=o(N(G+"InputIndex")))))),"v"))
def ring(N,o):
    j=N(G+"JoinGeometry"); t=j.id_data
    for r in (1.0,2.0): t.links.new(o(N(G+"CurvePrimitiveCircle",Resolution=8,Radius=r)),j.inputs[0])
    return o(N(G+"FillCurve",Curve=o(j)))
run("fill_hole",ring)
json.dump(out,open(sys.argv[-1],"w"))
