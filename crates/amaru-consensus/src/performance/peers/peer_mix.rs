// Copyright 2026 PRAGMA
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

//! Admin `peer-mix` formula: floors, proportional weights, per-source malus half-lives.
//!
//! `inbound` is a Using-slot group filled by promoting duplex inbound connections.
//! A `static` term is parsed and then kept off the allotment list. Its `!n` floor caps how
//! many configured peers are kept, and its `@` duration is their malus half-life.
//!
//! A comma-separated token that is only `@duration` (no source name) sets the default
//! half-life for **following** entries until another naked `@…` appears. Per-entry `@…`
//! still overrides that default for that source only.
//!
//! See [EDR-031](../../../../../../engineering-decision-records/031-peer-source-mix.md).

use std::{collections::BTreeMap, fmt, str::FromStr, time::Duration};

use thiserror::Error;

/// Default formula shipped with the node (inbound / shared / snapshot / ledger).
///
/// Configured `--peer` addresses are not a mix source. They are always connected.
pub const DEFAULT_PEERS_MIX: &str = "inbound~6, shared~6, snapshot~3@1h, ledger~3@24h";

/// Malus half-life for a configured peer when the formula has no `static` term.
pub const STATIC_MALUS_HALF_LIFE: Duration = Duration::from_secs(15 * 60);

/// Initial running half-life before any naked `@…` token (and fallback when none is set).
pub const DEFAULT_MALUS_HALF_LIFE: Duration = Duration::from_secs(6 * 60 * 60);

/// Named Using-slot source (extensible registry).
///
/// `Inbound` is not a dial pool: it caps how many duplex inbound connections may be Using.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
pub enum PeerSource {
    Static,
    Shared,
    Snapshot,
    Ledger,
    Inbound,
}

impl PeerSource {
    pub fn as_str(self) -> &'static str {
        match self {
            PeerSource::Static => "static",
            PeerSource::Shared => "shared",
            PeerSource::Snapshot => "snapshot",
            PeerSource::Ledger => "ledger",
            PeerSource::Inbound => "inbound",
        }
    }

    pub fn is_inbound(self) -> bool {
        matches!(self, PeerSource::Inbound)
    }

    fn parse(name: &str) -> Option<Self> {
        match name {
            "static" => Some(PeerSource::Static),
            "shared" => Some(PeerSource::Shared),
            "snapshot" => Some(PeerSource::Snapshot),
            "ledger" => Some(PeerSource::Ledger),
            "inbound" => Some(PeerSource::Inbound),
            _ => None,
        }
    }
}

impl fmt::Display for PeerSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A parsed `static` term, after it has been removed from slot allotment.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StaticTerm {
    /// `Some(n)` when the formula wrote `!n`. No `!` keeps every configured peer.
    pub limit: Option<u32>,
    /// Malus half-life from this term's `@` duration, or the running default when `@` is absent.
    pub half_life: Duration,
}

impl fmt::Display for StaticTerm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("static")?;
        if let Some(limit) = self.limit {
            write!(f, "!{limit}")?;
        }
        write!(f, "@{}", format_duration(self.half_life))
    }
}

/// One term in a peer-mix formula.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MixEntry {
    pub source: PeerSource,
    /// Minimum slots to assign when eligible peers exist (`!n`).
    pub floor: u32,
    /// Proportional weight (`~n`). Zero excludes the source from proportional fill (floors still apply).
    pub weight: u32,
    /// Malus half-life for this source (`@duration` on the entry, else the running default
    /// from a preceding naked `@…` token, else [`DEFAULT_MALUS_HALF_LIFE`]).
    pub half_life: Duration,
}

/// Parsed peer-mix configuration (declaration order preserved for spill).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PeerMix {
    entries: Vec<MixEntry>,
    /// Present when the formula contained `static`. Not used for slot allotment.
    static_term: Option<StaticTerm>,
}

