//! Op numbers of the interpreter (`KM_*` in vendor/jolteon `kiln_mat.metal`; a test keeps them equal).

pub const K: u8 = 1;
pub const IN: u8 = 2;
pub const OUT: u8 = 3;
pub const ADD: u8 = 4;
pub const SUB: u8 = 5;
pub const MUL: u8 = 6;
pub const DIV: u8 = 7;
pub const MAD: u8 = 8;
pub const POW: u8 = 9;
pub const LOG: u8 = 10;
pub const SQRT: u8 = 11;
pub const ISQRT: u8 = 12;
pub const ABS: u8 = 13;
pub const EXP: u8 = 14;
pub const MIN: u8 = 15;
pub const MAX: u8 = 16;
pub const LT: u8 = 17;
pub const GT: u8 = 18;
pub const SIGN: u8 = 19;
pub const CMP: u8 = 20;
pub const SMIN: u8 = 21;
pub const SMAX: u8 = 22;
pub const ROUND: u8 = 23;
pub const FLOOR: u8 = 24;
pub const CEIL: u8 = 25;
pub const TRUNC: u8 = 26;
pub const FRACT: u8 = 27;
pub const MOD: u8 = 28;
pub const FMOD: u8 = 29;
pub const WRAP: u8 = 30;
pub const SNAP: u8 = 31;
pub const PINGPONG: u8 = 32;
pub const SIN: u8 = 33;
pub const COS: u8 = 34;
pub const TAN: u8 = 35;
pub const ASIN: u8 = 36;
pub const ACOS: u8 = 37;
pub const ATAN: u8 = 38;
pub const ATAN2: u8 = 39;
pub const SINH: u8 = 40;
pub const COSH: u8 = 41;
pub const TANH: u8 = 42;
pub const DOT: u8 = 43;
pub const CROSS: u8 = 44;
pub const LEN: u8 = 45;
pub const DIST: u8 = 46;
pub const NORM: u8 = 47;
pub const REFLECT: u8 = 48;
pub const REFRACT: u8 = 49;
pub const FACEFWD: u8 = 50;
pub const PROJECT: u8 = 51;
pub const COMB: u8 = 52;
pub const MIX: u8 = 53;
pub const BLEND: u8 = 54;
pub const HSV: u8 = 55;
pub const GAMMA: u8 = 56;
pub const BRICON: u8 = 57;
pub const INVERT: u8 = 58;
pub const TOHSV: u8 = 59;
pub const FROMHSV: u8 = 60;
pub const BW: u8 = 61;
pub const LUT: u8 = 62;
pub const MAPR: u8 = 63;
pub const MTX: u8 = 64;
pub const VROT: u8 = 65;
pub const NMAP: u8 = 66;
pub const FRESNEL: u8 = 67;
pub const FACING: u8 = 68;
pub const NOISE: u8 = 69;
pub const VORONOI: u8 = 70;
pub const WAVE: u8 = 71;
pub const MAGIC: u8 = 72;
pub const GRADIENT: u8 = 73;
pub const CHECKER: u8 = 74;
pub const BRICK: u8 = 75;
pub const WHITE: u8 = 76;
pub const IMAGE: u8 = 77;
pub const CLAMP: u8 = 78;

/// Name and number of every op.
pub const ALL: &[(&str, u8)] = &[
    ("K", K),
    ("IN", IN),
    ("OUT", OUT),
    ("ADD", ADD),
    ("SUB", SUB),
    ("MUL", MUL),
    ("DIV", DIV),
    ("MAD", MAD),
    ("POW", POW),
    ("LOG", LOG),
    ("SQRT", SQRT),
    ("ISQRT", ISQRT),
    ("ABS", ABS),
    ("EXP", EXP),
    ("MIN", MIN),
    ("MAX", MAX),
    ("LT", LT),
    ("GT", GT),
    ("SIGN", SIGN),
    ("CMP", CMP),
    ("SMIN", SMIN),
    ("SMAX", SMAX),
    ("ROUND", ROUND),
    ("FLOOR", FLOOR),
    ("CEIL", CEIL),
    ("TRUNC", TRUNC),
    ("FRACT", FRACT),
    ("MOD", MOD),
    ("FMOD", FMOD),
    ("WRAP", WRAP),
    ("SNAP", SNAP),
    ("PINGPONG", PINGPONG),
    ("SIN", SIN),
    ("COS", COS),
    ("TAN", TAN),
    ("ASIN", ASIN),
    ("ACOS", ACOS),
    ("ATAN", ATAN),
    ("ATAN2", ATAN2),
    ("SINH", SINH),
    ("COSH", COSH),
    ("TANH", TANH),
    ("DOT", DOT),
    ("CROSS", CROSS),
    ("LEN", LEN),
    ("DIST", DIST),
    ("NORM", NORM),
    ("REFLECT", REFLECT),
    ("REFRACT", REFRACT),
    ("FACEFWD", FACEFWD),
    ("PROJECT", PROJECT),
    ("COMB", COMB),
    ("MIX", MIX),
    ("BLEND", BLEND),
    ("HSV", HSV),
    ("GAMMA", GAMMA),
    ("BRICON", BRICON),
    ("INVERT", INVERT),
    ("TOHSV", TOHSV),
    ("FROMHSV", FROMHSV),
    ("BW", BW),
    ("LUT", LUT),
    ("MAPR", MAPR),
    ("MTX", MTX),
    ("VROT", VROT),
    ("NMAP", NMAP),
    ("FRESNEL", FRESNEL),
    ("FACING", FACING),
    ("NOISE", NOISE),
    ("VORONOI", VORONOI),
    ("WAVE", WAVE),
    ("MAGIC", MAGIC),
    ("GRADIENT", GRADIENT),
    ("CHECKER", CHECKER),
    ("BRICK", BRICK),
    ("WHITE", WHITE),
    ("IMAGE", IMAGE),
    ("CLAMP", CLAMP),
];
