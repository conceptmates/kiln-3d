//! Words from Blender, three.js, Unity, Unreal, glTF and CSS. A word is read as the Kiln word only where unit, neutral
//! value, range, sign and space are the same, or the exact conversion is known; the reply shows it. Every other one is
//! answered ([`TOLD`], [`doubts`]) and never written.
use crate::out::ToolError;
use crate::text::{self, Stmt};
use std::collections::BTreeSet;

/// How the value goes over.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum How {
    /// As it is.
    Same,
    /// `1 - v`: smoothness is what roughness is not.
    Inverse,
    /// The other of on and off.
    Not,
    /// Always so in Kiln: `true` is left off.
    Always,
    /// Half a frame for `true`, none for `false`; a number is no answer to "is there blur?".
    Blur,
    /// An angle that others give in radians: degrees only when it cannot be anything else.
    Turn,
    /// Twice the number: Blender's 0.5 is Kiln's neutral 1.
    Double,
    /// 1 is 100 percent.
    Percent,
    /// Radians a second to degrees a second.
    Spin,
    /// three.js cuts holes as soon as there is a limit: `alpha=mask` with it.
    Cut,
    /// A limit that counts only together with `alpha=mask`.
    Limit,
    /// The name of a sky picture, no colour.
    Picture,
    /// The radius of a point or spot lamp.
    Point,
    /// Watts; a sun has strength.
    Watt,
    /// Nothing shines without a colour.
    Glow,
    /// A colour, not a strength.
    Shine,
    /// A place in the world: `pos=` only when nothing carries the thing.
    Place,
    /// An f-number, not a width in metres.
    Stop,
}
use How::*;

/// `(statement, words, key, how)`. Case, `_` and `-` do not count: `castShadow`, `cast_shadow`, `cast-shadow` are one word.
pub const TAKEN: &[(&str, &str, &str, How)] = &[
    ("mat", "basecolor color colour albedo albedocolor diffuse diffusecolor diffusecolour maincolor basecolorfactor", "base", Same),
    ("mat", "metallic metalness metallicfactor metalnessfactor", "metal", Same),
    ("mat", "roughness roughnessfactor", "rough", Same),
    ("mat", "smoothness glossiness", "rough", Inverse),
    ("mat", "specularintensity", "specular", Same),
    ("mat", "specularlevel speculariorlevel", "specular", Double),
    ("mat", "refractiveindex indexofrefraction", "ior", Same),
    ("mat", "transmissionweight transmissionfactor", "transmission", Same),
    ("mat", "sheenweight fuzzweight", "sheen", Same),
    ("mat", "coat coatweight clearcoatfactor", "clearcoat", Same),
    ("mat", "coatroughness clearcoatroughness clearcoatroughnessfactor", "clearcoat_rough", Same),
    ("mat", "anisotropic anisotropy", "aniso", Same),
    ("mat", "emission emissive emissioncolor emissivecolor emissivefactor", "emit", Shine),
    ("mat", "emissionstrength emissiveintensity emissionintensity emissivestrength", "emit_strength", Glow),
    ("mat", "alphamode blendmode", "alpha", Same),
    ("mat", "alphatest", "cutoff", Cut),
    ("mat", "alphacutoff alphathreshold", "cutoff", Limit),
    ("mat", "backfaceculling", "cull", Same),
    ("mat", "doublesided twosided", "cull", Not),
    ("mat", "shadeless", "unlit", Same),
    ("mat", "normalscale", "normal_scale", Same),
    ("mat", "aomapintensity occlusionstrength", "ao", Same),
    ("mat", "vertexcolor vertexcolors", "vcol", Same),
    ("mat", "subsurfaceweight", "subsurface", Same),
    ("mat", "map maintex basemap basecolormap basecolortexture albedomap albedotexture diffusemap diffusetexture colormap", "base_tex", Same),
    ("mat", "normalmap normaltexture", "normal_tex", Same),
    ("mat", "emissivemap emissionmap emissivetexture", "emit_tex", Same),
    ("mat", "aomap occlusionmap occlusiontexture", "ao_tex", Same),
    ("obj", "position location loc translation localposition", "pos", Same),
    ("obj", "worldposition", "pos", Place),
    ("obj", "rotation rotationeuler euler eulerangles localrotation", "rot", Turn),
    ("obj", "rotationdegrees", "rot", Same),
    ("obj", "scaling localscale", "scale", Same),
    ("obj", "material materials", "mat", Same),
    ("obj", "geometry", "mesh", Same),
    ("obj", "parentobject childof", "parent", Same),
    ("obj", "castshadow castshadows castsshadow castsshadows visibleshadow", "shadow", Same),
    ("obj", "receiveshadow receiveshadows receivesshadow receivesshadows", "shadow", Always),
    ("obj", "hidden hiderender hideinrender", "hide", Same),
    ("obj", "visible vis isvisible visibility", "hide", Not),
    ("obj", "visiblecamera cameravisible visibletocamera", "camera", Same),
    ("obj", "subdivision subdivisionlevels", "subsurf", Same),
    ("light", "position location loc translation", "pos", Same),
    ("light", "rotation rotationeuler euler eulerangles", "rot", Turn),
    ("light", "rotationdegrees", "rot", Same),
    ("light", "energy watts wattage", "power", Watt),
    ("light", "colour lightcolor", "color", Same),
    ("light", "temperature colortemperature kelvin cct", "temp", Same),
    ("light", "shadowsoftsize sourceradius", "radius", Point),
    ("light", "spotsize spotangle", "cone", Turn),
    ("light", "spotblend", "blend", Same),
    ("light", "castshadow castshadows castsshadows shadows useshadow", "shadow", Same),
    ("light", "visible vis enabled", "hide", Not),
    ("light", "lookat pointat target", "aim", Same),
    ("cam", "position location loc translation", "pos", Same),
    ("cam", "rotation rotationeuler euler eulerangles", "rot", Turn),
    ("cam", "rotationdegrees", "rot", Same),
    ("cam", "focal focallength lensmm", "lens", Same),
    ("cam", "fnumber aperturefstop fstop", "fstop", Same),
    ("cam", "aperture", "fstop", Stop),
    ("cam", "focusdistance dofdistance", "focus", Same),
    ("cam", "focusobject dofobject doffocusobject focustarget", "focus_obj", Same),
    ("cam", "sensorwidth", "sensor", Same),
    ("cam", "clippingrange cliprange", "clip", Same),
    ("cam", "orthoscale orthographicscale", "ortho", Same),
    ("cam", "lookat pointat target", "aim", Same),
    ("world", "colour background backgroundcolor backgroundcolour", "color", Same),
    ("world", "backgroundstrength", "strength", Same),
    ("world", "hdr env envmap environment environmentmap environmenttexture hdrimap skybox", "hdri", Picture),
    ("world", "rotation hdrirotation environmentrotation", "rot", Turn),
    ("world", "fogcolour mistcolor", "fog_color", Same),
    ("render", "resolution dimensions", "res", Same),
    ("render", "samples samplesperpixel maxsamples numsamples", "spp", Same),
    ("render", "viewtransform", "view", Same),
    ("render", "filmtransparent transparentbackground", "transparent", Same),
    ("render", "motionblur usemotionblur", "shutter", Blur),
    ("render", "motionblurshutter", "shutter", Same),
    ("render", "maxbounces lightbounces", "bounces", Same),
    ("render", "resolutionpercentage", "pct", Same),
    ("render", "resolutionscale", "pct", Percent),
    ("timeline", "framerate framespersecond", "fps", Same),
    ("timeline", "framerange", "frames", Same),
    ("mesh", "radius", "r", Same),
    ("mesh", "material", "mat", Same),
    ("key", "interpolation", "interp", Same),
    ("key", "position location translation", "pos", Same),
    ("key", "rotation rotationeuler", "rot", Turn),
    ("key", "visible", "vis", Same),
    ("body", "restitution bounciness", "bounce", Same),
    ("body", "velocity linearvelocity initialvelocity", "vel", Same),
    ("body", "angularvelocity", "spin", Spin),
    ("body", "collisionshape", "shape", Same),
    ("strip", "fontsize", "size", Same),
    ("strip", "fontfamily", "font", Same),
    ("strip", "colour textcolor", "color", Same),
    ("strip", "position", "pos", Same),
    ("strip", "content", "text", Same),
    ("strip", "channel", "ch", Same),
    ("strip", "fadein", "fade_in", Same),
    ("strip", "fadeout", "fade_out", Same),
];