impl Default for PeerMix {
    fn default() -> Self {
        // Keep in sync with [`DEFAULT_PEERS_MIX`].
        Self {
            entries: vec![
                MixEntry { source: PeerSource::Inbound, floor: 0, weight: 6, half_life: DEFAULT_MALUS_HALF_LIFE },
                MixEntry { source: PeerSource::Shared, floor: 0, weight: 6, half_life: Duration::from_secs(6 * 3600) },
                MixEntry { source: PeerSource::Snapshot, floor: 0, weight: 3, half_life: Duration::from_secs(3600) },
                MixEntry { source: PeerSource::Ledger, floor: 0, weight: 3, half_life: Duration::from_secs(24 * 3600) },
            ],
            static_term: None,
        }
    }
}

impl PeerMix {
    pub fn entries(&self) -> &[MixEntry] {
        &self.entries
    }

    /// The `static` term, when the formula contained one.
    pub fn static_term(&self) -> Option<&StaticTerm> {
        self.static_term.as_ref()
    }

    /// `!n` on the `static` term. `None` when the term is absent or wrote no floor.
    pub fn static_limit(&self) -> Option<u32> {
        self.static_term.as_ref().and_then(|term| term.limit)
    }

    /// Half-life from the `static` term. `None` when the formula has no such term.
    pub fn static_half_life(&self) -> Option<Duration> {
        self.static_term.as_ref().map(|term| term.half_life)
    }

    /// Drop configured peers past an explicit `static!n`, keeping earlier addresses.
    ///
    /// Returns how many were dropped. No floor, or a floor that already covers the list, drops none.
    pub fn trim_static_list<T>(&self, peers: &mut Vec<T>) -> usize {
        let Some(limit) = self.static_limit() else {
            return 0;
        };
        let limit = limit as usize;
        if peers.len() <= limit {
            return 0;
        }
        let dropped = peers.len() - limit;
        peers.truncate(limit);
        dropped
    }

    pub fn parse(s: &str) -> Result<Self, PeerMixParseError> {
        let s = s.trim();
        if s.is_empty() {
            return Err(PeerMixParseError::Empty);
        }
        let mut entries = Vec::new();
        let mut seen = BTreeMap::new();
        let mut static_term = None;
        // Running default half-life for entries that omit `@…`. Updated by naked `@duration` tokens.
        let mut running_half_life = DEFAULT_MALUS_HALF_LIFE;
        for (part_idx, part) in s.split(',').enumerate() {
            let part = part.trim();
            if part.is_empty() {
                return Err(PeerMixParseError::EmptyEntry { index: part_idx });
            }
            if let Some(default_hl) = parse_naked_half_life(part, part_idx)? {
                running_half_life = default_hl;
                continue;
            }
            let (entry, floor_explicit) = parse_entry(part, part_idx, running_half_life)?;
            if let Some(prev) = seen.insert(entry.source, part_idx) {
                return Err(PeerMixParseError::DuplicateSource {
                    name: entry.source.to_string(),
                    first: prev,
                    second: part_idx,
                });
            }
            if entry.source == PeerSource::Static {
                // The term stays out of allotment. `!n` caps the configured peer list later.
                static_term =
                    Some(StaticTerm { limit: floor_explicit.then_some(entry.floor), half_life: entry.half_life });
                continue;
            }
            entries.push(entry);
        }
        if entries.is_empty() && static_term.is_none() {
            return Err(PeerMixParseError::Empty);
        }
        Ok(Self { entries, static_term })
    }

