//! The difference between two versions of a file, after bsdiff of Colin
//! Percival: long matches that are only nearly equal are stored as the
//! difference of their bytes, which is mostly zeros where code has moved.

use std::io::Write;

/// Stands for no suffix.
const NONE: u32 = u32::MAX;

/// The start of every suffix of a text in the order of the suffixes, by induced
/// sorting. The time and the memory grow with the length and nothing else.
fn suffixes<T: Copy + Into<u32> + Ord>(s: &[T], highest: usize) -> Vec<u32> {
    let n = s.len();
    match n {
        0 => return Vec::new(),
        1 => return vec![0],
        _ => {}
    }
    let at = |i: usize| -> usize { s[i].into() as usize };
    // A suffix is small when the one after it is larger.
    let mut small = vec![false; n];
    for i in (0..n - 1).rev() {
        small[i] = if s[i] == s[i + 1] {
            small[i + 1]
        } else {
            s[i] < s[i + 1]
        };
    }
    // Where the large and the small suffixes of each first letter begin.
    let (mut large_at, mut small_at) = (vec![0u32; highest + 2], vec![0u32; highest + 1]);
    for (i, small) in small.iter().enumerate() {
        if *small {
            large_at[at(i) + 1] += 1;
        } else {
            small_at[at(i)] += 1;
        }
    }
    for i in 0..=highest {
        small_at[i] += large_at[i];
        large_at[i + 1] += small_at[i];
    }

    let induce = |order: &mut Vec<u32>, first: &[u32]| {
        order.fill(NONE);
        let mut free = small_at.clone();
        for i in first {
            let slot = &mut free[at(*i as usize)];
            order[*slot as usize] = *i;
            *slot += 1;
        }
        let mut free = large_at.clone();
        let slot = &mut free[at(n - 1)];
        order[*slot as usize] = (n - 1) as u32;
        *slot += 1;
        for i in 0..n {
            let v = order[i];
            if v != NONE && v > 0 && !small[v as usize - 1] {
                let slot = &mut free[at(v as usize - 1)];
                order[*slot as usize] = v - 1;
                *slot += 1;
            }
        }
        let mut free = large_at.clone();
        for i in (0..n).rev() {
            let v = order[i];
            if v != NONE && v > 0 && small[v as usize - 1] {
                let slot = &mut free[at(v as usize - 1) + 1];
                *slot -= 1;
                order[*slot as usize] = v - 1;
            }
        }
    };

    // The small suffixes that follow a large one decide the order of all.
    let starts: Vec<u32> = (1..n)
        .filter(|i| !small[i - 1] && small[*i])
        .map(|i| i as u32)
        .collect();
    let mut order = vec![NONE; n];
    induce(&mut order, &starts);
    if starts.is_empty() {
        return order;
    }
    let mut number = vec![NONE; n];
    for (i, start) in starts.iter().enumerate() {
        number[*start as usize] = i as u32;
    }
    let mut sorted: Vec<u32> = order
        .iter()
        .copied()
        .filter(|v| number[*v as usize] != NONE)
        .collect();
    let end = |start: u32| {
        let next = starts.get(number[start as usize] as usize + 1);
        next.map_or(n, |e| *e as usize)
    };
    let mut names = vec![0u32; starts.len()];
    let mut name = 0;
    for pair in sorted.windows(2) {
        let (a, b) = (pair[0] as usize, pair[1] as usize);
        let (a_end, b_end) = (end(pair[0]), end(pair[1]));
        // With the letter behind each part, which the last one does not have.
        let same = a_end - a == b_end - b && a_end < n && b_end < n && s[a..=a_end] == s[b..=b_end];
        name += u32::from(!same);
        names[number[b] as usize] = name;
    }
    let inner = suffixes(&names, name as usize);
    for (to, i) in sorted.iter_mut().zip(inner) {
        *to = starts[i as usize];
    }
    induce(&mut order, &sorted);
    order
}

fn same(a: &[u8], b: &[u8]) -> usize {
    a.iter().zip(b).take_while(|(a, b)| a == b).count()
}

/// The longest beginning of `new` that is in the old file: its length and its
/// place.
fn longest(order: &[u32], old: &[u8], new: &[u8]) -> (usize, usize) {
    let after = order.partition_point(|i| old[*i as usize..] < *new);
    let near = [after.checked_sub(1), Some(after)];
    let near = near.into_iter().flatten().filter_map(|i| order.get(i));
    near.map(|i| (same(&old[*i as usize..], new), *i as usize))
        .max_by_key(|(length, _)| *length)
        .unwrap_or_default()
}

#[derive(Default)]
struct Streams {
    control: Vec<u8>,
    diff: Vec<u8>,
    extra: Vec<u8>,
}

