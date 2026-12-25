//! The event log, docs/specs/event-log.md.

use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

const MAGIC: &[u8; 8] = b"HMEV0001";
const RECORD: usize = 48;
const HEADER: usize = 32;

/// Binance ETHUSDC.
pub const BINANCE: u16 = 1;
/// Uniswap v3 USDC/WETH 0.05%.
pub const UNISWAP: u16 = 2;

/// What an event says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    /// A trade.
    Trade = 1,
    /// New amount at a level of the order book.
    Level = 2,
    /// A full book follows.
    Reset = 3,
    /// Price and depth of the pool.
    Pool = 4,
    /// Base fee of a block.
    Gas = 5,
}

/// One record. The fields are described in the specification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub struct Event {
    pub ts: i64,
    pub source_ts: i64,
    pub price: i64,
    pub qty: i64,
    pub seq: u64,
    pub kind: Kind,
    pub side: u8,
    pub source: u16,
    pub flags: u32,
}

/// Why a log can't be used.
#[derive(Debug, thiserror::Error)]
pub enum LogError {
    /// Reading or writing failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// Not an event log, or damaged.
    #[error("not a valid event log: {0}")]
    Invalid(&'static str),
}

impl Event {
    fn encode(&self) -> [u8; RECORD] {
        let mut out = [0; RECORD];
        out[0..8].copy_from_slice(&self.ts.to_le_bytes());
        out[8..16].copy_from_slice(&self.source_ts.to_le_bytes());
        out[16..24].copy_from_slice(&self.price.to_le_bytes());
        out[24..32].copy_from_slice(&self.qty.to_le_bytes());
        out[32..40].copy_from_slice(&self.seq.to_le_bytes());
        out[40] = self.kind as u8;
        out[41] = self.side;
        out[42..44].copy_from_slice(&self.source.to_le_bytes());
        out[44..48].copy_from_slice(&self.flags.to_le_bytes());
        out
    }

    fn decode(data: &[u8; RECORD]) -> Result<Self, LogError> {
        let word = |at: usize| {
            let mut bytes = [0; 8];
            bytes.copy_from_slice(&data[at..at + 8]);
            bytes
        };
        let event = Self {
            ts: i64::from_le_bytes(word(0)),
            source_ts: i64::from_le_bytes(word(8)),
            price: i64::from_le_bytes(word(16)),
            qty: i64::from_le_bytes(word(24)),
            seq: u64::from_le_bytes(word(32)),
            kind: match data[40] {
                1 => Kind::Trade,
                2 => Kind::Level,
                3 => Kind::Reset,
                4 => Kind::Pool,
                5 => Kind::Gas,
                _ => return Err(LogError::Invalid("unknown kind")),
            },
            side: data[41],
            source: u16::from_le_bytes([data[42], data[43]]),
            flags: u32::from_le_bytes([data[44], data[45], data[46], data[47]]),
        };
        if event.side > 1 || event.price < 0 || event.qty < 0 {
            return Err(LogError::Invalid("side, price or amount out of range"));
        }
        Ok(event)
    }
}

/// Appends the events of a file.
pub fn read(path: &Path, events: &mut Vec<Event>) -> Result<(), LogError> {
    let mut data = Vec::new();
    File::open(path)?.read_to_end(&mut data)?;
    let (header, body) = data
        .split_at_checked(HEADER)
        .ok_or(LogError::Invalid("too short"))?;
    let mut expected = [0; HEADER];
    let (records, rest) = body.as_chunks::<RECORD>();
    fill_header(&mut expected, records.len() as u64);
    if header != expected || !rest.is_empty() {
        return Err(LogError::Invalid("wrong header, or cut off"));
    }
    for record in records {
        let event = Event::decode(record)?;
        if events.last().is_some_and(|before| event.ts < before.ts) {
            return Err(LogError::Invalid("time goes backwards"));
        }
        events.push(event);
    }
    Ok(())
}

fn fill_header(header: &mut [u8; HEADER], count: u64) {
    header[0..8].copy_from_slice(MAGIC);
    header[8] = 48;
    header[16..24].copy_from_slice(&count.to_le_bytes());
}

/// Writes a log event by event. It is only valid after [`Writer::finish`].
#[derive(Debug)]
pub struct Writer {
    file: BufWriter<File>,
    count: u64,
}

impl Writer {
    /// Creates or replaces a file.
    pub fn create(path: &Path) -> Result<Self, LogError> {
        let mut file = BufWriter::new(File::create(path)?);
        file.write_all(&[0; HEADER])?;
        Ok(Self { file, count: 0 })
    }

    /// Adds an event.
    pub fn push(&mut self, event: &Event) -> Result<(), LogError> {
        self.count += 1;
        Ok(self.file.write_all(&event.encode())?)
    }

    /// Writes the header.
    pub fn finish(mut self) -> Result<u64, LogError> {
        let mut header = [0; HEADER];
        fill_header(&mut header, self.count);
        self.file.seek(SeekFrom::Start(0))?;
        self.file.write_all(&header)?;
        self.file.flush()?;
        Ok(self.count)
    }
}
