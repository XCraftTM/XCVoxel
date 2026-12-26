//! Work that is split between the cores of the processor.

use std::thread;

/// Run `work` on parts of `items` at the same time. The results keep their order. What a part
/// panics on is left out.
pub fn in_parallel<T: Sync, R: Send>(items: &[T], work: impl Fn(&[T]) -> Vec<R> + Sync) -> Vec<R> {
    let workers = thread::available_parallelism().map_or(4, |n| n.get()).min(8);
    let size = items.len().div_ceil(workers).max(1);
    let work = &work;
    thread::scope(|scope| {
        let threads: Vec<_> =
            items.chunks(size).map(|part| scope.spawn(move || work(part))).collect();
        threads.into_iter().flat_map(|thread| thread.join().unwrap_or_default()).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_keep_their_order() {
        let numbers: Vec<u32> = (0..1000).collect();
        let doubled = in_parallel(&numbers, |part| part.iter().map(|n| n * 2).collect());
        assert!(doubled.into_iter().eq((0..1000).map(|n| n * 2)));
        assert!(in_parallel(&[] as &[u32], |part| part.to_vec()).is_empty());
    }
}