    /// How many new Using slots to take from each source for `open` free slots.
    ///
    /// `eligible` is remaining capacity per source: filtered outbound candidates (not already
    /// outbound, not cooling, canonical origin), or promotable duplex inbounds for
    /// [`PeerSource::Inbound`]. Inbound counts are promotion slots, not dials.
    /// Short buckets **spill** remaining demand to later sources in declaration order.
    pub fn allot(&self, open: usize, eligible: &BTreeMap<PeerSource, usize>) -> BTreeMap<PeerSource, usize> {
        if open == 0 || self.entries.is_empty() {
            return BTreeMap::new();
        }

        let ideal = ideal_allotments(open, &self.entries);
        let mut remaining_eligible: BTreeMap<PeerSource, usize> = eligible.clone();
        let mut remaining_open = open;
        let mut got: BTreeMap<PeerSource, usize> = BTreeMap::new();

        for (i, entry) in self.entries.iter().enumerate() {
            let avail = remaining_eligible.get(&entry.source).copied().unwrap_or(0);
            let take = ideal[i].min(avail).min(remaining_open);
            if take > 0 {
                *got.entry(entry.source).or_default() += take;
                remaining_open -= take;
                *remaining_eligible.entry(entry.source).or_default() -= take;
            }
        }

        // Spill leftovers in declaration order (skip fully disabled ~0 with no floor).
        for entry in &self.entries {
            if remaining_open == 0 {
                break;
            }
            if entry.weight == 0 && entry.floor == 0 {
                continue;
            }
            let avail = remaining_eligible.get(&entry.source).copied().unwrap_or(0);
            let take = avail.min(remaining_open);
            if take > 0 {
                *got.entry(entry.source).or_default() += take;
                remaining_open -= take;
                *remaining_eligible.entry(entry.source).or_default() -= take;
            }
        }

        got
    }
}

impl FromStr for PeerMix {
    type Err = PeerMixParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl fmt::Display for PeerMix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut first = true;
        if let Some(term) = &self.static_term {
            write!(f, "{term}")?;
            first = false;
        }
        for e in &self.entries {
            if !first {
                f.write_str(", ")?;
            }
            first = false;
            write!(f, "{}", e.source)?;
            if e.floor > 0 {
                write!(f, "!{}", e.floor)?;
            }
            // Always emit weight when non-default or when floor is zero so round-trips stay clear.
            if e.weight != 1 || e.floor == 0 {
                write!(f, "~{}", e.weight)?;
            }
            if e.half_life != DEFAULT_MALUS_HALF_LIFE {
                write!(f, "@{}", format_duration(e.half_life))?;
            }
        }
        Ok(())
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum PeerMixParseError {
    #[error("peer-mix formula is empty")]
    Empty,
    #[error("peer-mix entry {index} is empty")]
    EmptyEntry { index: usize },
    #[error("unknown peer source `{name}` in entry {index}")]
    UnknownSource { name: String, index: usize },
    #[error("duplicate source `{name}` in entries {first} and {second}")]
    DuplicateSource { name: String, first: usize, second: usize },
    #[error("invalid peer-mix entry {index}: {detail}")]
    InvalidEntry { index: usize, detail: String },
    #[error("invalid duration `{raw}` in entry {index}")]
    InvalidDuration { raw: String, index: usize },
}

/// A token that is only `@duration` (no source name): updates the running default half-life.
fn parse_naked_half_life(part: &str, index: usize) -> Result<Option<Duration>, PeerMixParseError> {
    let part = part.trim();
    if !part.starts_with('@') {
        return Ok(None);
    }
    // Must not look like a source entry (sources start with a letter).
    let rest = part[1..].trim_start();
    if rest.is_empty() {
        return Err(PeerMixParseError::InvalidEntry { index, detail: "expected duration after naked '@'".into() });
    }
    // Reject `@2hstatic` style: the whole rest must be a single duration token.
    let (tok, after) = take_token(rest);
    if !after.trim().is_empty() {
        return Ok(None); // not a pure naked default; let parse_entry fail if malformed
    }
    // If it doesn't parse as a duration, treat as invalid naked default rather than unknown source.
    let Some(d) = parse_duration(tok) else {
        // Could be `@foo` — still invalid as both naked default and source entry.
        if PeerSource::parse(part).is_none() && !part.as_bytes().get(1).is_some_and(|b| b.is_ascii_alphabetic()) {
            return Err(PeerMixParseError::InvalidDuration { raw: tok.to_string(), index });
        }
        return Ok(None);
    };
    Ok(Some(d))
}

fn parse_entry(part: &str, index: usize, running_half_life: Duration) -> Result<(MixEntry, bool), PeerMixParseError> {
    // name [ !floor ] [ ~weight ] [ @duration ]
    let bytes = part.as_bytes();
    let mut i = 0;
    while i < bytes.len() && (bytes[i].is_ascii_alphabetic() || bytes[i] == b'_') {
        i += 1;
    }
    if i == 0 {
        return Err(PeerMixParseError::InvalidEntry { index, detail: "missing source name".into() });
    }
    let name = &part[..i];
    let source =
        PeerSource::parse(name).ok_or_else(|| PeerMixParseError::UnknownSource { name: name.to_string(), index })?;

    let mut floor = 0u32;
    let mut floor_explicit = false;
    let mut weight: Option<u32> = None;
    let mut half_life = running_half_life;
    let mut rest = part[i..].trim_start();

    while !rest.is_empty() {
        let marker = rest.as_bytes()[0] as char;
        rest = &rest[1..];
        match marker {
            '!' => {
                let (n, next) = take_u32(rest).ok_or_else(|| PeerMixParseError::InvalidEntry {
                    index,
                    detail: "expected integer after '!'".into(),
                })?;
                floor = n;
                floor_explicit = true;
                rest = next.trim_start();
            }
            '~' => {
                let (n, next) = take_u32(rest).ok_or_else(|| PeerMixParseError::InvalidEntry {
                    index,
                    detail: "expected integer after '~'".into(),
                })?;
                weight = Some(n);
                rest = next.trim_start();
            }
            '@' => {
                let (tok, next) = take_token(rest);
                if tok.is_empty() {
                    return Err(PeerMixParseError::InvalidEntry {
                        index,
                        detail: "expected duration after '@'".into(),
                    });
                }
                half_life = parse_duration(tok)
                    .ok_or_else(|| PeerMixParseError::InvalidDuration { raw: tok.to_string(), index })?;
                rest = next.trim_start();
            }
            _ => {
                return Err(PeerMixParseError::InvalidEntry { index, detail: format!("unexpected `{marker}`") });
            }
        }
    }

    Ok((MixEntry { source, floor, weight: weight.unwrap_or(1), half_life }, floor_explicit))
}

fn take_u32(s: &str) -> Option<(u32, &str)> {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == 0 {
        return None;
    }
    let n: u32 = s[..i].parse().ok()?;
    Some((n, &s[i..]))
}

fn take_token(s: &str) -> (&str, &str) {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
        // duration tokens are like 12h; stop before another marker only if we already have alnum
        if i > 0 && matches!(bytes[i], b'!' | b'~' | b'@') {
            break;
        }
        i += 1;
    }
    (&s[..i], &s[i..])
}