/// `(statement, words, what to say)`: more than one reading, or something Kiln does another way. Ways are parted by ` || `:
/// the first one that can be filled in is said. A line in backticks holds what was sent, or it is not there: no example
/// stands in the place of a value. Holes: `{st}` the statement without the word, `{n}` the name of the thing, `{v}` the
/// value, `{num}` when it is a number, `{xyz}` three of them, `{col}` a colour, `{name}` a word, `{on}` (nothing) when it
/// is just switched on, `{turn}` an angle that cannot be radians, and others in [`hole`]. A line is printed only after a trial run took it ([`crate::held`]);
/// without one the words before it stay.
pub const TOLD: &[(&str, &str, &str)] = &[
    ("obj", "color colour base basecolor fill background backgroundcolor albedo diffuse", "a colour belongs to a material, here {mat}, which others may use, too; its own: `mat {n}Mat base={col}; {st} mat={n}Mat` || a colour belongs to a material: `mat {n}Mat base={col}; {st} mat={n}Mat` || a colour belongs to a material: base= on its mat line"),
    ("obj", "rough roughness", "a surface is a material, here {mat}: rough= on its mat line || a surface is a material: `mat {n}Mat rough={num}; {st} mat={n}Mat` || a surface is a material: rough= on its mat line"),
    ("obj", "metal metallic metalness", "a surface is a material, here {mat}: metal= on its mat line || a surface is a material: `mat {n}Mat metal={num}; {st} mat={n}Mat` || a surface is a material: metal= on its mat line"),
    ("obj", "emission emissive", "light of its own is a material's, here {mat}: emit= a colour, emit_strength= how much || light of its own is a material's: `mat {n}Mat emit={glow}; {st} mat={n}Mat` || light of its own is a material's: emit= a colour, emit_strength= how much"),
    ("obj", "transparent transparency", "see-through is the material's: a 4th number in its base=, 0 is clear, 1 is solid, and alpha=blend"),
    ("obj", "opacity alpha", "see-through is the material's, here {mat}: a 4th number in its base= and alpha=blend || see-through is a material: `mat {n}Mat base=0.8,0.8,0.8,{part} alpha=blend; {st} mat={n}Mat` || see-through is the material's: a 4th number in its base= and alpha=blend"),
    ("obj", "r radius size w h width depth length dimensions", "the size is that of its mesh {mesh}; scale=x,y,z stretches this one only || the size is that of its mesh, a line of its own"),
    ("obj", "shape type primitive kind", "a shape is a mesh: `mesh {n}Mesh {shape}; {st} mesh={n}Mesh` || a shape is a mesh, a line of its own: cube sphere cylinder cone plane torus .."),
    ("obj", "origin pivot anchor center", "it turns round the origin of its mesh; a handle elsewhere is an obj without mesh= as its parent="),
    ("obj", "mass", "`{st}; body {n}{active} mass={num}` || a body line makes it fall: active mass=<kg>"),
    ("obj", "bounciness", "`{st}; body {n}{active} bounce={num}` || a body line makes it fall: active bounce=<0..1>"),
    ("obj", "friction", "`{st}; body {n}{active} friction={num}` || a body line makes it fall: active friction=<0..1>"),
    ("obj", "rigidbody collider usegravity physics", "it falls: `{st}; body {n}{active}{on}` || a body line says it: active falls, passive stands"),
    ("obj", "iskinematic isstatic static", "`{st}; body {n} passive{on}` || a body line says it: active falls, passive stands"),
    ("obj", "zindex layer order renderorder", "what is nearer covers: pos+=0,-0.1,0 for a camera that looks along y"),
    ("obj", "lookat aim target", "a point to look at: `obj {n}Look pos={xyz}; {st}; con {n} track_to target={n}Look track=-y` || `{st}; con {n} track_to target={name} track=-y` || a con line turns it: track_to target=<name> track=-y"),
    ("obj", "texture map image", "a picture is on a material: `mat {n}Mat base_tex={v}; {st} mat={n}Mat`"),
    ("obj", "wireframe stroke border", "lines round it: outline= on its obj line, in metres, 0.004 is thin"),
    ("obj", "translate move", "a way from where it is: `{st} pos+={xyz}`; a place is pos= || a way from where it is is pos+=x,y,z, a place is pos="),
    ("obj", "rotate turn", "a turn from how it stands, in degrees: `{st} rot+={turn}`; rot= sets it || a turn from how it stands is rot+=x,y,z in degrees, in radians with rad behind each: 1.57rad"),
    ("light", "intensity brightness lumens lumen candela candelas luminosity", "power= in W, about 10 x distance² for an area lamp; a sun has strength=, 3 is a clear day"),
    ("light", "decay falloff attenuation attenuationradius cutoffdistance", "light falls off as in nature; range= cuts it off, in metres"),
    ("light", "outerconeangle innerconeangle coneangle", "cone= is the whole angle in degrees, from edge to edge"),
    ("light", "penumbra", "blend= is close to it, 0 a hard edge, 1 soft to the middle: `{st} blend={num}`"),
    ("light", "direction", "aim=x,y,z is the point it shines at"),
    ("light", "shadowbias shadowmapsize shadowresolution shadowsoftness", "shadows are traced; softer is a bigger lamp: size= of an area lamp, radius= of a point or spot, angle= of a sun"),
    ("light", "width height", "size=<width>,<height> is both, in metres"),
    ("light", "elevation azimuth altitude", "a sun by height and direction in degrees, 0 north, 90 east, with its sky: world sun=<height>,<direction>"),
    ("light", "volumetric godrays", "beams need air: `{st}; world fog=0.05{on}` || beams need air: world fog=, 0.02 thin, 0.2 thick"),
    ("cam", "fieldofview verticalfov vfov hfov", "fov= is across the wider side of the picture, in degrees; or lens= in mm"),
    ("cam", "shake handheld", "`{st}; move {n} handheld amount=0.5{on}` || a move line: move {n} handheld amount=, 0.5 is a calm hand"),
    ("cam", "height elevation", "the third number of pos= is its height in metres"),
    ("cam", "zoom", "lens= in mm: 24 is wide, 35 usual, 85 close"),
    ("cam", "dof depthoffield bokeh usedof", "fstop= blurs, 2.8 much, 11 little; what is sharp: focus=<metres> or focus_obj=<name>"),
    ("cam", "focaldistance", "metres to what is sharp: `{st} focus={num}`, or focus_obj=<name>"),
    ("cam", "orthographic isometric projection", "ortho= says how many metres the picture is wide"),
    ("cam", "orthographicsize", "ortho= is the whole width of the picture in metres"),
    ("cam", "near nearclip nearclipplane clipstart far farclip farclipplane clipend", "both in one, in metres: clip=<near>..<far>"),
    ("cam", "active main makedefault", "the first camera is used; another for some frames: a shot line, frames=<a>..<b> cam={n}"),
    ("cam", "resolution aspect aspectratio", "it is the picture's: `{st}; render res={res}` || it is the picture's: render res=<width>x<height>"),
    ("cam", "exposure", "in stops, 0 changes nothing: `{st}; render exposure={num}`"),
    ("cam", "iso shutterspeed", "brighter or darker is render exposure=, in stops, 0 changes nothing"),
    ("mat", "shininess specularpower gloss", "rough= is the other way round: 0 is a mirror, 1 is dull"),
    ("mat", "bump bumpmap bumpscale displacement displacementmap heightmap height", "relief is on the thing: disp=<grey picture> height=0.05 on its obj line"),
    ("mat", "transparent transparency glass transmissive", "faded is a 4th number in base= and alpha=blend, that alone; glass is transmission=1 rough=0"),
    ("mat", "roughnessmap metalnessmap metallicmap metallicroughnesstexture", "roughness and metal share one picture, green and blue: mr_tex=<file>"),
    ("mat", "repeat tiling texrepeat texscale uvscale textilerepeat", "x, y, turn, times across, times up, beside its base_tex=: `{st} base_tex_xf=0,0,0,{two}` || base_tex_xf=x,y,turn,times across,times up, beside its base_tex="),
    ("mat", "side", "both sides are drawn as it is; cull=true draws only the front"),
    ("mat", "wireframe outline", "lines are on the thing: outline=0.004 on its obj line"),
    ("mat", "glow bloom", "light of its own: emit= a colour, emit_strength= how much; the shine round it is a bloom line"),
    ("mat", "normalstrength normalmapstrength", "normal_scale= is close to it, 1 is the picture as it is: `{st} normal_scale={num}`"),
    ("mat", "sss subsurfacescattering", "0 to 1: `{st} subsurface={num}` || 0 to 1: `{st} subsurface=1{on}` || subsurface= goes from 0 to 1"),
    ("mat", "dirt dirty wear worn dust dusty grime weathering aged", "dust over it: `{st} dust(amount={num})`; a mark at one place: inspect what=help sel=paint || dust over it: `{st} dust(amount=0.3){on}`; a mark at one place: inspect what=help sel=paint || dust over it: dust(amount=0.3); a mark at one place: inspect what=help sel=paint"),
    ("mat", "wet wetness puddles", "wet is darker and shinier: a darker base= and a small rough="),
    ("mat", "scale size", "of a pattern: bricks(scale=2); of a photo, metres across: size=2 beside its tex="),
    ("mat", "noise variation variety randomness", "colour that changes from place to place is a block: mat {n} { base = mix(#8a7a66, #5f5446, noise(obj, 4)) }"),
    ("mat", "velvet fuzz", "a soft light edge: `{st} sheen={num}` || a soft light edge: `{st} sheen=1{on}` || sheen= goes from 0 to 1"),
    ("world", "turbidity", "sky_dust= is close to it, beside sky=true, 1 is clear air"),
    ("world", "weather", "clouds=few|broken|overcast beside sky=true; rain: `add preset=rain`"),
    ("world", "haze atmosphere atmospheric", "thin fog: `{st} fog=0.01{on}`; the blue of a day: sky=true || thin fog is fog=0.01, the blue of a day sky=true"),
    ("world", "ambient", "one colour from all sides: `{st} color={col}` || one colour from all sides: color=, and strength= how much"),
    ("world", "gradient horizoncolor zenithcolor", "a sky has its own: `{st} sky=true{on}` || a sky has its own colours: sky=true"),
    ("world", "sundirection sunrotation sunangle", "height and direction in degrees, 0 north, 90 east: sun=<height>,<direction>"),
    ("world", "exposure", "in stops, 0 changes nothing: `{st}; render exposure={num}`"),
    ("world", "sunlight light", "a sun is a lamp: `{st}; light Sunlight sun strength=3 rot=50,0,-30{on}` || a sun is a lamp: light Sunlight sun strength=, 3 is a clear day"),
    ("world", "gravity", "z is up in Kiln: `{st}; physics gravity={down}` || z is up in Kiln: physics gravity=0,0,-9.81"),
    ("world", "wind", "`{st}; physics wind={xyz}`, for fog fog_wind= beside fog= || physics wind=x,y,z in m/s, for fog fog_wind= beside fog="),
    ("world", "bloom", "`{st}; bloom threshold=1 strength=0.2{on}` || a bloom line: threshold= what glows, strength= how much"),
    ("world", "fognear fogfar fogstart fogend fogdensity mist mistdensity", "fog= is a density per metre, 0.02 thin, 0.2 thick"),
    ("world", "skycolor ambientcolor", "one colour from all sides: `{st} color={col}`"),
    ("world", "ambientintensity environmentintensity envmapintensity backgroundintensity intensity", "strength= is a factor on its colour or sky, for the light and for what is seen; 1 is as it is: `{st} strength={num}`"),
    ("render", "width height size", "`{st} res={res}` || both in one: res=<width>x<height>"),
    ("render", "fps framerate", "`{st}; timeline fps={num}`"),
    ("render", "frames frame duration", "`{st}; timeline frames={range}` || the film's length is timeline frames=<first>..<last>; for one call frames= is a word of the render tool"),
    ("render", "bloom glow", "`{st}; bloom threshold=1 strength=0.2{on}` || a bloom line: threshold= what glows, strength= how much"),
    ("render", "tonemapping tonemap colormanagement", "view=agx, filmic or standard"),
    ("render", "quality", "mode=pt is the best; one picture: spp=256 in the render call"),
    ("render", "antialias antialiasing aa msaa", "more samples make edges smooth: spp=128 in the render call"),
    ("render", "background backgroundcolor clearcolor", "`{st}; world color={col}` || the background is the world: world color="),
    ("render", "dof depthoffield", "it is the camera's: fstop=2.8 and focus=<metres> on its line"),
    ("render", "vignette", "`{st}; comp Edge vignette amount={num}` || `{st}; comp Edge vignette amount=0.2{on}` || comp Edge vignette amount="),
    ("render", "grain filmgrain", "`{st}; comp Film grain amount={num}` || `{st}; comp Film grain amount=0.1{on}` || comp Film grain amount="),
    ("render", "contrast", "look=contrast has more of it"),
    ("render", "saturation", "comp Colour hsv sat=, 1 is as it is"),
    ("render", "whitebalance temperature", "in kelvin: `{st}; comp Balance color_balance mode=whitepoint in_temp={kelvin}` || comp Balance color_balance mode=whitepoint in_temp=<kelvin>"),
    ("render", "ssao ambientocclusion ssr reflections", "`{st} mode=pt{on}` has them all || mode=pt has them all"),
    ("render", "camera cam", "the first camera is used; another for some frames: a shot line, frames=<a>..<b> cam=<name>"),
    ("render", "shadows raytracing pathtracing globalillumination gi ao", "`{st} mode=pt{on}` has them all || mode=pt has them all"),
    ("timeline", "duration length seconds end start framestart frameend", "frames=<first>..<last>; 4 s of 24 fps are frames=1..96"),
    ("mesh", "position location pos", "the place belongs to the thing: `{st}; obj {n}1 mesh={n} pos={xyz}` || the place belongs to the thing: pos= on its obj line"),
    ("mesh", "rotation rot", "the turn belongs to the thing: `{st}; obj {n}1 mesh={n} rot={turn}` || the turn belongs to the thing: rot= on its obj line, in degrees"),
    ("mesh", "parent", "a parent belongs to the thing: `{st}; obj {n}1 mesh={n} parent={v}`"),
    ("body", "type bodytype dynamic kinematic", "the word after the name says it: active falls, passive stands"),
    ("body", "lineardamping angulardamping", "both in one, along and around: damping=0.04,0.1"),
    ("key", "pos+ rot+ scale+", "a key says where it is then, not by how much: the same without +, with what it comes to"),
    ("key", "easing ease", "`{st} interp={ease}` || interp=linear, cubic (soft at both ends) or step"),
    ("strip", "start end duration startframe endframe", "frames=<first>..<last>"),
    ("strip", "background backgroundcolor", "a colour under it: `{st}; strip {n}Under color={col} frames={frames} ch=1` || a colour under it is a strip of its own with color= and a lower ch="),
    ("strip", "layer", "a higher ch= covers a lower one: `{st} ch={num}`"),
    ("", "ambientlight hemispherelight skylight", "light from all sides is the world: world color= and strength="),
    ("", "apply assign", "a material goes on by its name: mat=<name> on the line of the thing"),
    ("", "grade colorgrade colorgrading colorcorrection post postprocess", "render look=contrast|cinematic|realistic; or comp Colour hsv sat=, 1 is as it is"),
    ("", "gravity", "z is up in Kiln: physics gravity=0,0,-9.81"),
    ("", "tonemapping", "render view=agx, filmic or standard"),
    ("", "renderer postprocessing", "render mode=pt is the best picture"),
    ("", "perspectivecamera", "a camera is cam {n} pos= aim= lens=; its fov= is across the wider side, three.js measures up"),
];

/// Two words that are one in Kiln: `(statement, the first, the second, key, between them, what to ask)`; nothing to ask: the
/// same thing in the same unit.
const PAIRS: &[(&str, &str, &str, &str, &str, &str)] = &[
    ("render", "width", "height", "res", "x", ""),
    ("light", "width", "height", "size", ",", ""),
    ("cam", "near nearclip nearclipplane clipstart", "far farclip farclipplane clipend", "clip", "..", ""),
    ("timeline", "framestart startframe", "frameend endframe", "frames", "..", ""),
    ("strip", "startframe", "endframe", "frames", "..", ""),
    ("timeline", "start", "end", "frames", "..", "in frames: "),
    ("strip", "start", "end", "frames", "..", "in frames: "),
];

