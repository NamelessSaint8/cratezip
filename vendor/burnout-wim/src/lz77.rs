//! Bounds and overlap copying shared by the WIM LZ77 decoders.

#[derive(Debug)]
pub(crate) enum MatchError {
    Offset { offset: usize, position: usize },
    Length,
}

impl MatchError {
    pub(crate) fn describe(self, codec: &str, limit: &str) -> String {
        match self {
            Self::Offset { offset, position } => {
                format!("an {codec} match reaches {offset} bytes back from byte {position}")
            }
            Self::Length => format!("an {codec} match goes past the end of {limit}"),
        }
    }
}

#[inline]
pub(crate) fn copy_match(
    out: &mut [u8],
    pos: usize,
    offset: usize,
    length: usize,
) -> Result<usize, MatchError> {
    if offset == 0 || offset > pos {
        return Err(MatchError::Offset {
            offset,
            position: pos,
        });
    }
    let end = pos
        .checked_add(length)
        .filter(|&end| end <= out.len())
        .ok_or(MatchError::Length)?;
    let mut copied = offset.min(length);
    out.copy_within(pos - offset..pos - offset + copied, pos);
    // Overlapping matches repeat the decoded prefix. Double the available
    // bytes with bounded bulk copies instead of copying one byte at a time.
    while copied < length {
        let count = copied.min(length - copied);
        out.copy_within(pos..pos + count, pos + copied);
        copied += count;
    }
    Ok(end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_matches_repeat_the_decoded_prefix() {
        let mut bytes = vec![0; 260];
        bytes[..3].copy_from_slice(b"abc");
        assert_eq!(copy_match(&mut bytes, 3, 3, 257).unwrap(), 260);
        assert!(bytes
            .iter()
            .copied()
            .zip(b"abc".iter().copied().cycle())
            .all(|(actual, expected)| actual == expected));
        assert_eq!(copy_match(&mut bytes, 260, 1, 0).unwrap(), 260);
    }

    #[test]
    fn checks_bounds_before_copying() {
        let mut bytes = *b"abcd....";
        for (offset, length) in [(0, 1), (5, 1), (1, 5)] {
            assert!(copy_match(&mut bytes, 4, offset, length).is_err());
            assert_eq!(&bytes, b"abcd....");
        }
        assert_eq!(copy_match(&mut bytes, 4, 4, 2).unwrap(), 6);
        assert_eq!(copy_match(&mut bytes, 6, 1, 2).unwrap(), 8);
        assert_eq!(&bytes, b"abcdabbb");
    }
}
