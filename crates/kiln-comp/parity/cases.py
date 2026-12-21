# kiln-comp parity cases: each pairs a Blender compositor node tree with the equivalent `comp` graph.
# Node spec: (bl_idname, {input identifier: value}, {prop: value}, {input identifier: src}); src = "render",
# a node index, or (node index, output identifier). The last node feeds the group output.
import math

R = "render"


def glare(**kw):
    d = {"Type": "Bloom", "Quality": "High"}
    d.update(kw)
    return ("CompositorNodeGlare", d, {}, {"Image": R})


def one(t, ins, kiln, props=None, links=None):
    return {"nodes": [(t, ins, props or {}, links or {"Image": R})], "kiln": kiln}


CASES = {}

# --- Glare (survey rank 1: Bloom High dominates) ---
CASES["glare_bloom_high"] = {
    "nodes": [glare(**{"Highlights Threshold": 1.0, "Highlights Smoothness": 0.1, "Strength": 0.8, "Size": 0.6})],
    "kiln": "comp g glare type=bloom quality=high threshold=1 smooth=0.1 strength=0.8 size=0.6",
}
CASES["glare_bloom_k8"] = {
    "nodes": [glare(**{"Highlights Threshold": 0.9, "Strength": 0.3, "Size": 0.5})],
    "kiln": "comp g glare type=bloom quality=high threshold=0.9 strength=0.3 size=0.5",
}
CASES["glare_bloom_medium"] = {
    "nodes": [glare(Quality="Medium", **{"Highlights Threshold": 0.95, "Highlights Smoothness": 0.5, "Strength": 0.5, "Size": 0.42, "Saturation": 0.7, "Tint": (1.0, 0.8, 0.6, 1.0)})],
    "kiln": "comp g glare type=bloom quality=medium threshold=0.95 smooth=0.5 strength=0.5 size=0.42 sat=0.7 tint=1,0.8,0.6",
}
CASES["glare_bloom_low_clamp"] = {
    "nodes": [glare(Quality="Low", **{"Clamp Highlights": True, "Maximum Highlights": 2.0, "Size": 0.8})],
    "kiln": "comp g glare type=bloom quality=low clamp=true max=2 size=0.8",
}
CASES["glare_streaks"] = {
    "nodes": [glare(Type="Streaks", **{"Streaks": 4, "Streaks Angle": math.radians(30), "Iterations": 3, "Fade": 0.9, "Color Modulation": 0.25})],
    "kiln": "comp g glare type=streaks quality=high streaks=4 angle=30 iterations=3 fade=0.9 colmod=0.25",
}
CASES["glare_streaks_medium"] = {
    "nodes": [glare(Type="Streaks", Quality="Medium", **{"Streaks": 6, "Iterations": 4, "Fade": 0.85, "Strength": 0.6})],
    "kiln": "comp g glare type=streaks quality=medium streaks=6 iterations=4 fade=0.85 strength=0.6",
}
CASES["glare_ghosts"] = {
    "nodes": [glare(Type="Ghosts", Quality="Medium", **{"Iterations": 3, "Color Modulation": 0.4})],
    "kiln": "comp g glare type=ghosts quality=medium iterations=3 colmod=0.4",
}
CASES["glare_star_diag"] = {
    "nodes": [glare(Type="Simple Star", **{"Iterations": 3, "Fade": 0.9, "Diagonal Star": True})],
    "kiln": "comp g glare type=simple_star quality=high iterations=3 fade=0.9 diagonal=true",
}
CASES["glare_star_axis"] = {
    "nodes": [glare(Type="Simple Star", Quality="Medium", **{"Iterations": 4, "Fade": 0.8, "Diagonal Star": False})],
    "kiln": "comp g glare type=simple_star quality=medium iterations=4 fade=0.8 diagonal=false",
}

# --- Filter (survey rank 2: Sobel in the toon outline graph) ---
for name, bl in [("sobel", "Sobel"), ("soften", "Soften"), ("laplace", "Laplace"), ("kirsch", "Kirsch"),
                 ("shadow", "Shadow"), ("sharpen", "Box Sharpen"), ("prewitt", "Prewitt"), ("sharpen_diamond", "Diamond Sharpen")]:
    CASES["filter_" + name] = one("CompositorNodeFilter", {"Type": bl, "Fac": 0.9}, f"comp f filter type={name} fac=0.9")

