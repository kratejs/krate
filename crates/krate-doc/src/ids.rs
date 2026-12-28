//! Sets of nodes. Their ids are numbers that no page chooses, so that they need no
//! hash that is hard to guess.

use std::collections::HashSet;
use std::hash::{BuildHasherDefault, Hasher};

use blitz_dom::NodeId;

pub type NodeSet = HashSet<NodeId, BuildHasherDefault<IdHasher>>;

#[derive(Default)]
pub struct IdHasher(u64);

impl Hasher for IdHasher {
    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.write_u64(u64::from(*byte));
        }
    }

    fn write_u64(&mut self, id: u64) {
        // The table looks at the lowest and at the highest bits.
        let wide = u128::from(self.0 ^ id) * 0x9e37_79b9_7f4a_7c15;
        self.0 = (wide as u64) ^ (wide >> 64) as u64;
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ids count up from one, with the version above: they have to spread.
    #[test]
    fn ids_spread() {
        let of = |id: u64| {
            let mut hasher = IdHasher::default();
            hasher.write_u64(id);
            hasher.finish()
        };
        for step in [1, 1 << 32] {
            let (mut low, mut high) = (HashSet::new(), HashSet::new());
            for n in 0..1024 {
                low.insert(of((1 << 32) + n * step) % 1024);
                high.insert(of((1 << 32) + n * step) >> 57);
            }
            assert!(
                low.len() > 512 && high.len() > 100,
                "{step}: {} {}",
                low.len(),
                high.len()
            );
        }
    }
}
