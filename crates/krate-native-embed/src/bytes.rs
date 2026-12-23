//! Numbers in the headers of programs.

use std::ops::Range;

/// A file whose headers do not say what they should.
pub fn damaged(what: &str) -> String {
    format!("the program is damaged or of an unknown kind: {what}")
}

fn part(data: &[u8], range: Range<usize>) -> Result<&[u8], String> {
    data.get(range)
        .ok_or_else(|| damaged("a header ends too early"))
}

macro_rules! numbers {
    ($($get:ident $put:ident $t:ty;)*) => {$(
        pub fn $get(data: &[u8], at: usize) -> Result<$t, String> {
            const N: usize = size_of::<$t>();
            let bytes = part(data, at..at.saturating_add(N))?;
            Ok(<$t>::from_le_bytes(bytes.try_into().map_err(|_| damaged("a number"))?))
        }

        #[allow(dead_code)]
        pub fn $put(data: &mut [u8], at: usize, n: $t) -> Result<(), String> {
            const N: usize = size_of::<$t>();
            let bytes = data.get_mut(at..at.saturating_add(N));
            bytes.ok_or_else(|| damaged("a header ends too early"))?.copy_from_slice(&n.to_le_bytes());
            Ok(())
        }
    )*};
}

numbers! {
    get16 put16 u16;
    get32 put32 u32;
    get64 put64 u64;
}

/// Fills up with zeros to a multiple of `to`.
pub fn pad(data: &mut Vec<u8>, to: usize) {
    data.resize(data.len().next_multiple_of(to), 0);
}

/// An offset in a header with 32 bits.
pub fn small(n: usize) -> Result<u32, String> {
    u32::try_from(n).map_err(|_| "the app is larger than 4 GB".to_owned())
}