# --- Mix (all blend modes; B is a constant colour, one case with an image B) ---
for bt in ["MIX", "DARKEN", "MULTIPLY", "BURN", "LIGHTEN", "SCREEN", "DODGE", "ADD", "OVERLAY", "SOFT_LIGHT",
           "LINEAR_LIGHT", "DIFFERENCE", "EXCLUSION", "SUBTRACT", "DIVIDE", "HUE", "SATURATION", "COLOR", "VALUE"]:
    CASES["mix_" + bt.lower()] = {
        "nodes": [("ShaderNodeMix", {"Factor_Float": 0.7, "B_Color": (0.3, 0.6, 0.9, 1.0)},
                   {"data_type": "RGBA", "blend_type": bt}, {"A_Color": R})],
        "kiln": f"comp m mix b=0.3,0.6,0.9,1 fac=0.7 blend={bt.lower()}",
    }
CASES["mix_image_b_clamp"] = {
    "nodes": [("CompositorNodeExposure", {"Exposure": -1.5}, {}, {"Image": R}),
              ("ShaderNodeMix", {"Factor_Float": 0.6}, {"data_type": "RGBA", "blend_type": "SCREEN", "clamp_result": True},
               {"A_Color": R, "B_Color": 0})],
    "kiln": "comp e exposure ev=-1.5\ncomp m mix in=render b=e fac=0.6 blend=screen clamp=true",
}

# --- Colour nodes ---
CASES["exposure"] = one("CompositorNodeExposure", {"Exposure": -1.2}, "comp e exposure ev=-1.2")
CASES["bright_contrast_up"] = one("CompositorNodeBrightContrast", {"Bright": 10.0, "Contrast": 25.0}, "comp b bright_contrast bright=10 contrast=25")
CASES["bright_contrast_down"] = one("CompositorNodeBrightContrast", {"Bright": -5.0, "Contrast": -20.0}, "comp b bright_contrast bright=-5 contrast=-20")
CASES["hsv"] = one("CompositorNodeHueSat", {"Hue": 0.6, "Saturation": 1.3, "Value": 0.9, "Fac": 0.8}, "comp h hsv hue=0.6 sat=1.3 val=0.9 fac=0.8")
CASES["color_balance_lgg"] = one(
    "CompositorNodeColorBalance",
    {"Type": "Lift/Gamma/Gain", "Base Lift": 0.05, "Color Lift": (1.0, 0.95, 0.9, 1.0), "Base Gamma": 1.1,
     "Color Gamma": (0.95, 1.0, 1.05, 1.0), "Base Gain": 1.2, "Color Gain": (1.05, 1.0, 0.92, 1.0), "Fac": 0.9},
    "comp c color_balance mode=lgg lift=0.05 lift_color=1,0.95,0.9 gamma=1.1 gamma_color=0.95,1,1.05 gain=1.2 gain_color=1.05,1,0.92 fac=0.9")
CASES["color_balance_cdl"] = one(
    "CompositorNodeColorBalance",
    {"Type": "Offset/Power/Slope (ASC-CDL)", "Base Offset": 0.01, "Color Offset": (0.02, 0.0, -0.01, 1.0),
     "Base Power": 1.1, "Color Power": (1.0, 0.95, 1.05, 1.0), "Base Slope": 0.9, "Color Slope": (1.1, 1.0, 0.95, 1.0)},
    "comp c color_balance mode=cdl offset=0.01 offset_color=0.02,0,-0.01 power=1.1 power_color=1,0.95,1.05 slope=0.9 slope_color=1.1,1,0.95")
CASES["color_balance_whitepoint"] = one(
    "CompositorNodeColorBalance",
    {"Type": "White Point", "Input Temperature": 4500.0, "Input Tint": 5.0, "Output Temperature": 6500.0, "Output Tint": 10.0},
    "comp c color_balance mode=whitepoint in_temp=4500 in_tint=5 out_temp=6500 out_tint=10")
