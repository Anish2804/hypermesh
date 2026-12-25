//! The link rule: how a chain's messages turn into its current list of blocks.
//!
//! The indexer applies it to the tail of its topic to find where it stopped. Both sinks implement
//! the same rule on their own storage, and the tests compare them with this version.

use std::collections::BTreeMap;

use crate::proto::{BlockRef, ChainRecord, chain_record::Kind};

/// A block hash, Solana blockhash or Sui checkpoint digest.
pub type Hash = [u8; 32];

/// What a message did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applied {
    /// It extended the chain, possibly after removing blocks.
    Changed,
    /// It was already applied.
    Duplicate,
    /// It doesn't connect, so messages are missing. Nothing changed.
    Gap,
}

/// Number and hash of a validated reference.
pub fn parts(block: &BlockRef) -> (u64, Hash) {
    // `wire::decode` rejects other lengths.
    (block.number, block.hash[..].try_into().unwrap_or_default())
}

/// The blocks of one stream, newest last. Holds at most `window` of them.
#[derive(Debug, Clone, Default)]
pub struct Links {
    blocks: BTreeMap<u64, Hash>,
    window: usize,
    /// Whether the oldest block held is the first of the stream.
    whole: bool,
}

impl Links {
    /// Remembers `window` blocks.
    pub fn new(window: usize) -> Self {
        Self {
            blocks: BTreeMap::new(),
            window,
            whole: false,
        }
    }

    /// Newest block.
    pub fn tip(&self) -> Option<(u64, Hash)> {
        self.blocks.last_key_value().map(|(n, h)| (*n, *h))
    }

    /// Hash of a block held.
    pub fn get(&self, number: u64) -> Option<Hash> {
        self.blocks.get(&number).copied()
    }