/// Words at the start of a line that can mean only one thing.
pub const STARTS: &[(&str, &str)] = &[
    ("delete remove del destroy", "rm"),
    ("geometry", "mesh"),
    ("rigidbody", "body"),
    ("keyframe", "key"),
    ("constraint", "con"),
];

/// `pointlight Key ..`: the kind of the lamp is a word of its own in Kiln.
pub const LAMPS: &[(&str, &str)] = &[
    ("pointlight omnilight", "point"),
    ("spotlight", "spot"),
    ("directionallight sunlight", "sun"),
    ("arealight rectarealight rectlight", "area"),
];

/// Values: `(statement, key, words, kiln)`.
pub const VALUES: &[(&str, &str, &str, &str)] = &[
    ("light", "shape", "rect", "rectangle"),
    ("light", "shape", "round circle disc", "disk"),
    ("mat", "alpha", "clip cutout masked", "mask"),
    ("mat", "alpha", "transparent translucent alphablend hashed dithered", "blend"),
    ("render", "mode", "pathtracing pathtraced pathtracer path raytraced raytracing", "pt"),
    ("render", "mode", "realtime rasterized", "fast"),
    ("key", "interp", "bezier", "cubic"),
    ("key", "interp", "constant hold stepped", "step"),
];

/// The keys most lines need, for statements that have many.
pub const SHORT: &[(&str, &str)] = &[
    ("mat", "base metal rough transmission ior clearcoat emit emit_strength alpha bevel toon subsurface translucency volume base_tex normal_tex mr_tex"),
    ("obj", "mesh mat pos rot scale parent hide shadow camera outline subsurf disp tags"),
    ("light", "power strength color temp size radius angle cone blend shape pos rot aim only shadow"),
    ("cam", "pos rot aim lens fstop focus focus_obj shot of angle ortho pano shift clip"),
];

/// Keys that hold a colour.
const COLOURS: &[&str] = &["base", "color", "emit", "fog_color", "fill", "fill2", "bg", "specular_color", "sheen_color", "clearcoat_color", "volume_color", "translucency_color"];

pub(crate) fn norm(w: &str) -> String {
    text::unquote(w).chars().filter(|c| !matches!(c, '_' | '-')).flat_map(char::to_lowercase).collect()
}

fn is(words: &str, w: &str) -> bool {
    words.split(' ').any(|x| x == w)
}

/// A colour as people write it in CSS and three.js, as `#rrggbb`.
///
/// ```
/// use kiln_mcp::words::colour;
/// assert_eq!(colour("tomato").as_deref(), Some("#ff6347"));
/// assert_eq!(colour("\"#f80\"").as_deref(), Some("#ff8800"));
/// assert_eq!(colour("rgb(255,128,0)").as_deref(), Some("#ff8000"));
/// assert_eq!(colour("0xff8800").as_deref(), Some("#ff8800"));
/// // with an alpha: which end it stands at, and what it is to do, is not certain
/// assert_eq!((colour("0x80ff8800"), colour("rgba(255,128,0,0.5)")), (None, None));
/// assert_eq!(colour("0.5,0.2,0.1"), None);
/// ```
pub fn colour(v: &str) -> Option<String> {
    let w = text::unquote(v).trim().to_lowercase();
    let hex = |h: &str| h.chars().all(|c| c.is_ascii_hexdigit()).then(|| h.to_string());
    let x = w.strip_prefix("0x").filter(|h| h.len() == 6);
    if let Some(h) = w.strip_prefix('#').or(x).and_then(hex) {
        return match h.len() {
            3 => Some(h.chars().fold("#".into(), |s, c| format!("{s}{c}{c}"))),
            6 | 8 => Some(format!("#{h}")),
            _ => None,
        };
    }
    if let Some(l) = w.strip_prefix("rgb(").and_then(|l| l.strip_suffix(')')) {
        let n: Vec<Option<u8>> = l.split(',').map(|x| x.trim().parse().ok()).collect();
        return match n[..] {
            [Some(r), Some(g), Some(b)] => Some(format!("#{r:02x}{g:02x}{b:02x}")),
            _ => None,
        };
    }
    let i = CSS.binary_search_by_key(&w.as_str(), |c| c.0).ok()?;
    Some(format!("#{:06x}", CSS[i].1))
}

fn on(v: &str) -> Option<bool> {
    match norm(v).as_str() {
        "true" | "on" | "yes" | "1" | "visible" | "show" => Some(true),
        "false" | "off" | "no" | "0" | "hidden" | "none" | "hide" => Some(false),
        _ => None,
    }
}

/// The scene as text and the lines of this edit: what a word means can hang on them (`shadow_soft_size=` of a sun is
/// nothing, `opacity=` needs the colour).
#[derive(Clone, Debug, Default)]
pub struct Things {
    scene: String,
    sent: Vec<String>,
}

impl Things {
    pub fn new(scene: String) -> Things {
        Things { scene, sent: vec![] }
    }

    /// With lines that were sent and are not in the scene.
    pub fn with(&self, st: &[Stmt]) -> Things {
        Things { scene: self.scene.clone(), sent: st.iter().map(|s| s.1.clone()).collect() }
    }

    /// The lines about a thing, the newest first.
    fn lines<'a>(&'a self, kw: &'a str, name: &'a str) -> impl Iterator<Item = Vec<text::Tok>> + 'a {
        let all = self.sent.iter().rev().map(String::as_str).chain(self.scene.lines());
        let of = move |l: &&str| l.trim_start().get(..kw.len()).is_some_and(|w| w.eq_ignore_ascii_case(kw)) && l.contains(name);
        all.filter(of).map(text::tokens).filter(move |t| t.len() > 1 && text::keyword(&t[0].text) == kw && text::unquote(&t[1].text) == name)
    }

    fn key(&self, kw: &str, name: &str, k: &str) -> Option<String> {
        let of = |t: Vec<text::Tok>| t.iter().filter_map(|t| text::kv(&t.text)).find(|x| x.0 == k).map(|x| x.1.to_string());
        self.lines(kw, name).find_map(of)
    }

    /// All lines, the newest first.
    pub(crate) fn all(&self) -> impl Iterator<Item = &str> {
        self.sent.iter().rev().map(String::as_str).chain(self.scene.lines())
    }

    /// `sun` of `light Key sun`, `cube` of `mesh A cube`.
    pub(crate) fn kind(&self, kw: &str, name: &str) -> Option<String> {
        self.lines(kw, name).find_map(|t| t.get(2).filter(|t| text::kv(&t.text).is_none()).map(|t| t.text.to_lowercase()))
    }

    /// Is there a line about this thing?
    pub(crate) fn has(&self, kw: &str, name: &str) -> bool {
        self.lines(kw, name).next().is_some()
    }

    /// Is this thing in the scene itself? `sp`: `mesh`, `mat`, or nothing for what stands in it.
    pub(crate) fn stands(&self, sp: &str, name: &str) -> bool {
        let of = |k: &str| if sp.is_empty() { matches!(k, "obj" | "light" | "cam") } else { k == sp };
        self.scene.lines().filter(|l| l.contains(name)).map(text::tokens).any(|t| t.len() > 1 && of(&t[0].text) && text::unquote(&t[1].text) == name)
    }

    /// Has the scene itself a line that begins with this word?
    pub(crate) fn line(&self, kw: &str) -> bool {
        self.scene.lines().any(|l| l.split_whitespace().next() == Some(kw))
    }

    /// The names of the things of a kind.
    pub(crate) fn names(&self, kw: &str) -> Vec<String> {
        let name = |l: &str| text::tokens(l).get(..2).filter(|t| text::keyword(&t[0].text) == kw && text::kv(&t[1].text).is_none()).map(|t| text::unquote(&t[1].text));
        self.all().filter(|l| l.trim_start().get(..kw.len()).is_some_and(|w| w.eq_ignore_ascii_case(kw))).filter_map(name).collect()
    }

    /// The camera, when there is only one.
    fn cam(&self) -> Option<String> {
        let all = self.sent.iter().map(String::as_str).chain(self.scene.lines());
        let mut names: BTreeSet<String> = all.filter(|l| l.starts_with("cam ")).filter_map(|l| text::tokens(l).get(1).map(|t| text::unquote(&t.text))).collect();
        names.pop_first().filter(|_| names.is_empty())
    }
}

/// A word whose meaning is not certain: what is wrong, and what to put in its place, each with the words before it. Nothing
/// to put there: the words say it all, as no example stands in the place of a value.
struct Doubt {
    msg: String,
    ways: Vec<(String, String)>,
}

fn doubt(msg: impl Into<String>, ways: &[(&str, String)]) -> Doubt {
    Doubt { msg: msg.into(), ways: ways.iter().map(|w| (w.0.to_string(), w.1.clone())).collect() }
}

/// What becomes of a word: the keys in its place, or a doubt.
type Taken = Result<Vec<(String, String)>, Doubt>;

fn numbers(v: &str) -> Option<Vec<f64>> {
    v.split(',').map(|x| x.trim().parse().ok()).collect()
}

/// The statement a word stands in, as far as it is needed to understand the word.
struct Around<'a> {
    kw: &'a str,
    name: &'a str,
    /// Its keys, in Kiln's words where they are certain.
    keys: BTreeSet<String>,
    kind: Option<String>,
    things: &'a Things,
}

impl Around<'_> {
    fn has(&self, k: &str) -> bool {
        self.keys.contains(k)
    }

    /// The value the thing has before this line.
    fn was(&self, k: &str) -> Option<String> {
        self.things.key(self.kw, self.name, k)
    }
}

/// Can these be radians? The numbers people write for a full turn are a bit more than one.
fn small(n: &[f64]) -> bool {
    n.iter().all(|x| x.abs() <= std::f64::consts::TAU * 1.001) && n.iter().any(|x| *x != 0.0)
}

/// Radians as degrees, to a thousandth.
fn degrees(n: &[f64]) -> String {
    n.iter().map(|x| text::short((x.to_degrees() * 1e3).round() / 1e3)).collect::<Vec<_>>().join(",")
}

/// Kiln's word for a key of others, or the key as it is.
pub(crate) fn kiln(kw: &str, k: &str) -> String {
    let w = norm(k);
    let row = || TAKEN.iter().find(|r| r.0 == kw && is(r.1, &w)).map(|r| r.2.to_string());
    kiln_lang::edit::canon_key(kw, k).or_else(row).unwrap_or(k.into())
}

/// Does a line of an edit begin with this word, in Kiln's tongue or another?
pub(crate) fn starts(w: &str) -> bool {
    let w = norm(w);
    STARTS.iter().any(|s| is(s.0, &w)) || LAMPS.iter().any(|s| is(s.0, &w))
}