CASES["curves_c"] = {
    "nodes": [("CompositorNodeCurveRGB", {}, {"curves": {3: [(0, 0), (0.3, 0.2), (0.7, 0.85), (1, 1)]}}, {"Image": R})],
    "kiln": "comp c curves c=0:0,0.3:0.2,0.7:0.85,1:1",
}
CASES["curves_rgb_levels"] = {
    "nodes": [("CompositorNodeCurveRGB", {"Black Level": (0.02, 0.01, 0.0, 1.0), "White Level": (0.95, 1.0, 1.1, 1.0), "Fac": 0.85},
               {"curves": {0: [(0, 0.05), (0.5, 0.55), (1, 1)], 1: [(0, 0), (1, 0.95)], 2: [(0, 0.02), (0.4, 0.35), (1, 1)],
                           3: [(0, 0), (0.25, 0.18), (0.75, 0.82), (1, 1)]}}, {"Image": R})],
    "kiln": "comp c curves r=0:0.05,0.5:0.55,1:1 g=0:0,1:0.95 b=0:0.02,0.4:0.35,1:1 c=0:0,0.25:0.18,0.75:0.82,1:1 black=0.02,0.01,0 white=0.95,1,1.1 fac=0.85",
}
CASES["curves_filmlike"] = {
    "nodes": [("CompositorNodeCurveRGB", {}, {"tone": "FILMLIKE", "curves": {3: [(0, 0), (0.3, 0.2), (0.7, 0.85), (1, 1)]}}, {"Image": R})],
    "kiln": "comp c curves c=0:0,0.3:0.2,0.7:0.85,1:1 film_like=true",
}

# --- Blur ---
CASES["blur_gauss"] = one("CompositorNodeBlur", {"Size": (8.0, 8.0), "Type": "Gaussian"}, "comp b blur size=8,8 type=gauss")
CASES["blur_box"] = one("CompositorNodeBlur", {"Size": (5.0, 3.0), "Type": "Flat"}, "comp b blur size=5,3 type=box")
CASES["blur_mitch"] = one("CompositorNodeBlur", {"Size": (12.0, 12.0), "Type": "Mitch"}, "comp b blur size=12 type=mitch")
CASES["blur_tent"] = one("CompositorNodeBlur", {"Size": (6.0, 10.0), "Type": "Tent"}, "comp b blur size=6,10 type=tent")

# --- Lens distortion ---
CASES["lens_radial"] = one("CompositorNodeLensdist", {"Type": "Radial", "Distortion": 0.1, "Dispersion": 0.05}, "comp l lens distort=0.1 dispersion=0.05")
CASES["lens_radial_fit"] = one("CompositorNodeLensdist", {"Type": "Radial", "Distortion": -0.08, "Dispersion": 0.1, "Fit": True}, "comp l lens distort=-0.08 dispersion=0.1 fit=true")
CASES["lens_horizontal"] = one("CompositorNodeLensdist", {"Type": "Horizontal", "Dispersion": 0.1}, "comp l lens type=horizontal dispersion=0.1")

# --- Masks ---
CASES["ellipse_mask"] = {
    "nodes": [("CompositorNodeEllipseMask", {"Position": (0.4, 0.6), "Size": (0.5, 0.3), "Rotation": math.radians(20), "Value": 0.8}, {}, {})],
    "kiln": "comp m ellipse_mask pos=0.4,0.6 size=0.5,0.3 rot=20 value=0.8",
}
CASES["box_mask_multiply"] = {
    "nodes": [("CompositorNodeEllipseMask", {"Position": (0.5, 0.5), "Size": (0.7, 0.6)}, {}, {}),
              ("CompositorNodeBoxMask", {"Operation": "Multiply", "Position": (0.55, 0.45), "Size": (0.5, 0.4), "Rotation": math.radians(-15), "Value": 0.6},
               {}, {"Mask": (0, "Mask")})],
    "kiln": "comp e ellipse_mask pos=0.5,0.5 size=0.7,0.6\ncomp m box_mask mask=e op=multiply pos=0.55,0.45 size=0.5,0.4 rot=-15 value=0.6",
}

# --- Alpha over ---
for mode, bl in [("over", "Over"), ("disjoint", "Disjoint Over"), ("conjoint", "Conjoint Over")]:
    CASES["alpha_over_" + mode] = {
        "nodes": [("CompositorNodeAlphaOver", {"Foreground": (0.9, 0.4, 0.1, 0.6), "Fac": 0.8, "Type": bl, "Straight Alpha": mode == "over"},
                   {}, {"Background": R})],
        "kiln": f"comp a alpha_over fg=0.9,0.4,0.1,0.6 fac=0.8 mode={mode} straight={'true' if mode == 'over' else 'false'}",
    }

