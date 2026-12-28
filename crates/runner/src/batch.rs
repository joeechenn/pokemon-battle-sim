//! Builds the list of matches for a round-robin, plays them in parallel, and
//! sums up the results.
//!
//! Every pair of controllers meets, mirrors included (a controller against
//! itself). A pairing plays `2 * matches` games: in the first half the row
//! controller is fighter 0, in the second half the sides swap, so each
//! controller plays each species equally often.

use crate::play::{self, MOVE_SLOTS, MatchResult, MatchSpec, MoveStats, Seat};
use rayon::prelude::*;
use sim_core::data::SpeciesId;
use sim_core::state::Outcome;
use std::collections::BTreeMap;

/// One match to play, and where its result belongs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Job {
    /// Index into `Plan::pairings`.
    pub pairing: usize,
    /// Which fighter (0 or 1) the pairing's row controller plays.
    pub row_slot: usize,
    pub spec: MatchSpec,
}

/// Everything a run will play, in a fixed order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// Registry ids of the controllers taking part, in the order given.
    pub controllers: Vec<usize>,
    pub species: [SpeciesId; 2],
    /// `(row, column)` as positions into `controllers`, with `row <= column`.
    pub pairings: Vec<(usize, usize)>,
    pub jobs: Vec<Job>,
}

/// The round-robin for `controllers` (registry ids), with `matches` games
/// per side assignment. Match `k` of a pairing uses seed `base_seed + k`.
pub fn plan(controllers: &[usize], species: [SpeciesId; 2], matches: u32, base_seed: u64) -> Plan {
    let mut pairings = Vec::new();
    for row in 0..controllers.len() {
        for col in row..controllers.len() {
            pairings.push((row, col));
        }
    }

    let mut jobs = Vec::new();
    for (pairing, &(row, col)) in pairings.iter().enumerate() {
        for k in 0..2 * matches {
            let row_slot = if k < matches { 0 } else { 1 };
            let mut ids = [controllers[row], controllers[col]];
            if row_slot == 1 {
                ids.swap(0, 1);
            }
            // Wrapping, so a huge `--seed` can't overflow.
            let seed = base_seed.wrapping_add(u64::from(k));
            let seeds = play::controller_seeds(seed);
            let seats = [0, 1].map(|i| Seat {
                controller: ids[i],
                seed: seeds[i],
            });
            jobs.push(Job {
                pairing,
                row_slot,
                spec: MatchSpec {
                    seats,
                    species,
                    seed,
                },
            });
        }
    }

    Plan {
        controllers: controllers.to_vec(),
        species,
        pairings,
        jobs,
    }
}

/// Plays every job and returns the results in job order, plus the number of
/// threads used. `threads: None` uses every core.
///
/// `par_iter().map().collect()` keeps the input order no matter which thread
/// finished first, and each match only depends on its own spec, so the
/// results are identical for any thread count.
pub fn run(jobs: &[Job], threads: Option<usize>) -> Result<(Vec<MatchResult>, usize), String> {
    let mut builder = rayon::ThreadPoolBuilder::new();
    if let Some(n) = threads {
        builder = builder.num_threads(n);
    }
    let pool = builder.build().map_err(|e| e.to_string())?;
    let results = pool.install(|| jobs.par_iter().map(|job| play::play(&job.spec)).collect());
    Ok((results, pool.current_num_threads()))
}

/// One pairing's results, from the row controller's side.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Record {
    pub wins: u32,
    pub losses: u32,
    pub draws: u32,
    /// Sum of match lengths.
    pub ticks: u64,
}

impl Record {
    pub fn matches(&self) -> u32 {
        self.wins + self.losses + self.draws
    }

    fn add(&mut self, row_slot: usize, result: &MatchResult) {
        match result.outcome {
            Outcome::Winner(w) if usize::from(w) == row_slot => self.wins += 1,
            Outcome::Winner(_) => self.losses += 1,
            Outcome::Draw => self.draws += 1,
        }
        self.ticks += u64::from(result.ticks);
    }
}

/// `records[p]` is pairing `p`'s record.
pub fn records(plan: &Plan, results: &[MatchResult]) -> Vec<Record> {
    let mut records = vec![Record::default(); plan.pairings.len()];
    for (job, result) in plan.jobs.iter().zip(results) {
        records[job.pairing].add(job.row_slot, result);
    }
    records
}

/// How one controller used one move, over every match it played that
/// species.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MoveLine {
    /// Position in `Plan::controllers`.
    pub controller: usize,
    pub species: SpeciesId,
    pub slot: usize,
    pub stats: MoveStats,
    /// Matches this controller played as this species.
    pub matches: u32,
}

