//! Constant arithmetic at parse time.
use kiln_ir::MatArg;

fn wide(a: &MatArg) -> Option<[f32; 3]> {
    match a {
        MatArg::F(x) => Some([*x; 3]),
        MatArg::V(v) => Some(*v),
        _ => None,
    }
}

/// The value of `name(args)` when every argument is constant and the function is plain arithmetic.
pub(crate) fn fold(name: &str, args: &[(String, MatArg)], vec: bool) -> Option<MatArg> {
    let v: Vec<[f32; 3]> = args.iter().map(|(_, a)| wide(a)).collect::<Option<_>>()?;
    let safe = |a: f32, b: f32, f: fn(f32, f32) -> f32| if b == 0.0 { 0.0 } else { f(a, b) };
    if name == "vec" {
        return Some(MatArg::V([v[0][0], v[1][0], v[2][0]]));
    }
    let f = |i: usize| -> Option<f32> {
        let a = v[0][i];
        let b = v.get(1).map_or(0.0, |b| b[i]);
        Some(match name {
            "add" => a + b,
            "sub" => a - b,
            "mul" => a * b,
            "div" => safe(a, b, |a, b| a / b),
            "min" => a.min(b),
            "max" => a.max(b),
            "abs" => a.abs(),
            "floor" => a.floor(),
            "ceil" => a.ceil(),
            "fract" => a - a.floor(),
            "sin" => a.sin(),
            "cos" => a.cos(),
            "sqrt" => a.max(0.0).sqrt(),
            "pow" if a > 0.0 => a.powf(b),
            "lt" => f32::from(a < b),
            "gt" => f32::from(a > b),
            "compare" => f32::from((a - b).abs() <= v[2][i].max(1e-5)),
            "mod" => safe(a, b, |a, b| a - (a / b).floor() * b),
            "fmod" => safe(a, b, |a, b| a % b),
            "sign" => if a == 0.0 { 0.0 } else { a.signum() },
            "clamp" => a.max(b).min(v[2][i]),
            _ => return None,
        })
    };
    let r = [f(0)?, f(1)?, f(2)?];
    if !r.iter().all(|x| x.is_finite()) {
        return None;
    }
    Some(if vec { MatArg::V(r) } else { MatArg::F(r[0]) })
}