/// The value of a word that is taken.
fn over(how: How, k: &str, key: &str, v: &str, a: &Around) -> Taken {
    let word = |b: bool| String::from(if b { "true" } else { "false" });
    let one = |v: String| Ok(vec![(key.to_string(), v)]);
    let num: Option<f64> = v.parse().ok();
    match how {
        Same => one(v.into()),
        Inverse => match num.filter(|x| (0.0..=1.0).contains(x)) {
            Some(x) => one(text::short(1.0 - x)),
            None => Err(doubt(format!("{k}={v}: {k} goes from 0 to 1"), &[("rough= is 1 - it: 0 is a mirror, 1 is dull", String::new())])),
        },
        Not => match on(v) {
            Some(b) => one(word(!b)),
            None => Err(doubt(format!("{k}={v} is neither true nor false"), &[])),
        },
        Always => match on(v) {
            Some(true) => Ok(vec![]),
            _ => Err(doubt(format!("{k}={v}: everything receives shadows"), &[])),
        },
        Blur => match on(v).filter(|_| num.is_none() || k.to_lowercase().starts_with("use")) {
            Some(b) => one(if b { "0.5" } else { "0" }.into()),
            None => Err(doubt(format!("{k}={v}: a switch or a time?"), &[("shutter=0.5 is how long it is open in films, in frames, 0 is no blur", String::new())])),
        },
        Turn => match numbers(v) {
            Some(n) if small(&n) => {
                let rad: Vec<String> = v.split(',').map(|x| if x.trim().parse() == Ok(0.0) { "0".into() } else { format!("{}rad", x.trim()) }).collect();
                Err(doubt(format!("{k}={v}: radians or degrees?"), &[("radians: ", format!("{key}={}", rad.join(","))), ("degrees: ", format!("{key}={v}"))]))
            }
            _ => one(v.into()),
        },
        Double => match num {
            Some(x) if (0.0..=0.5).contains(&x) => one(text::short(2.0 * x)),
            _ => Err(doubt(format!("{k}={v} is more than Kiln has: its 0.5 is specular=1, the most there is"), &[])),
        },
        Percent => match num.filter(|x| *x > 0.0 && *x <= 4.0) {
            Some(x) => one(text::short((x * 100.0).round())),
            None => Err(doubt(format!("{k}={v}: a factor or percent?"), &[("pct= is percent: ", format!("{key}={v}"))])),
        },
        // the word is Kiln's own for degrees, too: what stands in the file already is that
        Spin => match numbers(v).filter(|n| n.len() == 3) {
            Some(n) if n.iter().all(|x| *x == 0.0) || n.iter().any(|x| x.abs() > 50.0) || a.was(key).and_then(|w| numbers(&w)).is_some_and(|w| w == n) => one(v.into()),
            Some(n) => {
                Err(doubt(format!("{k}={v}: radians or degrees a second?"), &[("radians: ", format!("{key}={}", degrees(&n))), ("degrees: ", format!("{key}={v}"))]))
            }
            None => Err(doubt(format!("{k}={v}: spin= is degrees a second round x, y and z"), &[])),
        },
        // three.js: switched off
        Cut if num == Some(0.0) => match a.was("alpha").is_some_and(|x| x == "mask") {
            true => Err(doubt(format!("{k}={v} cuts nothing"), &[("", "alpha=opaque".into())])),
            false => Ok(vec![]),
        },
        Cut if !a.has("alpha") => Ok(vec![("alpha".into(), "mask".into()), (key.into(), v.into())]),
        Cut | Limit if a.has("alpha") || a.was("alpha").is_some_and(|x| x == "mask") => one(v.into()),
        Cut | Limit => Err(doubt(format!("{k}= cuts nothing without alpha=mask"), &[("", format!("alpha=mask {key}={v}"))])),
        Picture => match colour(v).or(numbers(v).filter(|n| n.len() > 2).map(|_| v.to_string())) {
            Some(c) => Err(doubt(format!("{k}={v} is a colour, hdri= the name of a picture"), &[("", format!("color={c}"))])),
            None if !v.contains(['.', ':']) => Err(doubt(format!("{k}={v} is no picture"), &[("hdri= takes a file or polyhaven:<id>; a sky without one is world sky=true", String::new())])),
            None => one(v.into()),
        },
        Point => match a.kind.as_deref() {
            Some("sun") => Err(doubt(format!("{k}= does nothing for a sun"), &[("its softness is its width in degrees: angle=0.5 is the one in the sky, angle=2 is soft", String::new())])),
            Some("area") => Err(doubt(format!("{k}= does nothing for an area lamp"), &[("size= makes its shadows soft: ", num.map_or(String::new(), |x| format!("size={}", text::short(2.0 * x))))])),
            _ => one(v.into()),
        },
        Watt if a.kind.as_deref() == Some("sun") => match k.trim_end_matches('+').to_lowercase() == "energy" {
            true => Ok(vec![("strength".into(), v.into())]),
            false => Err(doubt(format!("{k}={v}: a sun has no watts"), &[("strength=3 is a clear day", String::new())])),
        },
        Watt => one(v.into()),
        Glow if a.has("emit") || a.was("emit").is_some() => one(v.into()),
        Glow => Err(doubt(format!("{k}= gives no light without a colour"), &[("white: ", format!("emit=1,1,1 {key}={v}"))])),
        Shine if num.is_some() => Err(doubt(format!("{k}={v}: emit= is a colour"), &[("white: ", format!("{key}=1,1,1 emit_strength={v}"))])),
        Shine => one(v.into()),
        Place => match a.has("parent") || a.was("parent").is_some_and(|p| p != "none") {
            true => Err(doubt(format!("{k}=: pos= is measured from its parent, not from the world"), &[])),
            false => one(v.into()),
        },
        Stop => match num.filter(|x| *x < 0.7) {
            Some(_) => Err(doubt(format!("{k}={v} is no f-number"), &[("small numbers blur more, from 1.4 to 16; fstop=2.8 is usual", String::new())])),
            None => one(v.into()),
        },
    }
}

/// `rot=(0, 0, 1.57)`, `base=[1,0,0]`: the brackets of other languages round numbers say nothing.
fn plain_numbers(l: &str) -> Option<String> {
    let t = text::tokens(l);
    let kw = text::keyword(&t.first()?.text);
    if text::is_code(l) || !READ.contains(&kw.as_str()) {
        return None;
    }
    let bare = |t: &str| {
        let (k, v) = text::kv(t)?;
        let v = v.strip_prefix('(').and_then(|v| v.strip_suffix(')')).or(v.strip_prefix('[').and_then(|v| v.strip_suffix(']')))?;
        numbers(v).filter(|_| !kiln_lang::edit::is_word(&kw, &kiln(&kw, k))).map(|_| format!("{k}={}", v.split(',').map(str::trim).collect::<Vec<_>>().join(",")))
    };
    let new: Vec<Option<String>> = t.iter().map(|t| bare(&t.text)).collect();
    new.iter().any(Option::is_some).then(|| new.into_iter().zip(t).map(|(n, t)| n.unwrap_or(t.text)).collect::<Vec<_>>().join(" "))
}

/// The statements with the words that are certain put into Kiln's, and what was read as what.
///
/// ```
/// use kiln_mcp::words::{read, Things};
/// let st = |l: &str| read(vec![(1, l.into())], &Things::default());
/// let (l, said) = st("mat Wall metallic=1 smoothness=0.8 color=red");
/// assert_eq!(l[0].1, "mat Wall metal=1 rough=0.2 base=#ff0000");
/// assert_eq!(said, ["metallic as metal", "smoothness=0.8 as rough=0.2", "color=red as base=#ff0000"]);
/// assert_eq!(st("obj Ball castShadow=false visible=true").0[0].1, "obj Ball shadow=false hide=false");
/// assert_eq!(st("mat Wall base=0.5,0.5,0.5 opacity=0.3").0[0].1, "mat Wall base=0.5,0.5,0.5,0.3 alpha=blend");
/// assert_eq!(st("obj Ball pos=0,0,1").1.len(), 0);
/// ```
pub fn read(st: Vec<Stmt>, things: &Things) -> (Vec<Stmt>, Vec<String>) {
    let (out, said) = read_each(st, things);
    let mut seen = BTreeSet::new();
    (out, said.into_iter().map(|s| s.1).filter(|s| seen.insert(s.clone())).collect())
}

/// [`read`]; each note with the statement it is about, counted from 0.
pub fn read_each(st: Vec<Stmt>, things: &Things) -> (Vec<Stmt>, Vec<(usize, String)>) {
    let mut said: Vec<(usize, String)> = vec![];
    let mut things = things.clone();
    things.sent.clear();
    let mut out = vec![];
    for (no, l) in st {
        let l = plain_numbers(&l).unwrap_or(l);
        // first: `coat_weight=` and others mean more there than they do as Kiln's keys
        let l = kiln_lang::edit::openpbr(&l).unwrap_or(l);
        let l = match crate::plain::read(&l, &things).filter(|_| !text::is_code(&l)) {
            Some((new, s)) => {
                said.extend(s.into_iter().map(|s| (out.len(), s)));
                new
            }
            None => l,
        };
        // a word in doubt stays as it is, the others need no second look
        let l = match parts(&l, &things) {
            Some(p) => {
                said.extend(p.said.iter().map(|s| (out.len(), s.clone())));
                p.raw()
            }
            _ => l,
        };
        things.sent.push(l.clone());
        out.push((no, l));
    }
    (out, said)
}

/// Words in `st` that Kiln would take for something else: not written, each with the lines to choose from.
///
/// ```
/// use kiln_mcp::words::{doubts, Things};
/// let e = doubts(&[(3, "obj A rotation=0,0,1.57".into())], &Things::default());
/// assert_eq!(e[0].at, Some((3, 7)));
/// assert_eq!(e[0].hint, "radians: `obj A rot=0,0,1.57rad`; degrees: `obj A rot=0,0,1.57`");
/// assert!(doubts(&[(1, "obj A rot=0,0,1.57".into())], &Things::default()).is_empty());
/// ```
pub fn doubts(st: &[Stmt], things: &Things) -> Vec<ToolError> {
    let mut things = things.clone();
    things.sent.clear();
    let mut out = vec![];
    for (no, l) in st {
        // `rm keys Lamp` with a clip that is called keys
        let clip = || text::tokens(l).iter().skip(1).any(|t| things.has("clip", &text::unquote(&t.text)));
        if let Some(h) = part_of(l, &things).filter(|_| crate::held::is_rm(l) && clip()) {
            out.push(ToolError::new("E_WORD", "rm takes whole things away, every name of its line", h).at(*no, 1));
        } else if let Some(p) = parts(l, &things) {
            out.extend(p.errors().into_iter().map(|(e, col)| e.at(*no, col)));
        }
        things.sent.push(l.clone());
    }
    out
}

/// Statements that have words of others.
const READ: &[&str] = &["mat", "obj", "light", "cam", "world", "render", "timeline", "mesh", "key", "body", "strip"];

/// A piece of a statement.
enum Part {
    /// In Kiln's words.
    Sure(String),
    /// Not certain: the words as they were sent, and where they stand.
    Open(Doubt, Vec<String>, usize),
}

/// A statement with its foreign words put into Kiln's where they are certain.
struct Parts {
    out: Vec<Part>,
    said: Vec<String>,
}

impl Parts {
    /// The line as far as it is certain.
    fn raw(&self) -> String {
        let of = |p: &Part| match p {
            Part::Sure(s) => s.clone(),
            Part::Open(_, raw, _) => raw.join(" "),
        };
        self.out.iter().map(of).collect::<Vec<_>>().join(" ")
    }

    fn open(&self) -> impl Iterator<Item = (&Doubt, usize)> {
        self.out.iter().filter_map(|p| match p {
            Part::Open(d, _, col) => Some((d, *col)),
            _ => None,
        })
    }

    /// The whole line for each way to read it, with the words that say which; empty when a word has no answer.
    fn ways(&self) -> Vec<(String, String)> {
        let has = |d: &Doubt| d.ways.iter().any(|w| !w.1.is_empty());
        if !self.open().all(|d| has(d.0)) {
            return vec![];
        }
        let n = self.open().map(|d| d.0.ways.len()).max().unwrap_or(1);
        let one = |i: usize| {
            let (mut says, mut new): (Vec<&str>, Vec<&str>) = (vec![], vec![]);
            let mut out: Vec<(bool, String)> = vec![];
            for p in &self.out {
                match p {
                    Part::Sure(s) => out.push((false, s.clone())),
                    Part::Open(d, ..) => {
                        let w = d.ways.get(i).filter(|w| !w.1.is_empty()).or(d.ways.iter().find(|w| !w.1.is_empty()));
                        let Some((say, w)) = w else { continue };
                        if !says.contains(&say.as_str()) {
                            says.push(say);
                        }
                        new.extend(w.split(' ').filter_map(|x| text::kv(x)).map(|k| k.0));
                        out.extend(w.split(' ').map(|x| (true, x.to_string())));
                    }
                }
            }
            // `base=` with a 4th number stands in the place of the one that is there
            out.retain(|(mine, x)| *mine || text::kv(x).is_none_or(|k| !new.contains(&k.0)));
            (says.concat(), out.into_iter().map(|x| x.1).collect::<Vec<_>>().join(" "))
        };
        let mut out: Vec<(String, String)> = (0..n).map(one).collect();
        out.dedup_by(|a, b| a.1 == b.1);
        out
    }

    /// The words in doubt. One has the lines to choose from; for more of them there is [`whole`].
    fn errors(&self) -> Vec<(ToolError, usize)> {
        let one = self.open().count() == 1;
        let lines = self.ways();
        let hint = |d: &Doubt| {
            let say = |w: &(String, String)| if w.1.is_empty() { w.0.clone() } else { format!("{}{}", w.0, w.1) };
            match one && !lines.is_empty() {
                true => lines.iter().map(|(say, l)| format!("{say}`{l}`")).collect::<Vec<_>>().join("; "),
                false => d.ways.iter().map(say).collect::<Vec<_>>().join("; "),
            }
        };
        self.open().map(|(d, col)| (ToolError::new("E_WORD", d.msg.clone(), hint(d)), col)).collect()
    }
}

