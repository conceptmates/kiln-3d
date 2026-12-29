//! kiln patch k160: one path tracer in the repository, several on the graphics card. `KILN_PARTS` in shaders.metal is a specialization
//! constant; [`for_parts`] sets it and takes out what the choice leaves unused before the driver sees the code. A driver can do that
//! itself, but it does so late: NVIDIA's compiles the smallest build in 55 to 75 s that way and in 16 s from here. Code with
//! anything in it that is not known here is left as it is, with the constant set, and the driver does all the work.
use std::collections::{HashMap, HashSet};

type Ins = Vec<u32>;
const FUNCTION: u32 = 54;
const FUNCTION_END: u32 = 56;
const PHI: u32 = 245;
const LOOP_MERGE: u32 = 246;
const SELECTION_MERGE: u32 = 247;
const LABEL: u32 = 248;
const BRANCH: u32 = 249;
const BRANCH_IF: u32 = 250;
const SWITCH: u32 = 251;
const UNREACHABLE: u32 = 255;

fn op(i: &[u32]) -> u32 {
    i[0] & 0xffff
}

fn ins(op: u32, rest: &[u32]) -> Ins {
    [&[(rest.len() as u32 + 1) << 16 | op], rest].concat()
}

/// Where a block goes from its last instruction.
fn next(end: &[u32]) -> Vec<u32> {
    match op(end) {
        BRANCH => vec![end[1]],
        BRANCH_IF => vec![end[2], end[3]],
        SWITCH => [end[2]].into_iter().chain(end.iter().skip(4).step_by(2).copied()).collect(),
        _ => vec![],
    }
}

/// `x` when it is `a & b`, `a == b`, `a != b`, `a && b`, `a || b` or `!a` and what is `known` decides it.
fn decide(x: &[u32], known: &HashMap<u32, u32>) -> Option<u32> {
    let of = |n: usize| x.get(n).and_then(|id| known.get(id)).copied();
    match (op(x), of(3), of(4)) {
        (199, Some(a), Some(b)) => Some(a & b),
        (170, Some(a), Some(b)) => Some(u32::from(a == b)),
        (171, Some(a), Some(b)) => Some(u32::from(a != b)),
        (167, Some(0), _) | (167, _, Some(0)) => Some(0),
        (167, Some(1), Some(1)) => Some(1),
        (166, Some(1), _) | (166, _, Some(1)) => Some(1),
        (166, Some(0), Some(0)) => Some(0),
        (168, Some(a), _) => Some(1 - a),
        _ => None,
    }
}

/// `code` (SPIR-V, little-endian) with its specialization constant set to `parts`, without the branches and blocks this rules out.
pub(super) fn for_parts(code: &[u8], parts: u32) -> Vec<u8> {
    let words: Vec<u32> = code.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    let made = fold(&words, parts).unwrap_or_else(|why| {
        eprintln!("the path tracer goes to the driver whole, which takes longer to compile: {why}");
        set(words, parts)
    });
    made.iter().flat_map(|w| w.to_le_bytes()).collect()
}

/// Only the value of the constant.
fn set(mut words: Vec<u32>, parts: u32) -> Vec<u32> {
    let mut at = 5;
    while at < words.len() {
        if op(&words[at..]) == 50 && at + 3 < words.len() {
            words[at + 3] = parts;
        }
        at += (words[at] >> 16).max(1) as usize;
    }
    words
}

/// The instructions of a module.
fn read(words: &[u32]) -> Result<Vec<Ins>, String> {
    let (mut at, mut all) = (5, vec![]);
    if words.first() != Some(&0x0723_0203) {
        return Err("this is no SPIR-V".into());
    }
    while at < words.len() {
        let n = (words[at] >> 16) as usize;
        all.push(words.get(at..at + n).filter(|i| !i.is_empty()).ok_or("an instruction is cut off")?.to_vec());
        at += n;
    }
    Ok(all)
}