# --- Graphs ---
FIVE = {
    "nodes": [
        ("CompositorNodeExposure", {"Exposure": 0.3}, {}, {"Image": R}),
        ("CompositorNodeGlare", {"Type": "Bloom", "Quality": "High", "Highlights Threshold": 1.0, "Strength": 0.8, "Size": 0.6}, {}, {"Image": 0}),
        ("CompositorNodeColorBalance", {"Type": "Lift/Gamma/Gain", "Base Lift": 0.02, "Base Gain": 1.05, "Color Gain": (1.03, 1.0, 0.95, 1.0)}, {}, {"Image": 1}),
        ("CompositorNodeCurveRGB", {}, {"curves": {3: [(0, 0), (0.25, 0.2), (0.75, 0.8), (1, 1)]}}, {"Image": 2}),
        ("CompositorNodeLensdist", {"Type": "Radial", "Distortion": 0.0, "Dispersion": 0.03}, {}, {"Image": 3}),
    ],
    "kiln": "comp e exposure ev=0.3\n"
            "comp g glare type=bloom quality=high threshold=1 strength=0.8 size=0.6\n"
            "comp c color_balance mode=lgg lift=0.02 gain=1.05 gain_color=1.03,1,0.95\n"
            "comp k curves c=0:0,0.25:0.2,0.75:0.8,1:1\n"
            "comp l lens dispersion=0.03",
}
CASES["graph_5node"] = FIVE

# Full graph of an eval scene: motion_graphics (A-motion_graphics r1/r2): Glare Bloom High on the render.
SCENE_GRAPH = {
    "nodes": [glare(**{"Highlights Threshold": 1.0, "Highlights Smoothness": 0.1, "Strength": 0.8, "Size": 0.6})],
    "kiln": "comp g glare type=bloom quality=high threshold=1 smooth=0.1 strength=0.8 size=0.6",
}

# Debug cases (not part of the table).
DEBUG = {
    "dbg_cdl_pos": one("CompositorNodeColorBalance",
                       {"Type": "Offset/Power/Slope (ASC-CDL)", "Base Offset": 0.01, "Color Offset": (0.02, 0.0, 0.01, 1.0),
                        "Base Power": 1.1, "Color Power": (1.0, 0.95, 1.05, 1.0), "Base Slope": 0.9, "Color Slope": (1.1, 1.0, 0.95, 1.0)},
                       "comp c color_balance mode=cdl offset=0.01 offset_color=0.02,0,0.01 power=1.1 power_color=1,0.95,1.05 slope=0.9 slope_color=1.1,1,0.95"),
    "dbg_cdl_slope": one("CompositorNodeColorBalance", {"Type": "Offset/Power/Slope (ASC-CDL)", "Base Slope": 0.9},
                         "comp c color_balance mode=cdl slope=0.9"),
    "dbg_cdl_power": one("CompositorNodeColorBalance", {"Type": "Offset/Power/Slope (ASC-CDL)", "Base Power": 1.1},
                         "comp c color_balance mode=cdl power=1.1"),
    "dbg_cdl_offset": one("CompositorNodeColorBalance", {"Type": "Offset/Power/Slope (ASC-CDL)", "Base Offset": 0.05},
                          "comp c color_balance mode=cdl offset=0.05"),
    "dbg_curve_r": {"nodes": [("CompositorNodeCurveRGB", {}, {"curves": {0: [(0, 0.05), (0.5, 0.55), (1, 1)]}}, {"Image": R})],
                    "kiln": "comp c curves r=0:0.05,0.5:0.55,1:1"},
    "dbg_curve_g": {"nodes": [("CompositorNodeCurveRGB", {}, {"curves": {1: [(0, 0), (1, 0.95)]}}, {"Image": R})],
                    "kiln": "comp c curves g=0:0,1:0.95"},
    "dbg_curve_levels": {"nodes": [("CompositorNodeCurveRGB", {"Black Level": (0.02, 0.01, 0.0, 1.0), "White Level": (0.95, 1.0, 1.1, 1.0)}, {}, {"Image": R})],
                         "kiln": "comp c curves black=0.02,0.01,0 white=0.95,1,1.1"},
    "dbg_curve_fac": {"nodes": [("CompositorNodeCurveRGB", {"Fac": 0.85}, {"curves": {3: [(0, 0), (0.3, 0.2), (0.7, 0.85), (1, 1)]}}, {"Image": R})],
                      "kiln": "comp c curves c=0:0,0.3:0.2,0.7:0.85,1:1 fac=0.85"},
}
C4 = [(0, 0), (0.25, 0.18), (0.75, 0.82), (1, 1)]
C4K = "c=0:0,0.25:0.18,0.75:0.82,1:1"
DEBUG.update({
    "dbg_cr": {"nodes": [("CompositorNodeCurveRGB", {}, {"curves": {0: [(0, 0.05), (0.5, 0.55), (1, 1)], 3: C4}}, {"Image": R})],
               "kiln": "comp c curves r=0:0.05,0.5:0.55,1:1 " + C4K},
    "dbg_cg": {"nodes": [("CompositorNodeCurveRGB", {}, {"curves": {1: [(0, 0), (1, 0.95)], 3: C4}}, {"Image": R})],
               "kiln": "comp c curves g=0:0,1:0.95 " + C4K},
    "dbg_cb": {"nodes": [("CompositorNodeCurveRGB", {}, {"curves": {2: [(0, 0.02), (0.4, 0.35), (1, 1)], 3: C4}}, {"Image": R})],
               "kiln": "comp c curves b=0:0.02,0.4:0.35,1:1 " + C4K},
    "dbg_clev": {"nodes": [("CompositorNodeCurveRGB", {"Black Level": (0.02, 0.01, 0.0, 1.0), "White Level": (0.95, 1.0, 1.1, 1.0)}, {"curves": {3: C4}}, {"Image": R})],
                 "kiln": "comp c curves black=0.02,0.01,0 white=0.95,1,1.1 " + C4K},
})