/// The keys of a statement that is read. Made once: every line of every edit asks for them.
fn table(kw: &str) -> Option<&'static kiln_lang::edit::KeySchema> {
    static ALL: std::sync::LazyLock<Vec<kiln_lang::edit::KeySchema>> = std::sync::LazyLock::new(|| READ.iter().filter_map(|k| kiln_lang::edit::key_schema(k)).collect());
    ALL.iter().find(|s| s.kw == kw)
}

/// One statement: `None` when it has no word of others.
fn parts(l: &str, things: &Things) -> Option<Parts> {
    if text::is_code(l) {
        return None;
    }
    let t = text::tokens(l);
    let first = t.first()?;
    let (mut out, mut said): (Vec<String>, Vec<String>) = (vec![], vec![]);
    let w = norm(&first.text);
    let mut kw = text::keyword(&first.text);
    let mut from = 1;
    if let Some(s) = STARTS.iter().find(|s| is(s.0, &w)) {
        said.push(format!("{} as {}", first.text, s.1));
        kw = s.1.into();
        out.push(kw.clone());
    } else if let Some(s) = LAMPS.iter().find(|s| is(s.0, &w)).filter(|_| t.get(1).is_some_and(|n| text::kv(&n.text).is_none())) {
        let n = &t[1].text;
        said.push(format!("{} {n} as light {n} {}", first.text, s.1));
        kw = "light".into();
        out.extend([kw.clone(), n.clone(), s.1.into()]);
        from = 2;
    } else {
        out.push(first.text.clone());
    }
    if !READ.contains(&kw.as_str()) {
        return (!said.is_empty()).then(|| {
            out.extend(t[from..].iter().map(|t| t.text.clone()));
            Parts { out: out.into_iter().map(Part::Sure).collect(), said }
        });
    }
    let sc = table(&kw);
    let known = |k: &str| sc.is_some_and(|s| s.ty(k).is_some());
    let own = |w: &str| sc.and_then(|s| s.keys.iter().find(|x| norm(&x.0) == w)).map(|x| x.0.clone());
    let row = |w: &str| TAKEN.iter().find(|r| r.0 == kw && is(r.1, w));
    let name = t.get(1).filter(|n| text::kv(&n.text).is_none()).map(|n| text::unquote(&n.text)).unwrap_or_default();
    let kind = if from == 2 { out.get(2).cloned() } else { t.get(2).filter(|t| text::kv(&t.text).is_none()).map(|t| t.text.to_lowercase()) };
    let kind = || kind.clone().or_else(|| things.kind(&kw, &name));
    let around = std::cell::OnceCell::new();
    let around = || {
        around.get_or_init(|| {
            let key = |k: &str| own(&norm(k)).or(row(&norm(k)).map(|r| r.2.to_string())).unwrap_or(k.into());
            let keys = t.iter().filter_map(|t| text::kv(&t.text)).map(|x| key(x.0.trim_end_matches('+'))).collect();
            Around { kw: &kw, name: &name, keys, kind: kind(), things }
        })
    };
    // `near=0.1 far=50`: both words are one in Kiln, said at the place of the first
    let (mut at, mut skip) = (usize::MAX, usize::MAX);
    let mut pair = None;
    for r in PAIRS.iter().filter(|r| r.0 == kw) {
        let find = |words: &str| t.iter().position(|t| text::kv(&t.text).is_some_and(|k| is(words, &norm(k.0)) && k.1.parse::<f64>().is_ok()));
        let (Some(a), Some(b)) = (find(r.1), find(r.2)) else { continue };
        let val = |i: usize| text::kv(&t[i].text).map_or("", |k| k.1);
        let whole = matches!(r.3, "size" | "clip") || [a, b].iter().all(|i| val(*i).parse::<u32>().is_ok());
        let free = !t.iter().filter_map(|t| text::kv(&t.text)).any(|k| k.0 == r.3);
        if whole && free && !(kw == "light" && kind().is_some_and(|k| k != "area")) {
            (at, skip) = (a.min(b), a.max(b));
            pair = Some((r, format!("{}={}{}{}", r.3, val(a), r.4, val(b)), vec![t[a].text.clone(), t[b].text.clone()]));
            break;
        }
    }
    let mut out: Vec<Part> = out.into_iter().map(Part::Sure).collect();
    let raw = |t: &text::Tok| vec![t.text.clone()];
    let mut solid: Option<(String, String, &text::Tok)> = None;
    for (i, tok) in t.iter().enumerate().skip(from) {
        if i == skip {
            continue;
        }
        if let Some((r, new, both)) = pair.as_ref().filter(|_| i == at) {
            match r.5.is_empty() {
                true => {
                    said.push(format!("{} as {new}", both.join(" ")));
                    out.push(Part::Sure(new.clone()));
                }
                false => out.push(Part::Open(doubt(format!("{}: frames or seconds?", both.join(" ")), &[(r.5, new.clone())]), both.clone(), tok.col)),
            }
            continue;
        }
        let Some((k, v)) = text::kv(&tok.text) else {
            out.push(Part::Sure(tok.text.clone()));
            continue;
        };
        let w = norm(k.trim_end_matches(['+', '-', '*', '/']));
        // `pos-=`, `scale*=`: only += is a word of Kiln
        if let Some(bare) = k.strip_suffix(['-', '*', '/']) {
            // a key says nothing of the size the thing has then, and one made by `add` may have another
            let one = || bare == "scale" && things.stands("", &name);
            let was = if kw == "key" { None } else { around().was(bare).or_else(|| one().then(|| "1".into())) };
            let r = change(k, bare, v, was.as_deref());
            match r {
                Ok(new) => {
                    said.push(format!("{k}={v} as {new}"));
                    out.push(Part::Sure(new));
                }
                Err(d) => out.push(Part::Open(d, raw(tok), tok.col)),
            }
            continue;
        }
        let (k, plus) = k.strip_suffix('+').map_or((k, ""), |k| (k, "+"));
        let r = row(&w);
        // a word of the parser that is not the same thing everywhere
        let sure = known(k) && !r.is_some_and(|r| r.3 != Same && r.2 != k);
        let number = v.parse::<f64>().is_ok();
        if kw == "light" && w == "angle" && kind().is_some_and(|k| k == "spot") {
            let n: Option<f64> = v.parse().ok();
            let ways = n.map(|x| match x < 1.6 {
                true => ("half the angle in radians, as in three.js: ", format!("cone={}", text::short((2.0 * x.to_degrees()).round()))),
                false => ("the whole angle in degrees: ", format!("cone={}", text::short(x))),
            });
            out.push(Part::Open(doubt(format!("{k}={v}: a spot has cone="), ways.as_slice()), raw(tok), tok.col));
            continue;
        }
        if kw == "mat" && (w == "opacity" || w == "alpha" && number) {
            solid = Some((k.into(), v.into(), tok));
            continue;
        }
        let round = || kw == "mesh" && kind().is_some_and(|k| k == "cylinder" || k == "cone");
        let mut put = vec![(k.to_string(), v.to_string())];
        if !sure || kw == "mesh" && matches!(k, "seg" | "sides") {
            let to = match () {
                _ if is("seg segments sides vertices radialsegments", &w) && round() => Some(("verts".to_string(), Same)),
                _ if is("height h length", &w) && round() => Some(("depth".to_string(), Same)),
                // `Rough`, `focusObj`
                _ if !sure => own(&w).map(|k| (k, Same)).or(r.map(|r| (r.2.to_string(), r.3))),
                _ => None,
            };
            // twice the same key: the parser says so
            let twice = |key: &str| t.iter().filter_map(|t| text::kv(&t.text)).any(|x| x.0 == key);
            if let Some((key, how)) = to.filter(|x| x.0 != k && !twice(&x.0)) {
                match over(how, &format!("{k}{plus}"), &key, v, around()) {
                    Ok(p) => put = p,
                    Err(mut d) => {
                        // `rotation+=` stays an adding, and that one has no word for radians
                        for w in d.ways.iter_mut().filter(|w| !plus.is_empty() && w.1.starts_with(&format!("{key}="))) {
                            w.1 = match numbers(v).filter(|_| w.1.ends_with("rad") || w.1.contains("rad,")) {
                                Some(n) => format!("{key}+={}", degrees(&n)),
                                None => w.1.replacen('=', "+=", 1),
                            };
                        }
                        out.push(Part::Open(d, raw(tok), tok.col));
                        continue;
                    }
                }
                if put.is_empty() {
                    said.push(if how == Cut { format!("{k}={v} cuts nothing: left out") } else { format!("{k} is always so") });
                    continue;
                }
            }
        }
        let mut open = None;
        for (key, val) in &mut put {
            let n = norm(val);
            if let Some(x) = VALUES.iter().find(|x| x.0 == kw && x.1 == *key && is(x.2, &n)) {
                *val = x.3.into();
            }
            if kw == "mat" && key == "alpha" {
                *val = val.to_lowercase();
            }
            if COLOURS.contains(&key.as_str()) {
                match tint(k, key, val) {
                    Ok(Some(c)) => *val = c,
                    Ok(None) => {}
                    Err(d) => open = Some(d),
                }
            }
        }
        if let Some(d) = open {
            out.push(Part::Open(d, raw(tok), tok.col));
            continue;
        }
        let new: Vec<String> = put.iter().map(|(key, val)| format!("{key}{plus}={val}")).collect();
        if put.len() > 1 || put[0].1 != *v {
            said.push(format!("{k}{plus}={v} as {}", new.join(" ")));
        } else if put[0].0 != k {
            let unit = match put[0].0.as_str() {
                "rot" => " (degrees)",
                "fade_in" | "fade_out" => " (frames)",
                _ => "",
            };
            said.push(format!("{k} as {}{unit}", put[0].0));
        }
        out.extend(new.into_iter().map(Part::Sure));
    }
    if let Some((k, a, tok)) = solid {
        let sure: Vec<String> = out.iter().filter_map(|p| if let Part::Sure(s) = p { Some(s.clone()) } else { None }).collect();
        let is = |p: &Part, k: &str| matches!(p, Part::Sure(s) if s.starts_with(k));
        // the colour itself is in doubt
        let colour = out.iter().any(|p| matches!(p, Part::Open(d, ..) if d.ways.iter().any(|w| w.1.starts_with("base="))));
        match see_through(&k, &a, &sure, around()) {
            _ if colour => out.push(Part::Open(doubt(format!("{k}={a}: it is the 4th number of base=, with alpha=blend"), &[]), raw(tok), tok.col)),
            Ok(None) => said.push(format!("{k}={a} is so already")),
            Ok(Some(base)) => {
                out.retain(|x| !is(x, "base="));
                said.push(format!("{k}={a} as base={base} alpha=blend"));
                out.push(Part::Sure(format!("base={base}")));
                if !out.iter().any(|x| is(x, "alpha=")) {
                    out.push(Part::Sure("alpha=blend".into()));
                }
            }
            Err(d) => out.push(Part::Open(d, raw(tok), tok.col)),
        }
    }
    let open = out.iter().any(|p| matches!(p, Part::Open(..)));
    (open || !said.is_empty()).then_some(Parts { out, said })
}

/// `pos-=0,0,1` is `pos+=0,0,-1`; `scale*=2` is said with the size it comes to.
fn change(k: &str, bare: &str, v: &str, was: Option<&str>) -> Result<String, Doubt> {
    let n = numbers(v);
    if let (true, Some(n)) = (k.ends_with('-'), &n) {
        let neg: Vec<String> = n.iter().map(|x| text::short(-x)).collect();
        return Ok(format!("{bare}+={}", neg.join(",")));
    }
    let ways = match (n.as_deref(), was.and_then(numbers)) {
        (Some([by]), Some(old)) if *by != 0.0 => {
            let by = if k.ends_with('/') { 1.0 / by } else { *by };
            let new: Vec<String> = old.iter().map(|x| text::short(x * by)).collect();
            vec![(format!("{bare}= with what it comes to: "), format!("{bare}={}", new.join(",")))]
        }
        _ => vec![],
    };
    Err(Doubt { msg: format!("{k}=: only += changes by an amount"), ways })
}

