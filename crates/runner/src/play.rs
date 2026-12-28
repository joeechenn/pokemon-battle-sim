//! Plays one match headlessly and collects its stats.
//!
//! The loop is the same as `replay::record` minus the per-tick state hash and
//! the stored intents, which a batch of thousands of matches doesn't need.
//! Everything here is integer math, so a match plays identically on any
//! machine and with any number of threads.

use crate::registry;
use sim_core::data::{self, MoveId, SpeciesId};
use sim_core::event::Event;
use sim_core::rng::Rng;
use sim_core::state::{Intent, Outcome, State};
use sim_core::step::step;

/// Move slots per species. `play` copies a species' move list into an array
/// of this length, so it stops compiling if the data schema changes size.
pub const MOVE_SLOTS: usize = 2;

/// XORed into the match seed before deriving controller seeds, so controller
/// randomness doesn't start from the same RNG sequence as the match itself.
const CONTROLLER_SEED_SALT: u64 = 0x5EED_C0DE_0000_0001;

/// Who plays one fighter: a registry controller and its seed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seat {
    /// Index into `registry::ALL`.
    pub controller: usize,
    pub seed: u64,
}

/// Everything needed to reproduce one match exactly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MatchSpec {
    /// `seats[i]` drives fighter `i`.
    pub seats: [Seat; 2],
    /// `species[i]` is fighter `i`'s species.
    pub species: [SpeciesId; 2],
    /// Seed of the match's own RNG.
    pub seed: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MoveStats {
    /// Times the move was started (windup began).
    pub casts: u32,
    pub hits: u32,
    /// HP removed in total.
    pub damage: i64,
}

impl MoveStats {
    pub fn add(&mut self, other: MoveStats) {
        self.casts += other.casts;
        self.hits += other.hits;
        self.damage += other.damage;
    }
}

/// One fighter's end-of-match numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SideResult {
    pub hp: i32,
    pub max_hp: i32,
    /// Indexed by move slot.
    pub moves: [MoveStats; MOVE_SLOTS],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MatchResult {
    pub outcome: Outcome,
    /// Ticks played; the match length.
    pub ticks: u32,
    /// `sides[i]` is fighter `i`.
    pub sides: [SideResult; 2],
}

/// Controller seeds for fighter 0 and fighter 1 of the match seeded
/// `match_seed`.
///
/// Two consecutive outputs of one RNG, so they always differ from each other,
/// and a different match seed gives an unrelated pair.
pub fn controller_seeds(match_seed: u64) -> [u64; 2] {
    let mut rng = Rng::new(match_seed ^ CONTROLLER_SEED_SALT);
    [rng.next_u64(), rng.next_u64()]
}

/// Plays the match in `spec` to the end.
pub fn play(spec: &MatchSpec) -> MatchResult {
    let mut controllers = spec
        .seats
        .map(|seat| registry::make(seat.controller, seat.seed));
    let move_lists: [[MoveId; MOVE_SLOTS]; 2] = spec.species.map(|s| data::species(s).moves);
    let mut moves = [[MoveStats::default(); MOVE_SLOTS]; 2];

    let mut state = State::new(spec.seed, spec.species);
    // The match timer guarantees this ends.
    while state.outcome.is_none() {
        let intents: [Intent; 2] = [
            controllers[0].intent(&state, 0),
            controllers[1].intent(&state, 1),
        ];
        for event in step(&mut state, intents) {
            match event {
                Event::MoveStarted { fighter, move_id } => {
                    let f = usize::from(fighter);
                    moves[f][slot_of(&move_lists[f], move_id)].casts += 1;
                }
                Event::Hit {
                    attacker,
                    move_id,
                    damage,
                    ..
                } => {
                    let f = usize::from(attacker);
                    let stats = &mut moves[f][slot_of(&move_lists[f], move_id)];
                    stats.hits += 1;
                    stats.damage += i64::from(damage);
                }
                _ => {}
            }
        }
    }

    let side = |i: usize| SideResult {
        hp: state.fighters[i].hp,
        max_hp: state.fighters[i].max_hp,
        moves: moves[i],
    };
    MatchResult {
        outcome: state
            .outcome
            .expect("loop exits only once the match is decided"),
        ticks: state.tick,
        sides: [side(0), side(1)],
    }
}

/// Which slot of `moves` holds `move_id`. Events only name moves the fighter
/// owns, so a miss is a bug.
fn slot_of(moves: &[MoveId; MOVE_SLOTS], move_id: MoveId) -> usize {
    moves
        .iter()
        .position(|&m| m == move_id)
        .expect("event names a move the fighter doesn't have")
}

#[cfg(test)]
mod tests {
    use super::*;
    use sim_core::data::{BLASTOISE, PIKACHU};

    fn spec(c0: &str, c1: &str, seed: u64) -> MatchSpec {
        let [s0, s1] = controller_seeds(seed);
        MatchSpec {
            seats: [
                Seat {
                    controller: registry::find(c0).unwrap(),
                    seed: s0,
                },
                Seat {
                    controller: registry::find(c1).unwrap(),
                    seed: s1,
                },
            ],
            species: [PIKACHU, BLASTOISE],
            seed,
        }
    }

    #[test]
    fn controller_seeds_differ_per_side_and_per_match() {
        for seed in 0..100 {
            let [a, b] = controller_seeds(seed);
            assert_ne!(a, b);
            assert_ne!(controller_seeds(seed), controller_seeds(seed + 1));
        }
    }

    #[test]
    fn same_spec_plays_the_same_match() {
        let s = spec("rush", "random", 3);
        assert_eq!(play(&s), play(&s));
    }

    #[test]
    fn idle_mirror_times_out_as_a_draw() {
        let r = play(&spec("idle", "idle", 1));
        assert_eq!(r.outcome, Outcome::Draw);
        assert_eq!(r.ticks, sim_core::step::MATCH_TICKS);
        assert_eq!(r.sides[0].moves, [MoveStats::default(); MOVE_SLOTS]);
    }

    #[test]
    fn hits_and_damage_are_counted() {
        let r = play(&spec("rush", "idle", 5));
        let dealt: i64 = r.sides[0].moves.iter().map(|m| m.damage).sum();
        let hits: u32 = r.sides[0].moves.iter().map(|m| m.hits).sum();
        let casts: u32 = r.sides[0].moves.iter().map(|m| m.casts).sum();
        assert!(hits > 0 && hits <= casts, "hits {hits}, casts {casts}");
        // Damage counts the full hit, but HP stops at 0, so a knockout blow
        // can count for more than the HP it removed.
        let lost = i64::from(r.sides[1].max_hp - r.sides[1].hp);
        if r.sides[1].hp > 0 {
            assert_eq!(dealt, lost);
        } else {
            assert!(dealt >= lost);
        }
    }
}