fn parse_duration(raw: &str) -> Option<Duration> {
    if raw.len() < 2 {
        return None;
    }
    let (num, unit) = raw.split_at(raw.len() - 1);
    let n: u64 = num.parse().ok()?;
    match unit {
        "s" => Some(Duration::from_secs(n)),
        "m" => Some(Duration::from_secs(n.checked_mul(60)?)),
        "h" => Some(Duration::from_secs(n.checked_mul(3600)?)),
        "d" => Some(Duration::from_secs(n.checked_mul(86400)?)),
        _ => None,
    }
}

fn format_duration(d: Duration) -> String {
    let secs = d.as_secs();
    if secs > 0 && secs.is_multiple_of(86400) {
        format!("{}d", secs / 86400)
    } else if secs > 0 && secs.is_multiple_of(3600) {
        format!("{}h", secs / 3600)
    } else if secs > 0 && secs.is_multiple_of(60) {
        format!("{}m", secs / 60)
    } else {
        format!("{secs}s")
    }
}

/// Ideal slot counts before eligibility capping and spill (floors then largest-remainder weights).
fn ideal_allotments(open: usize, entries: &[MixEntry]) -> Vec<usize> {
    let mut ideal = vec![0usize; entries.len()];
    let mut left = open;

    for (i, e) in entries.iter().enumerate() {
        let take = (e.floor as usize).min(left);
        ideal[i] = take;
        left -= take;
    }

    if left == 0 {
        return ideal;
    }

    let total_w: u32 = entries.iter().map(|e| e.weight).sum();
    if total_w == 0 {
        return ideal;
    }

    let mut rem: Vec<(usize, f64)> = Vec::new();
    let mut assigned = 0usize;
    for (i, e) in entries.iter().enumerate() {
        if e.weight == 0 {
            continue;
        }
        let exact = left as f64 * (e.weight as f64) / (total_w as f64);
        let base = exact.floor() as usize;
        ideal[i] += base;
        assigned += base;
        rem.push((i, exact - base as f64));
    }
    let mut leftover = left.saturating_sub(assigned);
    rem.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.0.cmp(&b.0)));
    for (i, _) in rem {
        if leftover == 0 {
            break;
        }
        ideal[i] += 1;
        leftover -= 1;
    }
    ideal
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_formula_parses() {
        let m = PeerMix::default();
        assert!(m.static_term().is_none());
        assert_eq!(m.entries().len(), 4);
        assert_eq!(m.entries()[0].source, PeerSource::Inbound);
        assert_eq!(m.entries()[0].weight, 6);
        assert_eq!(m.entries()[1].weight, 6);

        let def = PeerMix::parse(DEFAULT_PEERS_MIX).unwrap();
        assert_eq!(m, def);
    }

    #[test]
    fn parse_weights_and_decay() {
        let m = PeerMix::parse("static!2@2h, shared~6@6h, ledger~0").unwrap();
        assert_eq!(m.static_half_life(), Some(Duration::from_secs(2 * 3600)));
        assert_eq!(m.static_limit(), Some(2));
        assert_eq!(m.static_term().unwrap().to_string(), "static!2@2h");
        assert_eq!(m.entries()[0].source, PeerSource::Shared);
        assert_eq!(m.entries()[1].weight, 0);
        // No `@` and no preceding naked default ⇒ built-in 6h default applied at parse.
        assert_eq!(m.entries()[1].half_life, DEFAULT_MALUS_HALF_LIFE);
    }

    #[test]
    fn naked_half_life_sets_default_for_following_entries() {
        let m = PeerMix::parse("@12h, static!2, shared~6, ledger~4@48h").unwrap();
        assert_eq!(m.entries().len(), 2);
        assert_eq!(m.static_half_life(), Some(Duration::from_secs(12 * 3600)));
        assert_eq!(m.entries()[0].half_life, Duration::from_secs(12 * 3600));
        // Per-entry `@` overrides the running default for that entry only.
        assert_eq!(m.entries()[1].half_life, Duration::from_secs(48 * 3600));
    }

    #[test]
    fn naked_half_life_can_change_mid_formula() {
        let m = PeerMix::parse("static!1, @2h, shared~1, @1d, ledger~1").unwrap();
        assert_eq!(m.static_half_life(), Some(DEFAULT_MALUS_HALF_LIFE));
        assert_eq!(m.static_limit(), Some(1));
        assert_eq!(m.entries()[0].half_life, Duration::from_secs(2 * 3600));
        assert_eq!(m.entries()[1].half_life, Duration::from_secs(24 * 3600));
    }

    #[test]
    fn only_naked_defaults_is_empty() {
        assert!(matches!(PeerMix::parse("@6h, @12h"), Err(PeerMixParseError::Empty)));
    }

    #[test]
    fn reject_unknown_and_duplicate() {
        assert!(matches!(PeerMix::parse("foo~1"), Err(PeerMixParseError::UnknownSource { .. })));
        assert!(matches!(PeerMix::parse("static~1, static~2"), Err(PeerMixParseError::DuplicateSource { .. })));
    }

    #[test]
    fn allot_floors_then_weights() {
        let m = PeerMix::parse("shared!2, ledger~1").unwrap();
        let mut elig = BTreeMap::new();
        elig.insert(PeerSource::Shared, 10);
        elig.insert(PeerSource::Ledger, 10);
        let got = m.allot(6, &elig);
        // floor: shared 2; remainder 4 split by weights (shared default ~1, ledger~1) → 2 each
        // ⇒ shared 4, ledger 2
        assert_eq!(got.get(&PeerSource::Shared).copied().unwrap_or(0), 4);
        assert_eq!(got.get(&PeerSource::Ledger).copied().unwrap_or(0), 2);
    }

    #[test]
    fn static_floor_is_a_list_cap_not_an_allotment() {
        let m = PeerMix::parse("static!2, shared~1").unwrap();
        let mut elig = BTreeMap::new();
        elig.insert(PeerSource::Static, 10);
        elig.insert(PeerSource::Shared, 10);
        let got = m.allot(6, &elig);
        assert_eq!(got.get(&PeerSource::Static).copied().unwrap_or(0), 0);
        assert_eq!(got.get(&PeerSource::Shared).copied().unwrap_or(0), 6);
        let mut peers = vec!["a", "b", "c", "d", "e"];
        assert_eq!(m.trim_static_list(&mut peers), 3);
        assert_eq!(peers, vec!["a", "b"]);
    }

    #[test]
    fn static_weight_without_floor_keeps_every_address() {
        let m = PeerMix::parse("static~1").unwrap();
        assert!(m.entries().is_empty());
        assert_eq!(m.static_limit(), None);
        let mut peers = vec!["a", "b"];
        assert_eq!(m.trim_static_list(&mut peers), 0);
        assert_eq!(peers, vec!["a", "b"]);
    }

    #[test]
    fn empty_bucket_spills() {
        let m = PeerMix::parse("shared~10, ledger~1").unwrap();
        let mut elig = BTreeMap::new();
        elig.insert(PeerSource::Shared, 0);
        elig.insert(PeerSource::Ledger, 5);
        let got = m.allot(3, &elig);
        assert_eq!(got.get(&PeerSource::Shared).copied().unwrap_or(0), 0);
        assert_eq!(got.get(&PeerSource::Ledger).copied().unwrap_or(0), 3);
    }

    #[test]
    fn weight_zero_without_floor_does_not_receive_spill() {
        let m = PeerMix::parse("shared~5, ledger~0").unwrap();
        let mut elig = BTreeMap::new();
        elig.insert(PeerSource::Shared, 0);
        elig.insert(PeerSource::Ledger, 4);
        let got = m.allot(2, &elig);
        assert_eq!(got.get(&PeerSource::Ledger).copied().unwrap_or(0), 0);
        assert_eq!(got.values().sum::<usize>(), 0);
    }

    #[test]
    fn spill_to_other_positive_weight_source() {
        let m = PeerMix::parse("shared~5, ledger~1").unwrap();
        let mut elig = BTreeMap::new();
        elig.insert(PeerSource::Shared, 0);
        elig.insert(PeerSource::Ledger, 4);
        let got = m.allot(2, &elig);
        assert_eq!(got.get(&PeerSource::Ledger).copied().unwrap_or(0), 2);
    }

    #[test]
    fn parse_inbound() {
        let m = PeerMix::parse("static~1, inbound~2").unwrap();
        assert!(m.static_term().is_some());
        assert_eq!(m.entries().len(), 1);
        assert_eq!(m.entries()[0].source, PeerSource::Inbound);
        assert_eq!(m.entries()[0].weight, 2);
    }

    #[test]
    fn inbound_competes_for_open_slots() {
        let m = PeerMix::parse("inbound~1, shared~1").unwrap();
        let mut elig = BTreeMap::new();
        elig.insert(PeerSource::Inbound, 10);
        elig.insert(PeerSource::Shared, 10);
        let got = m.allot(4, &elig);
        assert_eq!(got.get(&PeerSource::Inbound).copied().unwrap_or(0), 2);
        assert_eq!(got.get(&PeerSource::Shared).copied().unwrap_or(0), 2);
    }

    #[test]
    fn omitted_inbound_gets_no_slots() {
        let m = PeerMix::parse("shared~1").unwrap();
        let mut elig = BTreeMap::new();
        elig.insert(PeerSource::Inbound, 10);
        elig.insert(PeerSource::Shared, 10);
        let got = m.allot(4, &elig);
        assert_eq!(got.get(&PeerSource::Inbound).copied().unwrap_or(0), 0);
        assert_eq!(got.get(&PeerSource::Shared).copied().unwrap_or(0), 4);
    }
}