/// A colour as Kiln writes it; `None`: it is right as it stands.
fn tint(word: &str, key: &str, v: &str) -> Result<Option<String>, Doubt> {
    let metal = kiln_ir::METALS.iter().any(|m| m.0 == v.to_lowercase());
    if word == key && metal {
        return Ok(None);
    }
    if metal && key == "base" {
        let c = colour(v).unwrap_or("#b87333".into());
        return Err(doubt(format!("{word}={v}: the metal or the colour?"), &[("the metal: ", format!("base={}", v.to_lowercase())), ("the colour: ", format!("base={c}"))]));
    }
    let long = v.starts_with('#') && v.len() > 4;
    if let (false, Some(c)) = (long, colour(v)) {
        return Ok(Some(c));
    }
    // 0 to 255, behind a word of others
    let bytes = |n: &[f64]| n.iter().all(|x| x.fract() == 0.0 && *x <= 255.0) && n.iter().any(|x| *x >= 32.0);
    let Some(n) = numbers(v).filter(|n| n.len() == 3 && n.iter().any(|x| *x > 1.0) && (word != key || key != "emit" && bytes(n))) else {
        return Ok(None);
    };
    let hex = n.iter().all(|x| x.fract() == 0.0 && (0.0..=255.0).contains(x)).then(|| format!("#{:02x}{:02x}{:02x}", n[0] as u8, n[1] as u8, n[2] as u8));
    let glow = key == "emit";
    match hex {
        // a light of 40 is nothing special
        Some(h) if glow && bytes(&n) => Err(doubt(format!("{word}={v}: 0 to 255, or how bright?"), &[("0 to 255: ", format!("{key}={h}")), ("a light so bright: ", format!("{key}={v}"))])),
        Some(h) if word != key && n.iter().any(|x| *x >= 32.0) => Ok(Some(h)),
        _ if glow => Ok(None),
        h => Err(doubt(format!("{word}={v}: a colour goes from 0 to 1"), &h.map_or(vec![], |h| vec![("as 0 to 255: ", format!("{key}={h}"))]))),
    }
}

/// `opacity=0.3` as the fourth number of the colour; `Ok(None)`: it changes nothing.
fn see_through(k: &str, a: &str, out: &[String], at: &Around) -> Result<Option<String>, Doubt> {
    let now = |key: &str| out.iter().filter_map(|x| text::kv(x)).find(|x| x.0 == key).map(|x| x.1.to_string());
    let any = |key: &str| now(key).or_else(|| at.was(key));
    // a 4th number that says "solid" is none
    let plain = |b: &str| match b.strip_prefix('#') {
        Some(h) => h.len() == 6 || h.len() == 8 && h.to_lowercase().ends_with("ff"),
        None => numbers(b).is_some_and(|n| n.len() == 3 || n.len() == 4 && n[3] == 1.0),
    };
    let Some(x) = a.parse::<f32>().ok().filter(|x| (0.0..=1.0).contains(x)) else {
        return Err(doubt(format!("{k}={a}: from 0 to 1"), &[]));
    };
    let solid = any("base").is_none_or(|b| plain(&b) || kiln_ir::METALS.iter().any(|m| m.0 == b)) && any("alpha").is_none_or(|a| a == "opaque" || a == "mask");
    if x == 1.0 && solid {
        return Ok(None);
    }
    if any("transmission").is_some_and(|t| t != "0") || any("alpha").is_some_and(|a| a == "mask") || any("base_tex").is_some() {
        return Err(doubt(format!("{k}={a}: glass, a cut-out or a picture with its own alpha is not faded by one number"), &[]));
    }
    match (now("base"), at.was("base")) {
        (Some(b), _) if plain(&b) => Ok(with_alpha(&b, a)),
        (None, Some(b)) if plain(&b) => {
            let w = with_alpha(&b, a).map(|b| vec![("the colour it has, with a 4th number: ", format!("base={b} alpha=blend"))]);
            Err(doubt(format!("{k}={a}: it is the 4th number of base="), &w.unwrap_or_default()))
        }
        _ => Err(doubt(format!("{k}={a}: it is the 4th number of base=, with alpha=blend; say the colour as numbers, too"), &[])),
    }
}

/// A colour with `a` as its fourth number.
fn with_alpha(base: &str, a: &str) -> Option<String> {
    if let Some(h) = base.strip_prefix('#').filter(|h| h.len() >= 6) {
        let a = (a.parse::<f32>().ok()?.clamp(0.0, 1.0) * 255.0).round() as u8;
        return Some(format!("#{}{a:02x}", &h[..6]));
    }
    let n: Vec<&str> = base.split(',').collect();
    (n.len() >= 3).then(|| format!("{},{a}", n[..3].join(",")))
}

/// Is `word` what somebody who typed `got` meant: a slip of a letter or two, or a part of it?
///
/// ```
/// assert!(kiln_mcp::words::close("ruogh", "rough") && kiln_mcp::words::close("focus_ob", "focus_obj"));
/// assert!(!kiln_mcp::words::close("start", "sat") && !kiln_mcp::words::close("foo", "loc"));
/// // what stands before or behind the whole word means something, but for a letter typed twice and an s
/// assert!(kiln_mcp::words::close("matt", "mat") && kiln_mcp::words::close("lights", "light"));
/// assert!(["scale_z", "scalex", "no_scale", "scale+"].iter().all(|k| !kiln_mcp::words::close(k, "scale")));
/// ```
pub fn close(got: &str, word: &str) -> bool {
    let (g, w) = (norm(got), norm(word));
    let (before, behind) = (g.strip_suffix(&w).unwrap_or(""), g.strip_prefix(&w).unwrap_or(""));
    if !before.is_empty() || !behind.is_empty() {
        return behind == "s" || w.starts_with(before) && before.len() == 1 || w.ends_with(behind) && behind.len() == 1;
    }
    let sorted = |s: &str| {
        let mut c: Vec<char> = s.chars().collect();
        c.sort();
        c
    };
    crate::project::lev(&g, &w) * 4 <= g.len().max(w.len()) || sorted(&g) == sorted(&w)
}

/// Do two names differ only in a number or in a side: things of one kind, no slip of the hand?
///
/// ```
/// use kiln_mcp::words::apart;
/// assert!(apart("Leg2", "Leg1") && apart("Arm_L", "Arm_R") && apart("Wheel_FL", "Wheel_FR") && apart("Arm.L", "Arm.R"));
/// assert!(apart("Panel_bot", "Panel_top") && apart("HandLeft", "HandRight") && apart("Skin_B", "Skin_A"));
/// assert!(!apart("TabelTop", "TableTop") && !apart("Coper", "Copper") && !apart("Arm_Lef", "Arm_Left") && !apart("Red", "Red"));
/// ```
pub fn apart(a: &str, b: &str) -> bool {
    const SIDES: &str = " fl fr bl br rl rr lf rf lb rb left right top bot bottom front back rear upper lower inner outer ";
    let parts = |n: &str| {
        let (mut v, mut low) = (vec![String::new()], false);
        for c in n.chars().filter(|c| !c.is_ascii_digit()) {
            if !c.is_alphanumeric() || low && c.is_uppercase() {
                v.push(String::new());
            }
            low = c.is_lowercase();
            v.last_mut().unwrap().extend(c.to_lowercase().filter(|c| c.is_alphanumeric()));
        }
        v
    };
    let side = |w: &str| w.chars().count() == 1 || SIDES.contains(&format!(" {w} "));
    let (x, y) = (parts(a), parts(b));
    a != b && x.len() == y.len() && x.iter().zip(&y).all(|(x, y)| x == y || side(x) && side(y))
}

/// What stands in a hole of [`TOLD`], when the value `v` fits.
fn hole(name: &str, v: &str) -> Option<String> {
    let n = numbers(v);
    let ints = |sep: &str| v.split_once(sep).filter(|(a, b)| a.trim().parse::<u32>().is_ok() && b.trim().parse::<u32>().is_ok()).map(|(a, b)| (a.trim().to_string(), b.trim().to_string()));
    let own = || Some(v.to_string());
    match name {
        "v" if !v.is_empty() => own(),
        "num" if v.parse::<f64>().is_ok() => own(),
        "part" if v.parse().is_ok_and(|x: f64| (0.0..=1.0).contains(&x)) => own(),
        // `40,20,0`: 0 to 255, or how bright: not certain
        "glow" if n.as_ref().is_some_and(|n| n.iter().any(|x| *x > 1.0)) => None,
        "glow" => hole("col", v),
        "kelvin" if v.parse().is_ok_and(|x: f64| x >= 1000.0) => own(),
        "xyz" if n.as_ref().is_some_and(|n| n.len() == 3) => own(),
        // where up is y it would pull aside
        "down" if n.as_ref().is_some_and(|n| n.len() == 3 && n[2] != 0.0) => own(),
        "turn" if n.as_ref().is_some_and(|n| n.len() == 3 && !small(n)) => own(),
        "two" => match n?[..] {
            [_] => Some(format!("{v},{v}")),
            [_, _] => own(),
            _ => None,
        },
        "col" => match (colour(v), tint("", "base", v)) {
            (Some(c), _) => Some(c),
            (_, Ok(None)) if numbers(v).is_some_and(|n| n.len() == 3) => own(),
            (_, Ok(c)) => c,
            _ => None,
        },
        "name" if n.is_none() && on(v).is_none() && !v.contains(',') => own(),
        "on" if on(v) == Some(true) => Some(String::new()),
        "shape" => primitive(v).map(String::from),
        "res" => ints("x").or(ints(",")).map(|(a, b)| format!("{a}x{b}")),
        "range" => ints("..").map(|(a, b)| format!("{a}..{b}")),
        "ease" => {
            let w = norm(v);
            let has = |l: &[&str]| l.iter().any(|x| w.contains(x));
            match () {
                _ if has(&["bounce", "elastic", "back", "spring"]) => None,
                _ if has(&["linear", "none"]) => Some("linear".into()),
                _ if has(&["step", "constant", "hold"]) => Some("step".into()),
                _ if has(&["ease", "in", "out", "smooth", "cubic", "sine", "bezier"]) => Some("cubic".into()),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The shape a word means: `box`, `SphereGeometry`.
fn primitive(w: &str) -> Option<&'static str> {
    let w = norm(w);
    let w = w.trim_end_matches("geometry").trim_end_matches("buffer");
    let w = if w == "box" { "cube" } else { w };
    ["cube", "plane", "sphere", "ico", "cylinder", "cone", "torus", "star", "poly", "rrect"].into_iter().find(|p| *p == w)
}

/// The key of a shape that a word means: `radius` of a sphere is r=.
fn side(shape: &str, w: &str) -> Option<&'static str> {
    let k = match norm(w).as_str() {
        "r" | "radius" if shape == "cone" => "r1",
        "r" | "radius" => "r",
        "height" | "depth" | "length" => "depth",
        "size" => "size",
        "seg" | "segments" => "seg",
        "rings" => "rings",
        "verts" => "verts",
        "minor" => "minor",
        _ => return None,
    };
    kiln_lang::code::prim_keys(shape).contains(&k).then_some(k)
}

/// The statement a thing is about, as its tokens; what the holes of an answer need besides the value.
struct Line<'a> {
    t: Vec<String>,
    kw: String,
    name: Option<String>,
    things: &'a Things,
}

impl Line<'_> {
    fn new<'a>(st: &str, things: &'a Things) -> Line<'a> {
        let t: Vec<String> = text::tokens(st).into_iter().map(|t| t.text).collect();
        let name = t.get(1).filter(|t| text::kv(t).is_none()).map(|t| text::unquote(t));
        Line { kw: text::keyword(t.first().map_or("", |t| t)), t, name, things }
    }

    /// A key of the thing, here or before.
    fn of(&self, k: &str) -> Option<String> {
        let here = self.t.iter().filter_map(|t| text::kv(t)).find(|x| x.0 == k).map(|x| x.1.to_string());
        here.or_else(|| self.things.key(&self.kw, self.name.as_deref()?, k)).filter(|v| v != "none" && !v.contains(','))
    }

    /// One way of [`TOLD`] with its holes filled, but for `{st}`.
    fn fill(&self, way: &str, v: &str) -> Option<String> {
        let n = self.name.clone().unwrap_or("Thing".into());
        let (mut out, mut rest) = (String::new(), way);
        while let Some((a, b)) = rest.split_once('{') {
            out += a;
            let Some((h, after)) = b.split_once('}').filter(|h| h.0.chars().all(|c| c.is_ascii_lowercase()) && !h.0.is_empty()) else {
                out.push('{');
                rest = b;
                continue;
            };
            rest = after;
            match h {
                "st" => out += "{st}",
                // `{n}Mat`: one name, in quotes when it needs them
                "n" => {
                    let end = after.find(|c: char| !c.is_alphanumeric()).unwrap_or(after.len());
                    out += &text::quote(&format!("{n}{}", &after[..end]));
                    rest = &after[end..];
                }
                "mat" | "mesh" | "frames" => out += &self.of(h)?,
                "cam" => out += &self.things.cam()?,
                // a body that is there stays what it is
                "active" => out += if self.things.has("body", &n) { "" } else { " active" },
                _ => out += &hole(h, v)?,
            }
        }
        Some(out + rest)
    }

    /// The statement without some words, and with `more` behind it; a key that is in both is that of `more`. `None`: it
    /// would say nothing.
    fn with(&self, off: &dyn Fn(&str) -> bool, more: &str) -> Option<String> {
        let more: Vec<String> = text::tokens(more).into_iter().map(|t| t.text).collect();
        let new = |k: &str| more.iter().filter_map(|t| text::kv(t)).any(|m| m.0.trim_end_matches('+') == k.trim_end_matches('+'));
        let mut out: Vec<String> = self.t.iter().filter(|t| !off(t) && text::kv(t).is_none_or(|k| !new(k.0))).cloned().collect();
        out.extend(more);
        let there = || self.things.scene.lines().any(|l| l.contains(self.name.as_deref().unwrap_or("")) && text::tokens(l).get(..2).is_some_and(|t| text::keyword(&t[0].text) == self.kw && Some(text::unquote(&t[1].text)) == self.name));
        let bare = out.len() == 1 || out.len() == 2 && self.name.is_some() && there();
        (!bare).then(|| out.join(" "))
    }

    /// The lines of an answer with the statement in them.
    fn write(&self, says: &str, off: &dyn Fn(&str) -> bool) -> String {
        let line = |l: &str| {
            let of = |p: &str| match p.split_once("{st}") {
                Some((a, more)) => self.with(off, more.trim()).map(|s| format!("{a}{s}")),
                None => Some(p.to_string()),
            };
            l.split("; ").filter_map(of).collect::<Vec<_>>().join("; ")
        };
        says.split('`').enumerate().map(|(i, p)| if i % 2 == 1 { format!("`{}`", line(p)) } else { p.to_string() }).collect()
    }

    /// The answer to a word of others in this statement.
    fn told(&self, w: &str, v: &str) -> Option<String> {
        let row = TOLD.iter().find(|r| r.0 == self.kw && is(r.1, w))?;
        row.2.split(" || ").find_map(|way| self.fill(way, v))
    }

    /// `sphere Ball r=0.5 pos=0,0,1`, `obj Ball mesh=sphere`, `obj Ball sphere`: the shape and the thing, each with its keys.
    fn shaped(&self) -> Option<String> {
        let n = self.name.as_deref()?;
        let bare = self.t.iter().skip(2).find(|t| text::kv(t).is_none()).and_then(|t| primitive(t));
        let key = self.t.iter().filter_map(|t| text::kv(t)).find(|k| k.0 == "mesh" || self.kw == "obj" && is("shape type primitive kind", &norm(k.0)));
        let shape = primitive(&self.t[0]).or(key.and_then(|k| primitive(k.1))).or(bare)?;
        let mut mesh = format!("{n}Mesh");
        while self.things.has("mesh", &mesh) {
            mesh += "2";
        }
        let mesh = text::quote(&mesh);
        let (mut a, mut b) = (vec![format!("mesh {mesh} {shape}")], vec![format!("obj {} mesh={mesh}", text::quote(n))]);
        for t in &self.t[2..] {
            match text::kv(t) {
                Some((k, v)) if side(shape, k).is_some() => a.push(format!("{}={v}", side(shape, k)?)),
                Some((k, _)) if k == "mesh" || key.is_some_and(|x| x.0 == k) => {}
                None if primitive(t) == Some(shape) => {}
                _ => b.push(t.clone()),
            }
        }
        Some(format!("{}; {}", a.join(" "), b.join(" ")))
    }
}