    /// Blocks held, newest first.
    pub fn newest_first(&self) -> impl Iterator<Item = (u64, Hash)> + '_ {
        self.blocks.iter().rev().map(|(n, h)| (*n, *h))
    }

    /// Whether nothing of the stream lies before the blocks held.
    pub fn is_whole(&self) -> bool {
        self.whole
    }

    /// Applies one message.
    pub fn apply(&mut self, record: &ChainRecord) -> Applied {
        match &record.kind {
            Some(Kind::Block(block)) => {
                let Some((number, hash)) = block.id.as_ref().map(parts) else {
                    return Applied::Gap;
                };
                if self.get(number) == Some(hash) {
                    return Applied::Duplicate;
                }
                match block.prev.as_ref().map(parts) {
                    None => {
                        // The first block of the stream: nothing lies before it.
                        self.blocks.clear();
                        self.whole = true;
                    }
                    Some(_) if self.blocks.is_empty() && !self.whole => {}
                    Some((n, h)) if self.get(n) == Some(h) => {
                        self.blocks.split_off(&(n + 1));
                    }
                    Some(_) => return Applied::Gap,
                }
                self.blocks.insert(number, hash);
                if self.blocks.len() > self.window {
                    self.blocks.pop_first();
                    self.whole = false;
                }
                Applied::Changed
            }
            Some(Kind::Rollback(rollback)) => {
                let Some((number, hash)) = rollback.to.as_ref().map(parts) else {
                    self.blocks.clear();
                    self.whole = true;
                    return Applied::Changed;
                };
                // The target can be older than the window. The rollback itself says it is canonical.
                self.blocks.split_off(&number);
                self.blocks.insert(number, hash);
                Applied::Changed
            }
            None => Applied::Gap,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::{Block, Rollback};
    use proptest::prelude::*;

    fn reference((number, hash): (u64, Hash)) -> BlockRef {
        BlockRef {
            number,
            hash: hash.to_vec(),
        }
    }

    fn block(id: (u64, Hash), prev: Option<(u64, Hash)>) -> ChainRecord {
        let block = Block {
            id: Some(reference(id)),
            prev: prev.map(reference),
            ..Block::default()
        };
        ChainRecord {
            chain: "t".into(),
            kind: Some(Kind::Block(block)),
        }
    }

    fn rollback(to: Option<(u64, Hash)>) -> ChainRecord {
        let rollback = Rollback {
            to: to.map(reference),
            observed_at_ms: 0,
        };
        ChainRecord {
            chain: "t".into(),
            kind: Some(Kind::Rollback(rollback)),
        }
    }

    /// A stream with sparse numbers and reorgs, and the chain it ends with.
    fn stream(steps: &[(u8, u8)]) -> (Vec<ChainRecord>, Vec<(u64, Hash)>) {
        let (mut log, mut chain): (Vec<_>, Vec<(u64, Hash)>) = (vec![], vec![]);
        for (i, (depth, skip)) in steps.iter().enumerate() {
            if *depth > 0 && !chain.is_empty() {
                chain.truncate(chain.len().saturating_sub(usize::from(*depth)));
                log.push(rollback(chain.last().copied()));
            }
            let mut hash = [0; 32];
            hash[..8].copy_from_slice(&(i as u64 + 1).to_be_bytes());
            let prev = chain.last().copied();
            let id = (prev.map_or(5, |(n, _)| n) + 1 + u64::from(*skip), hash);
            log.push(block(id, prev));
            chain.push(id);
        }
        (log, chain)
    }

    fn held(links: &Links) -> Vec<(u64, Hash)> {
        let mut blocks: Vec<_> = links.newest_first().collect();
        blocks.reverse();
        blocks
    }

    proptest! {
        #[test]
        fn a_stream_and_its_replays_end_in_the_same_chain(
            steps in prop::collection::vec((0u8..4, 0u8..3), 1..60),
            from in 0usize..60,
        ) {
            let (log, chain) = stream(&steps);
            let mut links = Links::new(1_000);
            for record in &log {
                prop_assert_eq!(links.apply(record), Applied::Changed);
            }
            prop_assert_eq!(held(&links), chain.clone());
            // Replaying everything again changes nothing in the end.
            for record in &log {
                prop_assert_ne!(links.apply(record), Applied::Gap);
            }
            prop_assert_eq!(held(&links), chain.clone());
            // Starting in the middle finds the same tip.
            let mut late = Links::new(8);
            for record in &log[from.min(log.len() - 1)..] {
                late.apply(record);
            }
            prop_assert_eq!(late.tip(), chain.last().copied());
        }

        #[test]
        fn a_lost_block_is_noticed(
            steps in prop::collection::vec((0u8..1, 0u8..3), 3..40),
            lost in 1usize..38,
        ) {
            let (mut log, _) = stream(&steps);
            let lost = lost.min(log.len() - 2);
            log.remove(lost);
            let mut links = Links::new(1_000);
            let results: Vec<_> = log.iter().map(|r| links.apply(r)).collect();
            prop_assert_eq!(results[lost], Applied::Gap);
            prop_assert_eq!(links.blocks.len(), lost);
        }
    }

    #[test]
    fn a_first_block_replaces_everything() {
        let mut links = Links::new(4);
        links.apply(&block((3, [1; 32]), None));
        links.apply(&block((4, [2; 32]), Some((3, [1; 32]))));
        assert_eq!(links.apply(&block((9, [3; 32]), None)), Applied::Changed);
        assert_eq!(held(&links), vec![(9, [3; 32])]);
        assert!(links.is_whole());
    }

    #[test]
    fn a_rollback_to_nothing_restarts_the_stream() {
        let mut links = Links::new(4);
        links.apply(&block((3, [1; 32]), None));
        assert!(links.is_whole());
        links.apply(&rollback(None));
        assert_eq!(links.tip(), None);
        // The stream is known to be empty, so a block that names a previous one can't connect.
        assert_eq!(
            links.apply(&block((5, [2; 32]), Some((4, [9; 32])))),
            Applied::Gap
        );
        assert_eq!(links.apply(&block((3, [2; 32]), None)), Applied::Changed);
    }
}