# --- Math (all operations; input a = render luminance * 0.25 - 0.3, so negatives and > 1 both occur) ---
MATH_OPS = [
    ("add", "ADD"), ("subtract", "SUBTRACT"), ("multiply", "MULTIPLY"), ("divide", "DIVIDE"),
    ("multiply_add", "MULTIPLY_ADD"), ("power", "POWER"), ("logarithm", "LOGARITHM"), ("sqrt", "SQRT"),
    ("inverse_sqrt", "INVERSE_SQRT"), ("absolute", "ABSOLUTE"), ("exponent", "EXPONENT"), ("minimum", "MINIMUM"),
    ("maximum", "MAXIMUM"), ("less_than", "LESS_THAN"), ("greater_than", "GREATER_THAN"), ("sign", "SIGN"),
    ("compare", "COMPARE"), ("smooth_min", "SMOOTH_MIN"), ("smooth_max", "SMOOTH_MAX"), ("round", "ROUND"),
    ("floor", "FLOOR"), ("ceil", "CEIL"), ("truncate", "TRUNC"), ("fraction", "FRACT"), ("modulo", "MODULO"),
    ("floored_modulo", "FLOORED_MODULO"), ("wrap", "WRAP"), ("snap", "SNAP"), ("pingpong", "PINGPONG"),
    ("sine", "SINE"), ("cosine", "COSINE"), ("tangent", "TANGENT"), ("arcsine", "ARCSINE"),
    ("arccosine", "ARCCOSINE"), ("arctangent", "ARCTANGENT"), ("arctan2", "ARCTAN2"), ("sinh", "SINH"),
    ("cosh", "COSH"), ("tanh", "TANH"), ("radians", "RADIANS"), ("degrees", "DEGREES"),
]
MATH_BC = {"power": (2.2, 0.35), "logarithm": (10.0, 0.35), "compare": (1.0, 0.5), "smooth_min": (1.0, 0.5),
           "smooth_max": (1.0, 0.5), "wrap": (1.5, -0.2), "snap": (0.3, 0.35), "pingpong": (0.8, 0.35),
           "arctan2": (0.5, 0.35), "multiply_add": (0.8, 0.1)}
