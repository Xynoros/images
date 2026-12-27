//! Reading ahead. A read of a file that is not in memory is a wait for the
//! disk, and several can wait at once.

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::mpsc::sync_channel;

/// How many reads wait at once. This has nothing to do with how many processors
/// there are: a thread that waits needs none.
pub const READ_AT_ONCE: usize = 32;

/// The most of a stream, or of another file, that is read ahead, in bytes. A
/// larger one is read when its turn comes, so that this bounds what is in
/// memory meanwhile: it is one wait among many, and takes its time anyway.
pub const LARGEST_AHEAD: u64 = 1 << 20;

/// Hand each of `items` to `each`, in their order, with what `fetch` got for it.
/// `fetch` is at work on several at once, and holds no more than
/// [`READ_AT_ONCE`] that `each` has not taken.
pub fn ahead<T: Sync, F: Send, E>(
    items: &[T],
    fetch: impl Fn(&T) -> F + Sync,
    mut each: impl FnMut(&T, F) -> Result<(), E>,
) -> Result<(), E> {
    let at_once = READ_AT_ONCE.min(items.len());
    std::thread::scope(|threads| {
        let fetch = &fetch;
        // The items are dealt out to the threads in turn. Each waits until what
        // it got for one is taken before it goes on to its next.
        let fetched: Vec<_> = (0..at_once)
            .map(|first| {
                let (give, take) = sync_channel(0);
                threads.spawn(move || {
                    let mut own = items.iter().skip(first).step_by(at_once);
                    // Nobody takes any more once `each` has failed.
                    own.try_for_each(|item| give.send(fetch(item)))
                });
                take
            })
            .collect();
        items.iter().enumerate().try_for_each(|(number, item)| {
            let taken = fetched[number % at_once].recv();
            each(item, taken.expect("a read does not panic"))
        })
    })
}

/// What is at a place where a file is to say something.
pub enum Found {
    Held(Vec<u8>),
    /// A file that is not read ahead, of so many bytes.
    Large(u64),
    /// No file, or one that cannot be read.
    Nothing,
}

/// What is at `path`. A link there is no file.
pub fn found(path: &Path) -> Found {
    let held = std::fs::symlink_metadata(path).map(|held| (held.is_file(), held.len()));
    match held {
        Ok((true, size)) if size > LARGEST_AHEAD => Found::Large(size),
        Ok((true, _)) => std::fs::read(path).map_or(Found::Nothing, Found::Held),
        _ => Found::Nothing,
    }
}

/// The bytes of the file at `path`, or none when it has more than `most`.
pub fn small(path: &Path, most: u64) -> std::io::Result<Option<Vec<u8>>> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    if size > most {
        return Ok(None);
    }
    let mut held = Vec::with_capacity(size as usize);
    file.read_to_end(&mut held)?;
    Ok(Some(held))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    /// The first of every few takes the longest.
    #[test]
    fn what_is_fetched_comes_in_the_items_order_and_no_more_is_held_than_is_read_at_once() {
        for count in [0, 1, READ_AT_ONCE - 1, READ_AT_ONCE, 5 * READ_AT_ONCE + 3] {
            let items: Vec<usize> = (0..count).collect();
            let (held, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
            let fetch = |item: &usize| {
                let now = held.fetch_add(1, Ordering::SeqCst) + 1;
                most.fetch_max(now, Ordering::SeqCst);
                let left = READ_AT_ONCE - item % READ_AT_ONCE;
                std::thread::sleep(Duration::from_micros(100 * left as u64));
                item * 2
            };
            let mut taken = Vec::new();
            let done = ahead(&items, fetch, |item, twice| {
                held.fetch_sub(1, Ordering::SeqCst);
                taken.push((*item, twice));
                Ok::<_, ()>(())
            });
            assert_eq!(done, Ok(()));
            let expected: Vec<_> = items.iter().map(|item| (*item, item * 2)).collect();
            assert_eq!(taken, expected);
            // A thread may be at its next before what it gave is counted out.
            let most = most.into_inner();
            assert!(most <= READ_AT_ONCE + 1, "{most} of {count}");
            assert!(count < READ_AT_ONCE || most > READ_AT_ONCE / 2, "{most}");
        }
    }

    #[test]
    fn nothing_is_fetched_long_after_a_failure() {
        let items: Vec<usize> = (0..100 * READ_AT_ONCE).collect();
        let fetched = AtomicUsize::new(0);
        let fetch = |_: &usize| fetched.fetch_add(1, Ordering::SeqCst);
        let failed = ahead(&items, fetch, |item, _| match item {
            7 => Err("the eighth"),
            _ => Ok(()),
        });
        assert_eq!(failed, Err("the eighth"));
        let fetched = fetched.into_inner();
        assert!(fetched <= 3 * READ_AT_ONCE, "{fetched}");
    }
}