/// Move stats grouped by controller, species and slot, in that order.
pub fn move_lines(plan: &Plan, results: &[MatchResult]) -> Vec<MoveLine> {
    // BTreeMap, not HashMap: it iterates in key order, so the table prints in
    // the same order every run.
    let mut totals: BTreeMap<(usize, u16, usize), (MoveStats, u32)> = BTreeMap::new();
    for (job, result) in plan.jobs.iter().zip(results) {
        let (row, col) = plan.pairings[job.pairing];
        // The controller in each fighter slot, as a position in `controllers`.
        let positions = if job.row_slot == 0 {
            [row, col]
        } else {
            [col, row]
        };
        for (fighter, side) in result.sides.iter().enumerate() {
            let species = job.spec.species[fighter];
            for slot in 0..MOVE_SLOTS {
                let entry = totals
                    .entry((positions[fighter], species.0, slot))
                    .or_default();
                entry.0.add(side.moves[slot]);
                entry.1 += 1;
            }
        }
    }
    totals
        .into_iter()
        .map(|((controller, species, slot), (stats, matches))| MoveLine {
            controller,
            species: SpeciesId(species),
            slot,
            stats,
            matches,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry;
    use sim_core::data::{BLASTOISE, PIKACHU};

    fn ids(names: &[&str]) -> Vec<usize> {
        names.iter().map(|n| registry::find(n).unwrap()).collect()
    }

    #[test]
    fn plan_covers_every_pair_once_including_mirrors() {
        let p = plan(
            &ids(&["idle", "rush", "random"]),
            [PIKACHU, BLASTOISE],
            3,
            0,
        );
        assert_eq!(
            p.pairings,
            vec![(0, 0), (0, 1), (0, 2), (1, 1), (1, 2), (2, 2)]
        );
        assert_eq!(p.jobs.len(), 6 * 2 * 3);
    }

    #[test]
    fn second_half_of_a_pairing_swaps_sides() {
        let c = ids(&["idle", "rush"]);
        let p = plan(&c, [PIKACHU, BLASTOISE], 2, 10);
        // Pairing 1 is idle (row) vs rush.
        let jobs: Vec<&Job> = p.jobs.iter().filter(|j| j.pairing == 1).collect();
        let controllers = |j: &Job| j.spec.seats.map(|s| s.controller);
        assert_eq!(controllers(jobs[0]), [c[0], c[1]]);
        assert_eq!(controllers(jobs[1]), [c[0], c[1]]);
        assert_eq!(controllers(jobs[2]), [c[1], c[0]]);
        assert_eq!(controllers(jobs[3]), [c[1], c[0]]);
        assert_eq!(
            jobs.iter().map(|j| j.row_slot).collect::<Vec<_>>(),
            [0, 0, 1, 1]
        );
        // Species stay with the fighter slot, so idle plays both.
        assert!(jobs.iter().all(|j| j.spec.species == [PIKACHU, BLASTOISE]));
        assert_eq!(
            jobs.iter().map(|j| j.spec.seed).collect::<Vec<_>>(),
            [10, 11, 12, 13]
        );
    }

    #[test]
    fn results_do_not_depend_on_thread_count() {
        let p = plan(&ids(&["rush", "random"]), [PIKACHU, BLASTOISE], 3, 7);
        let (one, n1) = run(&p.jobs, Some(1)).unwrap();
        let (four, n4) = run(&p.jobs, Some(4)).unwrap();
        assert_eq!((n1, n4), (1, 4));
        assert_eq!(one, four);
    }

    #[test]
    fn rush_beats_idle() {
        let p = plan(&ids(&["rush", "idle"]), [PIKACHU, BLASTOISE], 5, 0);
        let (results, _) = run(&p.jobs, Some(2)).unwrap();
        let r = records(&p, &results);
        // Pairing 1 is rush (row) vs idle.
        let rush_vs_idle = r[1];
        assert_eq!(rush_vs_idle.matches(), 10);
        assert!(rush_vs_idle.wins >= 8, "{rush_vs_idle:?}");
        // The idle mirror never deals damage, so it always times out level.
        assert_eq!(r[2].draws, 10);
    }

    #[test]
    fn move_lines_count_each_appearance() {
        let p = plan(&ids(&["rush", "idle"]), [PIKACHU, BLASTOISE], 2, 0);
        let (results, _) = run(&p.jobs, Some(1)).unwrap();
        let lines = move_lines(&p, &results);
        // 2 controllers x 2 species x 2 slots.
        assert_eq!(lines.len(), 8);
        // Rush plays the rush mirror (4 matches, both species) and 4 matches
        // against idle (2 as each species): 4 + 2 = 6 per species.
        let rush_pika = lines
            .iter()
            .find(|l| l.controller == 0 && l.species == PIKACHU && l.slot == 0)
            .unwrap();
        assert_eq!(rush_pika.matches, 6);
        // Idle never casts.
        assert!(
            lines
                .iter()
                .filter(|l| l.controller == 1)
                .all(|l| l.stats == MoveStats::default())
        );
    }
}