PRE_MATH = ("ShaderNodeMath", {"Value_001": 0.25, "Value_002": -0.3}, {"operation": "MULTIPLY_ADD"}, {"Value": R})
PRE_MATH_K = "comp s math op=multiply_add b=0.25 c=-0.3\n"


def math_case(op, bl, clamp=False):
    b, c = MATH_BC.get(op, (0.7, 0.35))
    return {
        "nodes": [PRE_MATH, ("ShaderNodeMath", {"Value_001": b, "Value_002": c}, {"operation": bl, "use_clamp": clamp}, {"Value": 0})],
        "kiln": PRE_MATH_K + f"comp m math op={op} b={b} c={c} clamp={'true' if clamp else 'false'}",
    }


for op, bl in MATH_OPS:
    CASES["math_" + op] = math_case(op, bl)
CASES["math_multiply_clamp"] = math_case("multiply", "MULTIPLY", clamp=True)

# --- Vector Math (all operations; a = render rgb * (0.5,0.4,0.3) - (0.2,0.1,0.25)) ---
VEC_OPS = [
    ("add", "ADD"), ("subtract", "SUBTRACT"), ("multiply", "MULTIPLY"), ("divide", "DIVIDE"),
    ("multiply_add", "MULTIPLY_ADD"), ("cross", "CROSS_PRODUCT"), ("project", "PROJECT"), ("reflect", "REFLECT"),
    ("refract", "REFRACT"), ("faceforward", "FACEFORWARD"), ("dot", "DOT_PRODUCT"), ("distance", "DISTANCE"),
    ("length", "LENGTH"), ("scale", "SCALE"), ("normalize", "NORMALIZE"), ("absolute", "ABSOLUTE"),
    ("power", "POWER"), ("sign", "SIGN"), ("minimum", "MINIMUM"), ("maximum", "MAXIMUM"), ("floor", "FLOOR"),
    ("ceil", "CEIL"), ("fraction", "FRACTION"), ("modulo", "MODULO"), ("wrap", "WRAP"), ("snap", "SNAP"),
    ("round", "ROUND"), ("sine", "SINE"), ("cosine", "COSINE"), ("tangent", "TANGENT"),
]
VB, VC = (0.3, -0.6, 0.8), (0.2, 0.1, -0.4)
PRE_VEC = ("ShaderNodeVectorMath", {"Vector_001": (0.5, 0.4, 0.3), "Vector_002": (-0.2, -0.1, -0.25)},
           {"operation": "MULTIPLY_ADD"}, {"Vector": R})
PRE_VEC_K = "comp v vector_math op=multiply_add b=0.5,0.4,0.3 c=-0.2,-0.1,-0.25\n"
for op, bl in VEC_OPS:
    scale = 0.75 if op == "refract" else 1.3
    CASES["vmath_" + op] = {
        "nodes": [PRE_VEC, ("ShaderNodeVectorMath", {"Vector_001": VB, "Vector_002": VC, "Scale": scale},
                            {"operation": bl}, {"Vector": 0})],
        "out": "Value" if op in ("dot", "distance", "length") else "Vector",
        "kiln": PRE_VEC_K + f"comp m vector_math op={op} b=0.3,-0.6,0.8 c=0.2,0.1,-0.4 scale={scale}",
    }

