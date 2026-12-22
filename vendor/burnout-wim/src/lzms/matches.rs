//! Match sources, delayed repeat queues and delta recurrence.

use super::Error;

#[derive(Clone, Copy, Debug)]
pub(super) enum Source<T> {
    Explicit(T),
    Repeat(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DeltaOffset {
    pub(super) power: u32,
    pub(super) raw: u32,
}

pub(super) enum MatchOffset {
    Lz(u32),
    Delta(DeltaOffset),
}

impl MatchOffset {
    pub(super) fn copy(self, output: &mut [u8], pos: usize, length: usize) -> Result<usize, Error> {
        match self {
            Self::Lz(offset) => crate::lz77::copy_match(output, pos, offset as usize, length)
                .map_err(|_| Error::Corrupt),
            Self::Delta(offset) => offset.copy_match(output, pos, length),
        }
    }
}

/// The fourth slot retains an overflow entry. A source used by the
/// previous item is excluded from repetition until the next item.
struct Recent<T>([T; 4]);

impl<T: Copy> Recent<T> {
    fn resolve(&mut self, source: Source<T>, delayed: bool) -> T {
        let (value, index) = match source {
            Source::Explicit(value) => (value, 3),
            Source::Repeat(index) => {
                let actual = index + usize::from(delayed);
                let value = self.0[actual];
                self.0[actual] = self.0[index];
                (value, index)
            }
        };
        self.0.copy_within(..index, 1);
        self.0[0] = value;
        value
    }

    #[cfg(test)]
    fn peek(&self, index: usize, delayed: bool) -> T {
        self.0[index + usize::from(delayed)]
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ItemKind {
    Literal,
    Lz,
    Delta,
}

pub(super) struct DecoderQueues {
    lz: Recent<u32>,
    delta: Recent<DeltaOffset>,
    previous: ItemKind,
}

impl DecoderQueues {
    pub(super) fn new() -> Self {
        Self {
            lz: Recent([1, 2, 3, 4]),
            delta: Recent([1, 2, 3, 4].map(|raw| DeltaOffset { power: 0, raw })),
            previous: ItemKind::Literal,
        }
    }

    pub(super) fn literal(&mut self) {
        self.previous = ItemKind::Literal;
    }

    #[cfg(test)]
    pub(super) fn peek_lz(&self, index: usize) -> u32 {
        self.lz.peek(index, self.previous == ItemKind::Lz)
    }

    #[cfg(test)]
    pub(super) fn peek_delta(&self, index: usize) -> DeltaOffset {
        self.delta.peek(index, self.previous == ItemKind::Delta)
    }

    pub(super) fn lz(&mut self, source: Source<u32>) -> u32 {
        let offset = self.lz.resolve(source, self.previous == ItemKind::Lz);
        self.previous = ItemKind::Lz;
        offset
    }

    pub(super) fn delta(&mut self, source: Source<DeltaOffset>) -> DeltaOffset {
        let offset = self.delta.resolve(source, self.previous == ItemKind::Delta);
        self.previous = ItemKind::Delta;
        offset
    }
}

/// Validated byte distances for the delta recurrence, shared by the
/// compressor's match finder and the decompressor's overlapping copy.
pub(super) struct DeltaStride {
    offset: usize,
    span: usize,
    pub(super) reach: usize,
}

impl DeltaStride {
    pub(super) fn predict(&self, data: &[u8], pos: usize) -> u8 {
        data[pos - self.offset]
            .wrapping_add(data[pos - self.span])
            .wrapping_sub(data[pos - self.reach])
    }
}

impl DeltaOffset {
    pub(super) fn stride(self) -> Option<DeltaStride> {
        let span = 1u32.checked_shl(self.power)?;
        let offset = self.raw.checked_mul(span)?;
        let reach = offset.checked_add(span)?;
        Some(DeltaStride {
            offset: offset as usize,
            span: span as usize,
            reach: reach as usize,
        })
    }

    /// A[i] = B[i] + C[i] - D[i], byte-at-a-time because sequences
    /// may overlap the bytes being written.
    pub(super) fn copy_match(
        self,
        output: &mut [u8],
        pos: usize,
        length: usize,
    ) -> Result<usize, Error> {
        let stride = self.stride().ok_or(Error::Corrupt)?;
        if stride.reach > pos || length > output.len() - pos {
            return Err(Error::Corrupt);
        }
        let end = pos + length;
        for k in pos..end {
            output[k] = stride.predict(output, k);
        }
        Ok(end)
    }
}