fn varint(mut n: u64, out: &mut Vec<u8>) {
    while n > 0x7f {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

fn signed(n: i64, out: &mut Vec<u8>) {
    varint(((n << 1) ^ (n >> 63)).cast_unsigned(), out);
}

/// The best length for a match that goes on from its beginning: as long as more
/// than half of its bytes are equal.
fn reach(equal: impl Iterator<Item = bool>) -> usize {
    let (mut score, mut best, mut length) = (0i64, 0i64, 0);
    for (i, equal) in equal.enumerate() {
        score += if equal { 1 } else { -1 };
        if score > best {
            (best, length) = (score, i + 1);
        }
    }
    length
}

fn streams(old: &[u8], new: &[u8]) -> Streams {
    let mut out = Streams::default();
    let order = suffixes(old, 255);
    // Whether a byte is equal when the last match simply goes on.
    let goes_on = |i: usize, shift: i64| {
        let from = usize::try_from(i as i64 + shift).ok();
        from.and_then(|f| old.get(f)) == Some(&new[i])
    };
    let (mut scan, mut length, mut place) = (0, 0, 0);
    let (mut last_scan, mut last_place, mut shift) = (0, 0, 0i64);
    while scan < new.len() {
        let mut score = 0;
        scan += length;
        let mut counted = scan;
        while scan < new.len() {
            (length, place) = longest(&order, old, &new[scan..]);
            while counted < scan + length {
                score += usize::from(goes_on(counted, shift));
                counted += 1;
            }
            if (length == score && length != 0) || length > score + 8 {
                break;
            }
            score -= usize::from(goes_on(scan, shift));
            scan += 1;
        }
        if length == score && scan < new.len() {
            continue;
        }
        let ahead = old[last_place..].iter().zip(&new[last_scan..scan]);
        let mut ahead = reach(ahead.map(|(a, b)| a == b));
        let mut back = 0;
        if scan < new.len() {
            let before = old[..place].iter().rev();
            let before = before.zip(new[last_scan..scan].iter().rev());
            back = reach(before.map(|(a, b)| a == b));
        }
        if last_scan + ahead > scan - back {
            // Both matches want the bytes between. Each gets those it has right.
            let overlap = last_scan + ahead - (scan - back);
            let (mut score, mut best, mut split) = (0i64, 0i64, 0);
            for i in 0..overlap {
                let (a, b) = (ahead - overlap + i, i);
                score += i64::from(new[last_scan + a] == old[last_place + a]);
                score -= i64::from(new[scan - back + b] == old[place - back + b]);
                if score > best {
                    (best, split) = (score, i + 1);
                }
            }
            ahead = ahead + split - overlap;
            back -= split;
        }
        let pairs = new[last_scan..][..ahead].iter().zip(&old[last_place..]);
        out.diff.extend(pairs.map(|(n, o)| n.wrapping_sub(*o)));
        let extra = &new[last_scan + ahead..scan - back];
        out.extra.extend_from_slice(extra);
        signed(ahead as i64, &mut out.control);
        signed(extra.len() as i64, &mut out.control);
        let jump = (place as i64 - back as i64) - (last_place + ahead) as i64;
        signed(jump, &mut out.control);
        last_scan = scan - back;
        last_place = place - back;
        shift = place as i64 - scan as i64;
    }
    out
}

pub(crate) fn deflate(data: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut out = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
    out.write_all(data)?;
    out.finish()
}

/// What turns `old` into `new`, as `patch::apply_diff` reads it.
pub(crate) fn diff(old: &[u8], new: &[u8]) -> std::io::Result<Vec<u8>> {
    let s = streams(old, new);
    let mut raw = Vec::new();
    for part in [&s.control, &s.diff, &s.extra] {
        varint(part.len() as u64, &mut raw);
    }
    for part in [s.control, s.diff, s.extra] {
        raw.extend(part);
    }
    deflate(&raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::patch::apply_diff;

    /// Numbers that are the same every time.
    fn random(seed: &mut u64) -> usize {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        (*seed >> 8) as usize
    }

    #[test]
    fn suffixes_are_in_order() {
        let mut seed = 7;
        for (length, letters) in [
            (0, 1),
            (1, 1),
            (2, 1),
            (50, 1),
            (300, 2),
            (300, 4),
            (999, 256),
        ] {
            for _ in 0..20 {
                let text: Vec<u8> = (0..length)
                    .map(|_| (random(&mut seed) % letters) as u8)
                    .collect();
                let mut want: Vec<u32> = (0..length as u32).collect();
                want.sort_by_key(|i| &text[*i as usize..]);
                assert_eq!(suffixes(&text, 255), want, "{text:?}");
            }
        }
        assert_eq!(
            suffixes(b"mississippi", 255),
            [10, 7, 4, 1, 0, 9, 8, 6, 3, 5, 2]
        );
    }

    #[test]
    fn the_old_file_and_the_difference_make_the_new_one() {
        let mut seed = 42;
        for round in 0..60 {
            let letters = [2, 256][round % 2];
            let old: Vec<u8> = (0..random(&mut seed) % 5000)
                .map(|_| (random(&mut seed) % letters) as u8)
                .collect();
            let mut new = old.clone();
            for _ in 0..round / 4 {
                let at = random(&mut seed) % (new.len() + 1);
                let end = (at + random(&mut seed) % 200).min(new.len());
                match random(&mut seed) % 4 {
                    0 => drop(new.drain(at..end)),
                    1 => new.splice(at..at, vec![round as u8; 30]).for_each(drop),
                    2 => new[at..end].iter_mut().step_by(9).for_each(|b| *b ^= 1),
                    _ => new.rotate_left(at),
                }
            }
            for (a, b) in [(&old, &new), (&new, &old), (&old, &Vec::new())] {
                let made = diff(a, b).expect("a difference");
                let made = apply_diff(a, &made, b.len() as u64);
                assert!(made.as_ref() == Ok(b), "round {round}");
            }
        }
        let made = diff(b"", b"new").expect("a difference");
        assert_eq!(apply_diff(b"", &made, 3).as_deref(), Ok(&b"new"[..]));
    }

    #[test]
    fn code_that_moved_costs_little() {
        let mut seed = 3;
        let old: Vec<u8> = (0..200_000).map(|_| random(&mut seed) as u8).collect();
        let mut new = old.clone();
        new.splice(1000..1000, *b"some new code").for_each(drop);
        // Addresses behind it are other ones now.
        new[2000..]
            .iter_mut()
            .step_by(64)
            .for_each(|b| *b = b.wrapping_add(13));
        let made = diff(&old, &new).expect("a difference").len();
        assert!(made < 4000, "{made}");
    }
}