/// All that a statement asks for, when several of its words are not Kiln's: one line for each way to read them, with the
/// words that say which. Empty: something in it has no answer that is certain.
///
/// ```
/// use kiln_mcp::words::{whole, Things};
/// let w = |l: &str| whole(l, &Things::default());
/// let one = |l: &str| w(l)[0].1.clone();
/// assert_eq!(one("obj N mesh=c color=red roughness=0.3 metallic=1"), "mat NMat base=#ff0000 rough=0.3 metal=1; obj N mesh=c mat=NMat");
/// assert_eq!(one("obj N mesh=c color=red mass=2"), "mat NMat base=#ff0000; obj N mesh=c mat=NMat; body N active mass=2");
/// assert_eq!(one("obj N shape=sphere radius=0.5 color=red pos=1,0,0"), "mat NMat base=#ff0000; mesh NMesh sphere r=0.5; obj N mesh=NMesh pos=1,0,0 mat=NMat");
/// let two = w("light Key spot rotation_euler=0.5,0,0 spot_size=0.8 power=100");
/// assert_eq!(two[0], ("radians: ".into(), "light Key spot rot=0.5rad,0,0 cone=0.8rad power=100".into()));
/// assert_eq!(two[1], ("degrees: ".into(), "light Key spot rot=0.5,0,0 cone=0.8 power=100".into()));
/// // no answer for one of them is none for the line
/// assert!(w("light Key spot intensity=100 penumbra=0.5").is_empty());
/// ```
pub fn whole(l: &str, things: &Things) -> Vec<(String, String)> {
    let all = match parts(l, things) {
        Some(p) => p.ways(),
        None => vec![(String::new(), l.to_string())],
    };
    all.into_iter().map(|(say, l)| Some((say, answered(&l, things)?))).collect::<Option<_>>().unwrap_or_default()
}

/// The line with every word of [`TOLD`] answered.
fn answered(l: &str, things: &Things) -> Option<String> {
    let st = Line::new(l, things);
    let sc = kiln_lang::edit::key_schema(&st.kw);
    let known = |k: &str| sc.as_ref().is_some_and(|s| s.ty(k).is_some() || s.aliases.iter().any(|a| a.0 == k));
    // the shape first: a radius belongs to it
    let shape = |t: &String| st.kw == "obj" && text::kv(t).is_some_and(|k| !known(k.0) && is("shape type primitive kind", &norm(k.0)) && primitive(k.1).is_some());
    if st.t.iter().any(shape) {
        let s = st.shaped()?;
        let (mesh, obj) = s.split_once("; ")?;
        let rest = answered(obj, things)?;
        let (before, own) = rest.split_once("obj ").map(|(a, b)| (a.to_string(), format!("obj {b}")))?;
        return Some(format!("{before}{mesh}; {own}"));
    }
    let foreign: Vec<(&String, String, &str)> = st.t.iter().skip(1).filter_map(|t| {
        let (k, v) = text::kv(t)?;
        let w = norm(k);
        (!known(k) && TOLD.iter().any(|r| r.0 == st.kw && is(r.1, &w))).then_some((t, w, v))
    }).collect();
    let (mut before, mut own, mut after): (Vec<String>, Vec<String>, Vec<String>) = (vec![], vec![], vec![]);
    for (_, w, v) in &foreign {
        let says = st.told(w, v)?;
        let line = says.split('`').nth(1)?;
        let mut mine = false;
        for p in line.split("; ") {
            match p.split_once("{st}") {
                Some((_, more)) => {
                    mine = true;
                    own.extend(text::tokens(more).into_iter().map(|t| t.text).filter(|t| !own.contains(t)).collect::<Vec<_>>());
                }
                None => join(if mine { &mut after } else { &mut before }, p),
            }
        }
    }
    let off = |t: &str| foreign.iter().any(|f| f.0 == t);
    before.extend(st.with(&off, &own.join(" ")));
    before.extend(after);
    Some(before.join("; "))
}

/// Add a line to others: two about the same thing are one.
fn join(all: &mut Vec<String>, l: &str) {
    let head = |l: &str| text::tokens(l).into_iter().take(2).map(|t| t.text).collect::<Vec<_>>();
    let Some(old) = all.iter_mut().find(|o| head(o) == head(l)) else {
        all.push(l.into());
        return;
    };
    for t in text::tokens(l).into_iter().skip(2).map(|t| t.text) {
        let of: Vec<String> = text::tokens(old).into_iter().map(|t| t.text).collect();
        let base = |t: &str| text::kv(t).filter(|k| k.0 == "base").map(|k| k.1.to_string());
        let clear = |b: &str| b.starts_with("0.8,0.8,0.8,");
        match (base(&t), of.iter().find_map(|t| base(t))) {
            // see-through and a colour: the 4th number of it
            (Some(new), Some(was)) if clear(&new) || clear(&was) => {
                let (c, a) = if clear(&new) { (&was, &new) } else { (&new, &was) };
                let one = with_alpha(c, a.rsplit(',').next().unwrap_or("1")).unwrap_or(c.clone());
                *old = of.iter().map(|t| if base(t).is_some() { format!("base={one}") } else { t.clone() }).collect::<Vec<_>>().join(" ");
            }
            _ if !of.contains(&t) => *old += &format!(" {t}"),
            _ => {}
        }
    }
}

/// `rm key Lamp`, `delete material Lamp`: the line that takes only that away.
///
/// ```
/// use kiln_mcp::words::{part_of, Things};
/// let t = Things::new("obj Lamp mesh=c mat=Red\nbody Lamp active\ntrack keys Lamp.pos linear 1:0,0,0 9:0,0,1\ntrack keys Lamp.rot linear 1:0,0,0 9:0,0,1".into());
/// assert_eq!(part_of("rm animation Lamp", &t).unwrap(), "to take only that away: `rm track keys Lamp.pos; rm track keys Lamp.rot`");
/// assert_eq!(part_of("rm material Lamp", &t).unwrap(), "to take only that away: `obj Lamp mat=none`");
/// assert_eq!(part_of("rm Lamp key", &t).unwrap(), part_of("rm key Lamp", &t).unwrap());
/// assert!(part_of("rm Lamp Rug", &t).is_none());
/// ```
pub fn part_of(st: &str, things: &Things) -> Option<String> {
    let t: Vec<String> = text::tokens(st).into_iter().skip(1).map(|t| text::unquote(&t.text)).filter(|t| !matches!(t.as_str(), "of" | "from" | "on" | "the")).collect();
    let [a, b] = &t[..] else { return None };
    let kw = |n: &str| ["obj", "light", "cam"].into_iter().find(|k| things.has(k, n));
    let (what, n) = if kw(b).is_some() { (a, b) } else { (b, a) };
    let (kw, q) = (kw(n)?, text::quote(n));
    // two things of the scene
    if ["obj", "light", "cam", "mesh", "mat", "group", "asset"].iter().any(|k| things.has(k, what)) {
        return None;
    }
    // what it has not cannot be taken away
    let none = Some(format!("{n} has no {what}"));
    let set = |s: &str| s.split_once('=').filter(|k| k.0 == "shadow" || things.key(kw, n, k.0).is_some()).map(|_| format!("{kw} {q} {s}"));
    let own = |k: &str| things.has(k, n).then(|| format!("rm {k} {q}"));
    let line = match norm(what).trim_end_matches('s') {
        "key" | "keyframe" | "animation" | "anim" | "motion" | "track" | "keying" => {
            let its = |l: &str| {
                let t = text::tokens(l);
                let on = t.get(2).filter(|t| text::unquote(&t.text).strip_prefix(n.as_str()).is_some_and(|r| r.starts_with('.')))?;
                (text::keyword(&t[0].text) == "track").then(|| format!("rm track {} {}", t[1].text, on.text))
            };
            let all: Vec<String> = things.scene.lines().filter_map(its).collect();
            (!all.is_empty()).then(|| all.join("; "))
        }
        "material" | "mat" | "texture" | "color" | "colour" => set("mat=none"),
        // who rides a bone needs the rig: no line is safe
        "parent" if things.key(kw, n, "bone").is_some() => {
            let p = things.key(kw, n, "parent")?;
            return Some(format!("{n} rides a bone of {p}; another one is parent=<name> on its line"));
        }
        "parent" => set("parent=none"),
        "rigidbody" | "rigidbodie" | "bodie" | "body" | "physic" | "collider" | "collision" => own("body"),
        "constraint" | "con" | "lookat" => own("con"),
        "shadow" => set("shadow=false"),
        "outline" | "stroke" => set("outline=0"),
        "modifier" | "subdivision" | "subsurf" => set("subsurf=0"),
        "rotation" | "rot" => set("rot=0,0,0"),
        "scale" => set("scale=1"),
        _ => return None,
    };
    line.map(|l| format!("to take only that away: `{l}`")).or(none)
}

