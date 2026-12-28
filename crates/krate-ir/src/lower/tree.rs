//! React's tree ids, which `useId` derives its ids from.
//!
//! React's server renderer (Fizz) gives every position in the element tree
//! an id: the root is empty, an array of N children forks it into N slots
//! (`pushTreeContext`), and a component that called `useId` forks its
//! output once more (one child, slot 0). The id is the slot path packed
//! into an integer with a leading 1 bit, written in base 32; once it would
//! need more than 30 bits, whole base-32 digits of it move to an overflow
//! string. React's client computes the same ids while hydrating, so the
//! server's ids must follow this exactly.

/// A position in the tree: React's `{ id, overflow }` tree context.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TreeContext {
    /// The slot path with a leading 1 bit.
    id: u32,
    overflow: String,
}

impl Default for TreeContext {
    /// The root (React's `emptyTreeContext`).
    fn default() -> Self {
        TreeContext {
            id: 1,
            overflow: String::new(),
        }
    }
}

/// `32 - Math.clz32(n)`.
fn bit_length(n: u32) -> u32 {
    32 - n.leading_zeros()
}

/// `n.toString(32)` for a non-negative integer.
fn base32(mut n: u32) -> String {
    const DIGITS: &[u8; 32] = b"0123456789abcdefghijklmnopqrstuv";
    if n == 0 {
        return "0".into();
    }
    let mut out = Vec::new();
    while n > 0 {
        out.push(DIGITS[(n % 32) as usize]);
        n /= 32;
    }
    out.reverse();
    String::from_utf8(out).expect("ascii digits")
}

impl TreeContext {
    /// The context of child `index` of `total` (`pushTreeContext`).
    pub(crate) fn push(&self, total: usize, index: usize) -> TreeContext {
        // Arrays this long cannot be rendered at build time anyway.
        let total = u32::try_from(total).unwrap_or(u32::MAX >> 2);
        let slot = u32::try_from(index + 1).unwrap_or(total);
        let base_length = bit_length(self.id) - 1;
        let base_id = self.id & !(1 << base_length);
        let length = bit_length(total) + base_length;
        if length > 30 {
            let overflow_bits = base_length - base_length % 5;
            let new_overflow = base32(base_id & ((1 << overflow_bits) - 1));
            let rest_id = base_id >> overflow_bits;
            let rest_length = base_length - overflow_bits;
            let rest_total = bit_length(total) + rest_length;
            TreeContext {
                id: (1 << rest_total) | (slot << rest_length) | rest_id,
                overflow: new_overflow + &self.overflow,
            }
        } else {
            TreeContext {
                id: (1 << length) | (slot << base_length) | base_id,
                overflow: self.overflow.clone(),
            }
        }
    }

    /// The tree id `useId` formats (`getTreeId`).
    pub(crate) fn tree_id(&self) -> String {
        let id = self.id & !(1 << (bit_length(self.id) - 1));
        base32(id) + &self.overflow
    }
}

/// The id React's server renderer returns from the `local`-th `useId`
/// call of a component at `tree` (no identifier prefix).
pub(crate) fn server_id(tree: &TreeContext, local: u32) -> String {
    let mut id = format!("_R_{}", tree.tree_id());
    if local > 0 {
        id.push('H');
        id.push_str(&base32(local));
    }
    id.push('_');
    id
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_and_forks() {
        let root = TreeContext::default();
        // Values checked against React's pushTreeContext and useId.
        assert_eq!(server_id(&root, 0), "_R_0_");
        assert_eq!(server_id(&root, 1), "_R_0H1_");
        // Two children: slots 1 and 2 in two bits.
        assert_eq!(root.push(2, 0).tree_id(), "1");
        assert_eq!(root.push(2, 1).tree_id(), "2");
        // A component with an id forks once: one more bit.
        assert_eq!(root.push(2, 0).push(1, 0).tree_id(), "5");
        assert_eq!(server_id(&root.push(3, 2).push(1, 0), 33), "_R_7H11_");
    }

    #[test]
    fn deep_trees_overflow() {
        let mut t = TreeContext::default();
        for i in 0..12 {
            t = t.push(5, i % 5);
        }
        assert_eq!(t.id, 81);
        assert_eq!(t.overflow, "m6hm6h");
        assert_eq!(t.tree_id(), "hm6hm6h");
    }
}
