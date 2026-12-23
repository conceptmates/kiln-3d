//! Long lists on a few threads: a scene of ten thousands of lines is printed for every edit.
use std::sync::atomic::{AtomicUsize, Ordering};

/// `f` on parts of `list`, in the order of the list. `work`: how much there is to do, in lines; for little of it a thread
/// costs more than it saves.
pub(crate) fn parts<T: Sync, R: Send>(list: &[T], work: usize, f: impl Fn(&[T]) -> R + Sync) -> Vec<R> {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8);
    if work < 2000 || cores < 2 {
        return vec![f(list)];
    }
    let all: Vec<&[T]> = list.chunks(list.len().div_ceil(cores * 8).max(1)).collect();
    let next = AtomicUsize::new(0);
    let mine = || {
        let mut got = vec![];
        while let Some((i, c)) = Some(next.fetch_add(1, Ordering::Relaxed)).and_then(|i| Some((i, all.get(i)?))) {
            got.push((i, f(c)));
        }
        got
    };
    let mut out: Vec<(usize, R)> = std::thread::scope(|s| {
        let all: Vec<_> = (0..cores).map(|_| s.spawn(mine)).collect();
        all.into_iter().flat_map(|h| h.join().unwrap_or_else(|e| std::panic::resume_unwind(e))).collect()
    });
    out.sort_by_key(|x| x.0);
    out.into_iter().map(|x| x.1).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_order_stays() {
        for n in [0, 1, 5, 63, 64, 65, 20_003] {
            let v: Vec<usize> = (0..n).collect();
            for work in [0, 5000] {
                assert_eq!(super::parts(&v, work, |p| p.to_vec()).concat(), v);
            }
        }
    }
}