/// Every block ends in a way that [`next`] knows, and every value and block that a phi or a jump names is there.
fn sound(all: &[Ins]) -> Result<(), String> {
    let mut made = HashSet::new();
    let (mut block, mut from, mut phis) = (0, HashMap::<u32, HashSet<u32>>::new(), vec![]);
    for (n, i) in all.iter().enumerate() {
        match op(i) {
            LABEL => block = i[1],
            PHI if i.len() % 2 == 1 => phis.push((block, i)),
            PHI => return Err("a phi of odd length".into()),
            // 252 kill, 253 return, 254 return value
            BRANCH..=UNREACHABLE => {
                if !all.get(n + 1).is_some_and(|i| matches!(op(i), LABEL | FUNCTION_END)) {
                    return Err(format!("something follows the end of block {block}"));
                }
                for to in next(i) {
                    from.entry(to).or_default().insert(block);
                }
            }
            _ if all.get(n + 1).is_some_and(|i| matches!(op(i), LABEL | FUNCTION_END)) && !matches!(op(i), FUNCTION | 55) => {
                return Err(format!("block {block} ends with instruction {}", op(i)));
            }
            _ => {}
        }
        made.insert(if op(i) == LABEL { i[1] } else { i.get(2).copied().unwrap_or(0) });
    }
    for (block, i) in phis {
        let ways: HashSet<u32> = i[3..].chunks_exact(2).map(|w| w[1]).collect();
        if Some(&ways) != from.get(&block) || !i[3..].iter().step_by(2).all(|v| made.contains(v)) {
            return Err(format!("a phi of block {block} does not fit the ways to it"));
        }
    }
    for i in all.iter().filter(|i| matches!(op(i), BRANCH | BRANCH_IF | SELECTION_MERGE | LOOP_MERGE)) {
        let to = match op(i) { BRANCH_IF => &i[2..4], LOOP_MERGE => &i[1..3], _ => &i[1..2] };
        if !to.iter().all(|l| made.contains(l)) {
            return Err("a jump to a block that is not there".into());
        }
    }
    Ok(())
}

/// The work of [`for_parts`], or what stands in its way.
fn fold(words: &[u32], parts: u32) -> Result<Vec<u32>, String> {
    let all = read(words)?;
    sound(&all)?;
    // a case of a wide switch takes two words; a second constant would need a value of its own
    if all.iter().any(|i| op(i) == 21 && i[2] > 32) || all.iter().filter(|i| matches!(op(i), 48..=51)).count() != 1 {
        return Err("64-bit numbers, or not one constant".into());
    }
    let (mut head, mut functions): (Vec<Ins>, Vec<Vec<Ins>>) = (vec![], vec![]);
    let mut inside = false;
    for i in all {
        if op(&i) == FUNCTION {
            functions.push(vec![]);
            inside = true;
        }
        let end = op(&i) == FUNCTION_END;
        if inside { functions.last_mut().expect("just made").push(i) } else { head.push(i) }
        inside &= !end;
    }
    let mut known = HashMap::new(); // value of every constant that is a bool or one word
    for i in &mut head {
        let made = match op(i) {
            41 | 48 => ins(41, &i[1..3]),
            42 | 49 => ins(42, &i[1..3]),
            50 => ins(43, &[i[1], i[2], parts]),
            // an operation on constants: the same without the word that names it
            52 => match decide(&[&[i[3], i[1]], &i[2..3], &i[4..]].concat(), &known) {
                Some(v) if i[3] == 199 => ins(43, &[i[1], i[2], v]),
                Some(v) => ins(42 - v, &i[1..3]),
                None => return Err(format!("a constant made by operation {}", i[3])),
            },
            43 if i.len() == 4 => std::mem::take(i),
            _ => continue,
        };
        known.insert(made[2], match op(&made) { 41 => 1, 42 => 0, _ => made[3] });
        *i = made;
    }
    let mut functions: Vec<Vec<Ins>> = functions.into_iter().map(|f| simplify(f, &mut known)).collect();
    // functions that are still called
    let mut live = HashSet::new();
    let mut todo: Vec<u32> = head.iter().filter(|i| op(i) == 15).map(|i| i[2]).collect();
    while let Some(id) = todo.pop() {
        if live.insert(id) {
            let body = functions.iter().find(|f| f[0][2] == id).into_iter().flatten();
            todo.extend(body.filter(|i| op(i) == 57).map(|i| i[3]));
        }
    }
    functions.retain(|f| live.contains(&f[0][2]));
    // names and decorations of what is gone, and the decoration that made the constant a switch
    let kept: HashSet<u32> = head.iter().chain(functions.iter().flatten()).filter(|i| !matches!(op(i), 5 | 6 | 71 | 72 | 332)).flat_map(|i| i.iter().skip(1).take(2).copied()).collect();
    head.retain(|i| !(matches!(op(i), 5 | 6 | 71 | 72 | 332) && !kept.contains(&i[1])) && !(op(i) == 71 && i[2] == 1));
    let all: Vec<Ins> = head.into_iter().chain(functions.into_iter().flatten()).collect();
    sound(&all)?;
    Ok(words[..5].iter().copied().chain(all.into_iter().flatten()).collect())
}