# --- Map Range ---
CASES["map_range_linear"] = {
    "nodes": [("ShaderNodeMapRange", {"From Min": 0.1, "From Max": 2.0, "To Min": 1.0, "To Max": -0.5}, {"data_type": "FLOAT", "interpolation_type": "LINEAR", "clamp": True}, {"Value": R})],
    "kiln": "comp m map_range from_min=0.1 from_max=2 to_min=1 to_max=-0.5",
}
CASES["map_range_linear_noclamp"] = {
    "nodes": [("ShaderNodeMapRange", {"From Min": 0.1, "From Max": 2.0, "To Min": 1.0, "To Max": -0.5}, {"data_type": "FLOAT", "interpolation_type": "LINEAR", "clamp": False}, {"Value": R})],
    "kiln": "comp m map_range from_min=0.1 from_max=2 to_min=1 to_max=-0.5 clamp=false",
}
CASES["map_range_stepped"] = {
    "nodes": [("ShaderNodeMapRange", {"From Min": 0.0, "From Max": 1.5, "Steps": 3.0}, {"data_type": "FLOAT", "interpolation_type": "STEPPED"}, {"Value": R})],
    "kiln": "comp m map_range from_max=1.5 steps=3 interp=stepped",
}
CASES["map_range_smoothstep"] = {
    "nodes": [("ShaderNodeMapRange", {"From Min": 0.2, "From Max": 0.9, "To Min": 0.1, "To Max": 0.8}, {"data_type": "FLOAT", "interpolation_type": "SMOOTHSTEP"}, {"Value": R})],
    "kiln": "comp m map_range from_min=0.2 from_max=0.9 to_min=0.1 to_max=0.8 interp=smoothstep",
}
CASES["map_range_smootherstep"] = {
    "nodes": [("ShaderNodeMapRange", {"From Min": 0.9, "From Max": 0.2}, {"data_type": "FLOAT", "interpolation_type": "SMOOTHERSTEP"}, {"Value": R})],
    "kiln": "comp m map_range from_min=0.9 from_max=0.2 interp=smootherstep",
}
CASES["map_range_vec_linear"] = {
    "nodes": [("ShaderNodeMapRange", {"From_Min_FLOAT3": (0.0, 0.1, 0.2), "From_Max_FLOAT3": (1.0, 2.0, 0.8), "To_Min_FLOAT3": (0.0, 1.0, 0.2), "To_Max_FLOAT3": (1.0, 0.0, 0.6)},
               {"data_type": "FLOAT_VECTOR", "interpolation_type": "LINEAR", "clamp": False}, {"Vector": R})],
    "out": "Vector",
    "kiln": "comp m map_range type=vector from_min=0,0.1,0.2 from_max=1,2,0.8 to_min=0,1,0.2 to_max=1,0,0.6 clamp=false",
}
CASES["map_range_vec_stepped"] = {
    "nodes": [("ShaderNodeMapRange", {"From_Max_FLOAT3": (1.0, 1.5, 2.0), "Steps_FLOAT3": (2.0, 4.0, 6.0)},
               {"data_type": "FLOAT_VECTOR", "interpolation_type": "STEPPED", "clamp": True}, {"Vector": R})],
    "out": "Vector",
    "kiln": "comp m map_range type=vector from_max=1,1.5,2 steps=2,4,6 interp=stepped",
}
CASES["map_range_vec_smoothstep"] = {
    "nodes": [("ShaderNodeMapRange", {"From_Min_FLOAT3": (0.1, 0.1, 0.1), "From_Max_FLOAT3": (0.9, 0.7, 1.2)},
               {"data_type": "FLOAT_VECTOR", "interpolation_type": "SMOOTHSTEP"}, {"Vector": R})],
    "out": "Vector",
    "kiln": "comp m map_range type=vector from_min=0.1 from_max=0.9,0.7,1.2 interp=smoothstep",
}

# --- Socket conversions and the toon outline chain (Filter Sobel -> Length -> Map Range -> Mix factor) ---
CASES["conv_vector_to_float"] = {
    "nodes": [PRE_VEC, ("ShaderNodeMath", {"Value_001": 2.0}, {"operation": "MULTIPLY"}, {"Value": 0})],
    "kiln": PRE_VEC_K + "comp m math op=multiply b=2",
}
CASES["toon_outline_chain"] = {
    "nodes": [
        ("CompositorNodeFilter", {"Type": "Sobel", "Fac": 1.0}, {}, {"Image": R}),
        ("ShaderNodeVectorMath", {}, {"operation": "LENGTH"}, {"Vector": 0}),
        ("ShaderNodeMapRange", {"From Min": 0.3, "From Max": 1.2}, {"data_type": "FLOAT"}, {"Value": (1, "Value")}),
        ("ShaderNodeMix", {"B_Color": (0.02, 0.02, 0.03, 1.0)}, {"data_type": "RGBA", "blend_type": "MIX"},
         {"A_Color": R, "Factor_Float": (2, "Result")}),
    ],
    "kiln": "comp f filter type=sobel\ncomp l vector_math op=length\ncomp r map_range in=l from_min=0.3 from_max=1.2\n"
            "comp m mix in=render b=0.02,0.02,0.03,1 fac=r",
}
