//! Keeps a panic in code that reads untrusted media from ending the process.
//!
//! Release builds unwind (`Cargo.toml`), yet any panic outside [`contained`]
//! still ends the process at once: [`abort_on_uncontained_panics`] makes the
//! panic hook abort, as `panic = "abort"` did, so a worker, a runtime task or
//! the interface never carries on in a state a panic left behind. Inside
//! [`contained`], a panic unwinds to its caller, which treats the media as
//! unreadable. A media file someone sent, read by a parser that panics on
//! malformed input, must never take every linked account down with it.

use std::cell::Cell;

thread_local! {
    /// How many [`contained`] calls this thread is inside.
    static DEPTH: Cell<u32> = const { Cell::new(0) };
}

/// Runs `work`, returning `Err` when it panics instead of unwinding further.
/// The panic hook lets such a panic unwind rather than aborting.
pub fn contained<T>(work: impl FnOnce() -> T) -> std::thread::Result<T> {
    /// Leaves the region however `work` ends.
    struct Leave;
    impl Drop for Leave {
        fn drop(&mut self) {
            DEPTH.with(|depth| depth.set(depth.get().saturating_sub(1)));
        }
    }
    DEPTH.with(|depth| depth.set(depth.get().saturating_add(1)));
    let _leave = Leave;
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
}

/// Whether this thread is inside [`contained`].
pub fn is_contained() -> bool {
    DEPTH.with(|depth| depth.get() > 0)
}

/// Makes every panic outside [`contained`] end the process once the hook
/// installed before this one (the panic log) has run. A contained panic is
/// logged by its location only, since its message may quote the media.
/// `main` installs it first thing, for what runs before logging (the MCP
/// relay, the update helper), and again once logging has replaced it with
/// the panic log's hook, which this one then runs before aborting.
pub fn abort_on_uncontained_panics() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if is_contained() {
            let place = info
                .location()
                .map_or_else(|| "an unknown place".to_owned(), ToString::to_string);
            log::warn!("reading a media file panicked at {place}; it counts as unreadable");
            return;
        }
        previous(info);
        std::process::abort();
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_contained_panic_returns_an_error_and_leaves_the_region() {
        assert!(!is_contained());
        let inside = Cell::new(false);
        let outcome = contained(|| -> u32 {
            inside.set(is_contained());
            panic!("malformed fixture");
        });
        assert!(inside.get(), "the work ran inside the region");
        assert!(outcome.is_err());
        assert!(!is_contained());
    }

    #[test]
    fn regions_nest_and_return_what_the_work_returns() {
        let outcome = contained(|| (contained(|| 7), is_contained()));
        let (inner, still_inside) = outcome.expect("the outer work did not panic");
        assert_eq!(inner.ok(), Some(7));
        assert!(
            still_inside,
            "the outer region stays open after the inner one"
        );
        assert!(!is_contained());
    }

    #[test]
    fn the_region_is_per_thread() {
        let elsewhere = contained(|| std::thread::spawn(is_contained).join().unwrap())
            .expect("the work did not panic");
        assert!(!elsewhere, "another thread is not inside this region");
    }

    /// `panic = "abort"` would let no panic reach [`contained`]'s catch, so
    /// a malformed video someone sent would end the whole process again.
    #[test]
    fn release_builds_unwind_so_contained_panics_are_caught() {
        let manifest = include_str!("../Cargo.toml");
        let release = manifest
            .split("[profile.release]")
            .nth(1)
            .expect("a release profile")
            .split("\n[")
            .next()
            .unwrap_or_default();
        assert!(
            !release
                .lines()
                .any(|line| line.trim().starts_with("panic") && line.contains("abort")),
            "the release profile must unwind: see src/contain.rs"
        );
    }
}
