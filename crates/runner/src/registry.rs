//! Controllers the runner can play, looked up by name.
//!
//! A controller is identified by its index into `ALL`, which is a small `Copy`
//! value that can be sent to worker threads and stored in match specs. Each
//! match builds fresh controllers from their constructors, so no memory
//! carries over from one match to the next.

use sim_core::controller::{Controller, Idle, Random, Rush};

/// One named controller and how to build it from a seed.
pub struct Entry {
    pub name: &'static str,
    /// A plain function pointer, not a closure that captures anything, so the
    /// table can be a `const`.
    pub make: fn(u64) -> Box<dyn Controller>,
}

/// Every controller the runner knows, in the order they're listed by default.
pub const ALL: &[Entry] = &[
    Entry {
        name: "idle",
        make: |_seed| Box::new(Idle),
    },
    Entry {
        name: "random",
        make: |seed| Box::new(Random::new(seed)),
    },
    Entry {
        name: "rush",
        make: |seed| Box::new(Rush::new(seed)),
    },
];

/// Index into `ALL` of the controller called `name` (case-insensitive).
pub fn find(name: &str) -> Result<usize, String> {
    ALL.iter()
        .position(|e| e.name.eq_ignore_ascii_case(name.trim()))
        .ok_or_else(|| {
            let valid: Vec<&str> = ALL.iter().map(|e| e.name).collect();
            format!(
                "unknown controller {name:?}; valid names: {}",
                valid.join(", ")
            )
        })
}

pub fn name(id: usize) -> &'static str {
    ALL[id].name
}

/// A fresh controller of kind `id`, seeded with `seed`.
pub fn make(id: usize, seed: u64) -> Box<dyn Controller> {
    (ALL[id].make)(seed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_resolves_to_itself() {
        for (i, e) in ALL.iter().enumerate() {
            assert_eq!(find(e.name), Ok(i));
            assert_eq!(name(i), e.name);
        }
    }

    #[test]
    fn lookup_ignores_case_and_spaces() {
        assert_eq!(find(" Rush "), find("rush"));
    }

    #[test]
    fn unknown_name_lists_the_valid_ones() {
        let err = find("nope").unwrap_err();
        assert!(err.contains("nope"), "{err}");
        for e in ALL {
            assert!(err.contains(e.name), "{err}");
        }
    }

    #[test]
    fn names_are_unique() {
        for (i, a) in ALL.iter().enumerate() {
            for b in &ALL[i + 1..] {
                assert_ne!(a.name, b.name);
            }
        }
    }
}
