//! Numbers and byte strings in one run of bytes, for `Host::editing`.

/// `numbers` and `items` as one.
#[must_use]
pub fn pack(numbers: &[f64], items: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend((numbers.len() as u32).to_le_bytes());
    for n in numbers {
        out.extend(n.to_le_bytes());
    }
    for item in items {
        out.extend((item.len() as u32).to_le_bytes());
        out.extend_from_slice(item);
    }
    out
}

/// What [`pack`] was given; empty for bytes it did not make.
#[must_use]
pub fn unpack(mut bytes: &[u8]) -> (Vec<f64>, Vec<&[u8]>) {
    fn take<'a>(from: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
        let (head, tail) = from.split_at_checked(n)?;
        *from = tail;
        Some(head)
    }
    fn length(from: &mut &[u8]) -> Option<usize> {
        Some(u32::from_le_bytes(take(from, 4)?.try_into().ok()?) as usize)
    }
    let (mut numbers, mut items) = (Vec::new(), Vec::new());
    for _ in 0..length(&mut bytes).unwrap_or(0) {
        let Some(n) = take(&mut bytes, 8).and_then(|b| b.try_into().ok()) else {
            break;
        };
        numbers.push(f64::from_le_bytes(n));
    }
    while let Some(item) = length(&mut bytes).and_then(|n| take(&mut bytes, n)) {
        items.push(item);
    }
    (numbers, items)
}