/// A function without the ways that what is `known` rules out.
fn simplify(mut f: Vec<Ins>, known: &mut HashMap<u32, u32>) -> Vec<Ins> {
    let Some(first) = f.iter().position(|i| op(i) == LABEL) else { return f };
    let mut blocks: Vec<Vec<Ins>> = vec![];
    let mut rest = f.split_off(first);
    let end = rest.pop().expect("OpFunctionEnd");
    for i in rest {
        if op(&i) == LABEL { blocks.push(vec![i]) } else { blocks.last_mut().expect("a label is first").push(i) }
    }
    let place: HashMap<u32, usize> = blocks.iter().enumerate().map(|(n, b)| (b[0][1], n)).collect();
    let last = |b: &[Ins]| next(b.last().expect("a block ends"));
    let (mut seen, mut from): (HashSet<u32>, HashSet<(u32, u32)>) = Default::default();
    let mut news = true;
    while news {
        for b in &mut blocks {
            let n = b.len();
            if n > 2 && op(&b[n - 1]) == BRANCH_IF && op(&b[n - 2]) == SELECTION_MERGE {
                if let Some(&v) = known.get(&b[n - 1][1]) {
                    let to = ins(BRANCH, &[b[n - 1][3 - v as usize]]);
                    b.truncate(n - 2);
                    b.push(to);
                }
            }
        }
        (seen, from) = Default::default(); // the blocks that are reached, and from where
        let mut todo = vec![blocks[0][0][1]];
        while let Some(l) = todo.pop() {
            if seen.insert(l) {
                let to = last(&blocks[place[&l]]);
                from.extend(to.iter().map(|t| (l, *t)));
                todo.extend(to);
            }
        }
        news = false;
        for b in blocks.iter().filter(|b| seen.contains(&b[0][1])) {
            for i in b.iter().filter(|i| matches!(op(i), PHI | 166..=168 | 170 | 171 | 199)) {
                let value = if op(i) == PHI {
                    let mut ways = i[3..].chunks_exact(2).filter(|w| from.contains(&(w[1], b[0][1]))).map(|w| known.get(&w[0]).copied());
                    ways.next().flatten().filter(|v| ways.all(|w| w == Some(*v)))
                } else {
                    decide(i, known)
                };
                if let (Some(v), false) = (value, known.contains_key(&i[2])) {
                    known.insert(i[2], v);
                    news = true;
                }
            }
        }
    }
    // where a loop or a choice ends has to exist even when nothing gets there: `None`, or the loop to go back to
    let mut stubs: HashMap<u32, Option<u32>> = HashMap::new();
    for b in blocks.iter().filter(|b| seen.contains(&b[0][1])) {
        for i in b.iter().filter(|i| matches!(op(i), LOOP_MERGE | SELECTION_MERGE)) {
            if !seen.contains(&i[1]) {
                stubs.entry(i[1]).or_insert(None);
            }
            if op(i) == LOOP_MERGE && !seen.contains(&i[2]) {
                stubs.insert(i[2], Some(b[0][1]));
                from.insert((i[2], b[0][1]));
            }
        }
    }
    for mut b in blocks {
        let l = b[0][1];
        if let Some(back) = stubs.get(&l) {
            b.truncate(1);
            b.push(back.map_or_else(|| ins(UNREACHABLE, &[]), |to| ins(BRANCH, &[to])));
        } else if !seen.contains(&l) {
            continue;
        }
        for i in b.iter_mut().filter(|i| op(i) == PHI) {
            let real = i[3..].chunks_exact(2).find(|w| seen.contains(&w[1]) && from.contains(&(w[1], l))).map_or(0, |w| w[0]);
            // a loop that never comes round again brings no value of its own
            let ways = i[3..].chunks_exact(2).filter(|w| from.contains(&(w[1], l))).flat_map(|w| [if seen.contains(&w[1]) { w[0] } else { real }, w[1]]);
            *i = ins(PHI, &i[1..3].iter().copied().chain(ways).collect::<Vec<_>>());
        }
        f.append(&mut b);
    }
    f.push(end);
    f
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::upload::BUILDS;

    const NAMES: [&str; 2] = ["kernel_pathtrace", "kernel_pathtrace_pause"];

    fn words(name: &str) -> Vec<u32> {
        super::super::compute::code(name).chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
    }

    #[test]
    fn a_build_with_fewer_parts_is_smaller() {
        for name in NAMES {
            let code = words(name);
            let sizes = BUILDS.map(|b| read(&fold(&code, b.1).unwrap()).unwrap().len());
            eprintln!("{name}: {} instructions, builds {sizes:?}", read(&code).unwrap().len());
            let most = sizes[sizes.len() - 1];
            assert!(sizes[0] * 3 < sizes[5] && sizes[5] < most && sizes.iter().all(|n| *n <= most), "{sizes:?}");
        }
    }

    /// Khronos' validator has nothing against any build. It is found as `KILN_SPIRV_VAL` or on the path.
    #[test]
    fn the_validator_takes_every_build() {
        let tool = std::env::var("KILN_SPIRV_VAL").unwrap_or_else(|_| "spirv-val".into());
        if std::process::Command::new(&tool).arg("--version").output().is_err() {
            assert!(std::env::var("KILN_SPIRV_VAL").is_err(), "KILN_SPIRV_VAL={tool} does not start");
            return eprintln!("SKIPPED: no spirv-val here (set KILN_SPIRV_VAL)");
        }
        let dir = std::env::temp_dir().join(format!("kiln_fold_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::thread::scope(|s| {
            for (name, build) in NAMES.iter().flat_map(|n| BUILDS.map(|b| (n, b))) {
                let (tool, file) = (&tool, dir.join(format!("{name}_{}.spv", build.0)));
                s.spawn(move || {
                    let made: Vec<u8> = fold(&words(name), build.1).unwrap().iter().flat_map(|w| w.to_le_bytes()).collect();
                    std::fs::write(&file, made).unwrap();
                    let o = std::process::Command::new(tool).args(["--target-env", "vulkan1.2", "--scalar-block-layout"]).arg(&file).output().unwrap();
                    assert!(o.status.success(), "{name} {}: {}", build.0, String::from_utf8_lossy(&[o.stdout, o.stderr].concat()));
                });
            }
        });
        std::fs::remove_dir_all(&dir).unwrap();
        eprintln!("{} builds are valid", NAMES.len() * BUILDS.len());
    }

    /// Code with something unknown in it stays as it was, apart from the constant.
    #[test]
    fn what_is_not_known_is_left_alone() {
        let code = words(NAMES[0]);
        let find = |all: &[u32], o: u32| {
            let mut at = 5;
            while op(&all[at..]) != o {
                at += (all[at] >> 16) as usize;
            }
            at
        };
        let wreck: [(&str, u32, fn(&mut [u32])); 4] = [
            ("a block with another end", 253, |i| i[0] = 1 << 16 | 4416), // OpTerminateInvocation
            ("another operation on the constant", 52, |i| i[3] = 128),
            ("64-bit numbers", 21, |i| i[2] = 64),
            ("a jump into nothing", BRANCH, |i| i[1] = u32::MAX),
        ];
        for (what, o, change) in wreck {
            let mut bad = code.clone();
            change(&mut bad[find(&code, o)..]);
            assert!(fold(&bad, 0).is_err(), "{what}");
            let bytes: Vec<u8> = bad.iter().flat_map(|w| w.to_le_bytes()).collect();
            let mut want = bad;
            want[find(&code, 50) + 3] = 5;
            assert!(for_parts(&bytes, 5) == want.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>(), "{what}");
        }
    }
}
