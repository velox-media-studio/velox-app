//! The truth about media sources, and the random generator.

use super::super::*;

/// Small deterministic generator, so a seed reproduces everything.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        mixed ^ (mixed >> 31)
    }

    pub fn below(&mut self, limit: u64) -> u64 {
        self.next() % limit
    }
}

/// The truth about a media file. Everything follows from the source number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileFacts {
    pub file_id: Option<u64>,
    pub duration: u64,
    pub known: bool,
    pub seekable: bool,
    pub broken: bool,
}

impl FileFacts {
    /// The player stops at the last frame, not at the duration.
    pub fn last_frame(&self) -> u64 {
        self.duration - 40
    }

    pub fn shown_duration(&self) -> Option<u64> {
        self.known.then_some(self.duration)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Direct,
    Descriptor,
    Proxy,
}

pub const UNRESOLVABLE: u32 = 7;
/// The first sources always work; the last two never do.
pub const WORKING_SOURCES: u64 = 6;
pub const ALL_SOURCES: u64 = 8;

pub fn facts(source: u32) -> (FileFacts, Kind) {
    let (duration, known, seekable, kind) = match source {
        0 => (30_000, true, true, Kind::Direct),
        1 => (90_000, true, true, Kind::Proxy),
        2 => (200_000, false, true, Kind::Proxy),
        3 => (45_000, true, true, Kind::Descriptor),
        4 => (20_000, true, false, Kind::Proxy),
        5 => (150_000, true, false, Kind::Descriptor),
        _ => (60_000, true, true, Kind::Direct),
    };
    let facts = FileFacts {
        file_id: (source != 3).then_some(u64::from(source) + 100),
        duration,
        known,
        seekable,
        broken: source == 6,
    };
    (facts, kind)
}

pub fn facts_of_file(file_id: u64) -> FileFacts {
    facts(file_id as u32 - 100).0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    /// The proxy keeps the connection open and retries.
    Stall(u64),
    /// The player sees the end of the data.
    Cut(u64),
}

pub struct Registration {
    pub health: Health,
    pub trouble: Option<Trouble>,
}

pub struct Address {
    pub source: u32,
    pub registration: Option<RegistrationId>,
    pub descriptor: Option<DescriptorId>,
    pub generation: u32,
}

#[derive(Default)]
pub struct Sources {
    pub addresses: BTreeMap<String, Address>,
    pub registrations: BTreeMap<RegistrationId, Registration>,
    pub generation: u32,
}

impl Sources {
    pub fn facts(&self, url: &str) -> FileFacts {
        facts(self.addresses[url].source).0
    }

    pub fn descriptor(&self, url: &str) -> Option<DescriptorId> {
        self.addresses[url].descriptor
    }

    pub fn registration(&self, url: &str) -> Option<RegistrationId> {
        self.addresses[url].registration
    }

    pub fn reach(&self, url: &str, position: u64, facts: &FileFacts) -> (u64, bool) {
        let last = facts.last_frame();
        let address = &self.addresses[url];
        let Some(id) = address.registration else {
            return (last, false);
        };
        if address.generation != self.generation {
            return (position, true);
        }
        match self.registrations[&id].trouble {
            None => (last, false),
            Some(Trouble::Stall(at)) => (at.clamp(position, last), false),
            Some(Trouble::Cut(at)) => (at.clamp(position, last), true),
        }
    }
}
