//! Interest management: which other players in a channel one client is shown.
//!
//! By default ([world] view = 150) a client is shown everyone in its channel (channels hold at
//! most 70 players, the stage 150). A smaller `view` shows each client only the nearest `max`
//! others, a safety valve for weaker clients. A shown player stays shown while among the nearest
//! `max + slack`, so players at the edge of view do not flicker in and out as they move.

use std::collections::HashSet;

use crate::store::Vec3;

/// Squared ground distance, in i128 as in world::within; unknown positions sort last.
fn distance(a: Option<Vec3>, b: Option<Vec3>) -> i128 {
    match (a, b) {
        (Some(a), Some(b)) => {
            let d = |x: i32, y: i32| i128::from(x) - i128::from(y);
            let (dx, dz) = (d(a.0, b.0), d(a.2, b.2));
            dx * dx + dz * dz
        }
        _ => i128::MAX,
    }
}

/// The players a viewer at `me` should be shown, given who it is shown now and everyone else
/// in the channel (id, position).
pub fn choose(
    me: Option<Vec3>,
    shown: &HashSet<u32>,
    others: &[(u32, Option<Vec3>)],
    max: usize,
    slack: usize,
) -> HashSet<u32> {
    if others.len() <= max {
        return others.iter().map(|(id, _)| *id).collect();
    }
    let mut ranked: Vec<(i128, u32)> = others
        .iter()
        .map(|(id, p)| (distance(me, *p), *id))
        .collect();
    ranked.sort_unstable();
    // Keep the shown ones still within reach, then fill up with the nearest.
    let mut out: HashSet<u32> = ranked
        .iter()
        .take(max + slack)
        .filter(|(_, id)| shown.contains(id))
        .take(max)
        .map(|(_, id)| *id)
        .collect();
    for (_, id) in &ranked {
        if out.len() >= max {
            break;
        }
        out.insert(*id);
    }
    out
}
