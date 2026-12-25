//! Confluent wire format: a zero byte, the schema id (4 bytes, big-endian), the message index, then
//! the protobuf bytes.

use prost::Message;

use crate::proto::{BlockRef, ChainRecord, chain_record::Kind, event::Body};
use crate::{Result, StreamError};

/// Magic byte, schema id, and message index 0 (the first message of the schema file).
const HEADER: usize = 6;

/// Frames a record.
pub fn encode(schema_id: u32, record: &ChainRecord) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER + record.encoded_len());
    out.push(0);
    out.extend_from_slice(&schema_id.to_be_bytes());
    out.push(0);
    out.extend_from_slice(&record.encode_to_vec());
    out
}

fn check(ok: bool, what: &str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(StreamError::Bad(what.to_owned()))
    }
}

/// Schema id and record. Everything a sink relies on is checked here.
pub fn decode(bytes: &[u8]) -> Result<(u32, ChainRecord)> {
    check(bytes.len() > HEADER, "too short")?;
    check(bytes[0] == 0 && bytes[5] == 0, "not framed")?;
    let id = u32::from_be_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
    let record =
        ChainRecord::decode(&bytes[HEADER..]).map_err(|e| StreamError::Bad(e.to_string()))?;
    validate(&record)?;
    Ok((id, record))
}

fn valid_ref(block: Option<&BlockRef>) -> bool {
    // Numbers become SQL bigints and Redis doubles.
    block.is_none_or(|b| b.hash.len() == 32 && b.number < 1 << 53)
}

fn validate(record: &ChainRecord) -> Result<()> {
    match &record.kind {
        None => check(false, "no kind"),
        Some(Kind::Rollback(r)) => check(valid_ref(r.to.as_ref()), "rollback target"),
        Some(Kind::Block(b)) => {
            check(b.id.is_some() && valid_ref(b.id.as_ref()), "block id")?;
            check(valid_ref(b.prev.as_ref()), "previous block")?;
            check(b.timestamp_ms < 1 << 53, "timestamp")?;
            if let (Some(id), Some(prev)) = (&b.id, &b.prev) {
                check(prev.number < id.number, "previous block is not older")?;
            }
            check(
                b.events.windows(2).all(|w| w[0].index < w[1].index),
                "event order",
            )?;
            for event in &b.events {
                let body = event.body.as_ref();
                check(body.is_some(), "event of an unknown type")?;
                let id = body.and_then(crate::view::intent_id);
                check(id.is_none_or(|id| id.len() == 32), "intent id")?;
                if let Some(Body::IntentOpened(o)) = body {
                    check(o.input_amount.len() == 32, "input amount")?;
                }
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::proto::{Block, Event, IntentClaimed};
    use proptest::prelude::*;

    fn sample() -> ChainRecord {
        let event = |index| Event {
            index,
            tx: vec![1; 32],
            emitter: vec![2; 20],
            body: Some(Body::IntentClaimed(IntentClaimed {
                intent_id: vec![3; 32],
                solver: vec![4; 20],
            })),
        };
        let at = |number| BlockRef {
            number,
            hash: vec![7; 32],
        };
        ChainRecord {
            chain: "evm-31337".into(),
            kind: Some(Kind::Block(Block {
                id: Some(at(9)),
                prev: Some(at(4)),
                timestamp_ms: 1,
                observed_at_ms: 2,
                events: vec![event(0), event(3)],
            })),
        }
    }

    fn broken(change: impl Fn(&mut Block)) -> bool {
        let mut record = sample();
        if let Some(Kind::Block(block)) = &mut record.kind {
            change(block);
        }
        decode(&encode(1, &record)).is_err()
    }

    #[test]
    fn round_trips() {
        assert_eq!(decode(&encode(77, &sample())).unwrap(), (77, sample()));
    }

    #[test]
    fn rejects_records_a_sink_could_not_store() {
        assert!(!broken(|_| {}));
        assert!(broken(|b| b.id = None));
        assert!(broken(|b| b.prev.as_mut().unwrap().hash.truncate(31)));
        assert!(broken(|b| b.prev.as_mut().unwrap().number = 9));
        assert!(broken(|b| b.events[1].index = 0));
        assert!(broken(|b| b.events[0].body = None));
        assert!(decode(&encode(1, &ChainRecord::default())).is_err());
    }

    proptest! {
        #[test]
        fn garbage_never_panics(bytes in prop::collection::vec(any::<u8>(), 0..200)) {
            let _ = decode(&bytes);
            let mut framed = vec![0, 0, 0, 0, 1, 0];
            framed.extend(bytes);
            let _ = decode(&framed);
        }
    }
}