/// What [`TOLD`] says when no line of its answer goes in: the way without a line.
pub(crate) fn in_words(msg: &str, st: &str) -> Option<&'static str> {
    let w = norm(msg.split_once("unknown key '")?.1.split('\'').next()?);
    let kw = text::keyword(&text::tokens(st).first()?.text);
    let way = TOLD.iter().find(|r| r.0 == kw && is(r.1, &w))?.2.split(" || ").last()?;
    (!way.contains(['{', '`'])).then_some(way)
}

/// The right word for a wrong one, with a line that may fit; `st` is the statement the error is about.
pub fn told(e: &mut ToolError, st: &str, things: &Things) {
    let t = text::tokens(st);
    let first = text::keyword(t.first().map_or("", |t| &t.text));
    let line = Line::new(st, things);
    if crate::held::is_rm(st) && e.msg.starts_with("nothing named '") {
        e.hint = part_of(st, things).unwrap_or(std::mem::take(&mut e.hint));
        return;
    }
    let near = || crate::plain::near_lamp(line.name.as_deref()?, things);
    if let Some(n) = near().filter(|_| e.msg == "light needs a type") {
        e.hint = format!("did you mean '{n}'? A new lamp says its type after its name: point, spot, area or sun");
        return;
    }
    // a shape in the place of a thing or of its mesh
    let shape = e.msg.starts_with("unknown statement '") || first == "obj" && ["unexpected '", "unknown mesh '"].iter().any(|m| e.msg.starts_with(m));
    if let Some(l) = shape.then(|| line.shaped()).flatten() {
        e.hint = format!("a shape and a thing: `{l}`");
        return;
    }
    if let Some(h) = crate::plain::mistake(&e.msg, &e.hint, st, things) {
        e.hint = h;
        return;
    }
    // a word of the table comes with its own line
    let row = e.msg.split_once("unknown key '").and_then(|r| r.1.split('\'').next()).is_some_and(|w| TOLD.iter().any(|r| r.0 == first && is(r.1, &norm(w))));
    if let Some(h) = crate::plain::offer(st, things).filter(|_| !row) {
        e.hint = h;
        return;
    }
    let n = t.get(1).map_or("Wall", |t| &t.text);
    if first == "mat" {
        if let Some(w) = e.msg.strip_prefix("unexpected '").and_then(|r| r.strip_suffix('\'')).filter(|w| w.chars().all(|c| c.is_ascii_alphabetic())) {
            e.hint = format!("surfaces known by name: brick wood concrete plaster marble rock gold glass ..; a scan of {w}: inspect what=assets sel={w}, then tex=polyhaven:<id>");
            return;
        }
        if let Some(k) = t.iter().filter_map(|t| text::kv(&t.text)).find(|k| k.0 == "emit" && k.1.parse::<f64>().is_ok()).filter(|_| e.msg.starts_with("emit needs 3")) {
            let rest: Vec<&str> = t.iter().map(|t| t.text.as_str()).filter(|x| !x.starts_with("emit=")).collect();
            e.hint = format!("a colour and how strong, white: `{} emit=1,1,1 emit_strength={}`", rest.join(" "), k.1);
            return;
        }
        // `base=noise(pos, 5)`
        if let Some((k, _)) = t.iter().filter_map(|t| text::kv(&t.text)).find(|k| e.msg.contains(" numbers, got ") && e.msg.starts_with(k.0) && k.1.contains('(')) {
            e.hint = format!("what changes from place to place goes in a block: mat {n} {{ {k} = mix(#8a7a66, #5f5446, noise(obj, 4)) }}");
            return;
        }
    }
    if first == "light" && e.msg == "light needs a type" && t.get(2).is_some_and(|t| matches!(norm(&t.text).as_str(), "ambient" | "env" | "environment" | "hemisphere" | "dome" | "sky")) {
        e.hint = "light from all sides is the world: world color= and strength=".into();
        return;
    }
    let q = |after: &str| e.msg.split(after).nth(1).and_then(|r| r.split('\'').next()).map(norm);
    let key = q("unknown key '").or(q("unknown strip key '")).or(q("unknown sound key '"));
    let (kw, w) = match (key, q("unknown statement '")) {
        (Some(w), _) => (first, w),
        (_, Some(w)) => (String::new(), w),
        _ => return,
    };
    let mine = |t: &str| text::kv(t).is_some_and(|k| norm(k.0.trim_end_matches('+')) == w);
    let v = line.t.iter().find(|t| mine(t)).and_then(|t| text::kv(t)).map_or(String::new(), |k| k.1.to_string());
    let line = Line { kw: kw.clone(), ..line };
    match line.told(&w, &v) {
        Some(says) => e.hint = line.write(&says, &mine),
        // a word that is nothing: the keys most lines need, and where the others are
        None => {
            if let Some((head, list)) = e.hint.split_once("valid: ").filter(|_| !kw.is_empty()) {
                let list = SHORT.iter().find(|s| s.0 == kw).map_or(list.split("; x={json}").next().unwrap_or(list), |s| s.1);
                if let Some(k) = list.split_whitespace().find(|k| matches!(*k, "pos" | "rot" | "scale" | "size" | "shift") && kw != "mesh" && w.strip_suffix(['x', 'y', 'z']) == Some(&norm(k))) {
                    e.hint = format!("{k}= holds all its axes in one value");
                    return;
                }
                let mut near = list.split_whitespace().filter(|k| close(&w, k));
                let slip = near.next().filter(|_| near.next().is_none() && w.len() > 3);
                e.hint = slip.map_or(format!("{head}keys: {list}; all: inspect what=help sel={kw}"), |k| format!("did you mean '{k}'?"));
            }
        }
    }
}

/// The 148 colours of CSS, sorted.
const CSS: &[(&str, u32)] = &[
    ("aliceblue", 0xf0f8ff), ("antiquewhite", 0xfaebd7), ("aqua", 0x00ffff), ("aquamarine", 0x7fffd4),
    ("azure", 0xf0ffff), ("beige", 0xf5f5dc), ("bisque", 0xffe4c4), ("black", 0x000000), ("blanchedalmond", 0xffebcd),
    ("blue", 0x0000ff), ("blueviolet", 0x8a2be2), ("brown", 0xa52a2a), ("burlywood", 0xdeb887),
    ("cadetblue", 0x5f9ea0), ("chartreuse", 0x7fff00), ("chocolate", 0xd2691e), ("coral", 0xff7f50),
    ("cornflowerblue", 0x6495ed), ("cornsilk", 0xfff8dc), ("crimson", 0xdc143c), ("cyan", 0x00ffff),
    ("darkblue", 0x00008b), ("darkcyan", 0x008b8b), ("darkgoldenrod", 0xb8860b), ("darkgray", 0xa9a9a9),
    ("darkgreen", 0x006400), ("darkgrey", 0xa9a9a9), ("darkkhaki", 0xbdb76b), ("darkmagenta", 0x8b008b),
    ("darkolivegreen", 0x556b2f), ("darkorange", 0xff8c00), ("darkorchid", 0x9932cc), ("darkred", 0x8b0000),
    ("darksalmon", 0xe9967a), ("darkseagreen", 0x8fbc8f), ("darkslateblue", 0x483d8b), ("darkslategray", 0x2f4f4f),
    ("darkslategrey", 0x2f4f4f), ("darkturquoise", 0x00ced1), ("darkviolet", 0x9400d3), ("deeppink", 0xff1493),
    ("deepskyblue", 0x00bfff), ("dimgray", 0x696969), ("dimgrey", 0x696969), ("dodgerblue", 0x1e90ff),
    ("firebrick", 0xb22222), ("floralwhite", 0xfffaf0), ("forestgreen", 0x228b22), ("fuchsia", 0xff00ff),
    ("gainsboro", 0xdcdcdc), ("ghostwhite", 0xf8f8ff), ("gold", 0xffd700), ("goldenrod", 0xdaa520),
    ("gray", 0x808080), ("green", 0x008000), ("greenyellow", 0xadff2f), ("grey", 0x808080), ("honeydew", 0xf0fff0),
    ("hotpink", 0xff69b4), ("indianred", 0xcd5c5c), ("indigo", 0x4b0082), ("ivory", 0xfffff0), ("khaki", 0xf0e68c),
    ("lavender", 0xe6e6fa), ("lavenderblush", 0xfff0f5), ("lawngreen", 0x7cfc00), ("lemonchiffon", 0xfffacd),
    ("lightblue", 0xadd8e6), ("lightcoral", 0xf08080), ("lightcyan", 0xe0ffff), ("lightgoldenrodyellow", 0xfafad2),
    ("lightgray", 0xd3d3d3), ("lightgreen", 0x90ee90), ("lightgrey", 0xd3d3d3), ("lightpink", 0xffb6c1),
    ("lightsalmon", 0xffa07a), ("lightseagreen", 0x20b2aa), ("lightskyblue", 0x87cefa), ("lightslategray", 0x778899),
    ("lightslategrey", 0x778899), ("lightsteelblue", 0xb0c4de), ("lightyellow", 0xffffe0), ("lime", 0x00ff00),
    ("limegreen", 0x32cd32), ("linen", 0xfaf0e6), ("magenta", 0xff00ff), ("maroon", 0x800000),
    ("mediumaquamarine", 0x66cdaa), ("mediumblue", 0x0000cd), ("mediumorchid", 0xba55d3), ("mediumpurple", 0x9370db),
    ("mediumseagreen", 0x3cb371), ("mediumslateblue", 0x7b68ee), ("mediumspringgreen", 0x00fa9a),
    ("mediumturquoise", 0x48d1cc), ("mediumvioletred", 0xc71585), ("midnightblue", 0x191970), ("mintcream", 0xf5fffa),
    ("mistyrose", 0xffe4e1), ("moccasin", 0xffe4b5), ("navajowhite", 0xffdead), ("navy", 0x000080),
    ("oldlace", 0xfdf5e6), ("olive", 0x808000), ("olivedrab", 0x6b8e23), ("orange", 0xffa500),
    ("orangered", 0xff4500), ("orchid", 0xda70d6), ("palegoldenrod", 0xeee8aa), ("palegreen", 0x98fb98),
    ("paleturquoise", 0xafeeee), ("palevioletred", 0xdb7093), ("papayawhip", 0xffefd5), ("peachpuff", 0xffdab9),
    ("peru", 0xcd853f), ("pink", 0xffc0cb), ("plum", 0xdda0dd), ("powderblue", 0xb0e0e6), ("purple", 0x800080),
    ("rebeccapurple", 0x663399), ("red", 0xff0000), ("rosybrown", 0xbc8f8f), ("royalblue", 0x4169e1),
    ("saddlebrown", 0x8b4513), ("salmon", 0xfa8072), ("sandybrown", 0xf4a460), ("seagreen", 0x2e8b57),
    ("seashell", 0xfff5ee), ("sienna", 0xa0522d), ("silver", 0xc0c0c0), ("skyblue", 0x87ceeb),
    ("slateblue", 0x6a5acd), ("slategray", 0x708090), ("slategrey", 0x708090), ("snow", 0xfffafa),
    ("springgreen", 0x00ff7f), ("steelblue", 0x4682b4), ("tan", 0xd2b48c), ("teal", 0x008080), ("thistle", 0xd8bfd8),
    ("tomato", 0xff6347), ("turquoise", 0x40e0d0), ("violet", 0xee82ee), ("wheat", 0xf5deb3), ("white", 0xffffff),
    ("whitesmoke", 0xf5f5f5), ("yellow", 0xffff00), ("yellowgreen", 0x9acd32),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_is_large_enough_and_says_nothing_twice() {
        assert!(CSS.windows(2).all(|w| w[0].0 < w[1].0));
        let mut seen = BTreeSet::new();
        for (kw, words) in TAKEN.iter().map(|r| (r.0, r.1)).chain(TOLD.iter().map(|r| (r.0, r.1))) {
            for w in words.split(' ') {
                assert_eq!(norm(w), w, "write it without case and _");
                assert!(seen.insert((kw, w)), "{kw} {w} twice");
            }
        }
        assert!(seen.len() >= 150, "{}", seen.len());
        for (kw, keys) in SHORT {
            let bad: Vec<&str> = keys.split(' ').filter(|k| *k != "aim" && kiln_lang::edit::canon_key(kw, k).as_deref() != Some(k)).collect();
            assert!(bad.is_empty(), "{kw}: {bad:?}");
        }
    }
}
