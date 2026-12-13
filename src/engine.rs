//! Pure logic for the Wordbound Phase 0 spike: inventory diffing,
//! microphone level statistics, and the delete payload codec. No game
//! I/O here, so every rule is unit tested without the SDK.

use std::collections::BTreeSet;

/// The mod id, as declared in sunrise-mod.toml.
pub const ID: &str = "wordbound";

/// Item types present now that were not present in the previous
/// snapshot, sorted for stable chat output. A missing previous
/// snapshot is the join baseline: everything carried counts as
/// already known, so joining never spams.
pub fn new_item_types(
    previous: Option<&BTreeSet<String>>,
    current: &BTreeSet<String>,
) -> Vec<String> {
    let Some(previous) = previous else {
        return Vec::new();
    };
    current.difference(previous).cloned().collect()
}

/// Running level statistics over signed 16-bit PCM samples.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MicStats {
    pub samples: u64,
    pub peak: i32,
    sum_squares: f64,
    pub nonzero: u64,
}

impl MicStats {
    pub fn push(&mut self, pcm: &[i16]) {
        for &sample in pcm {
            let value = i32::from(sample);
            self.samples += 1;
            if value != 0 {
                self.nonzero += 1;
            }
            self.peak = self.peak.max(value.abs());
            self.sum_squares += f64::from(value) * f64::from(value);
        }
    }

    /// Root mean square level in the same units as the samples
    /// (full scale is 32768). Zero when nothing was read.
    pub fn rms(&self) -> f64 {
        if self.samples == 0 {
            return 0.0;
        }
        (self.sum_squares / self.samples as f64).sqrt()
    }

    /// The silence verdict. Digital silence from a denied permission
    /// is exact zeros or near it, so the bar is deliberately low:
    /// any real room signal at speaking distance clears it, and a
    /// muted or blocked microphone does not.
    pub fn verdict(&self) -> MicVerdict {
        if self.samples == 0 {
            MicVerdict::NoSamples
        } else if self.peak < 32 && self.rms() < 4.0 {
            MicVerdict::Silence
        } else {
            MicVerdict::Signal
        }
    }
}

/// What a microphone drain proved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MicVerdict {
    /// Frames arrived but carried no signal: the classic shape of a
    /// microphone the OS never granted.
    Silence,
    /// Real signal was captured.
    Signal,
    /// The stream opened but no frames arrived at all.
    NoSamples,
}

/// Encode the client to server delete request: one item id.
pub fn encode_delete_request(item_id: &str) -> Vec<u8> {
    format!("delete\t{item_id}").into_bytes()
}

/// Decode a delete request. Anything else is refused, never guessed.
pub fn decode_delete_request(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?;
    let item_id = text.strip_prefix("delete\t")?;
    if item_id.is_empty() || item_id.contains(char::is_whitespace) {
        return None;
    }
    Some(item_id.to_string())
}

/// Encode the server to client delete report.
pub fn encode_delete_report(item_id: &str, slots_cleared: u32, items_removed: u32) -> Vec<u8> {
    format!("deleted\t{item_id}\t{slots_cleared}\t{items_removed}").into_bytes()
}

/// Encode a server refusal report, with a short machine-readable tag
/// and a human sentence for chat.
pub fn encode_refusal(tag: &str, message: &str) -> Vec<u8> {
    format!("refused\t{tag}\t{message}").into_bytes()
}

/// A decoded server report, ready to render in chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeleteReport {
    Deleted {
        item_id: String,
        slots_cleared: u32,
        items_removed: u32,
    },
    Refused {
        tag: String,
        message: String,
    },
}

pub fn decode_delete_report(bytes: &[u8]) -> Option<DeleteReport> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut parts = text.split('\t');
    match parts.next()? {
        "deleted" => Some(DeleteReport::Deleted {
            item_id: parts.next()?.to_string(),
            slots_cleared: parts.next()?.parse().ok()?,
            items_removed: parts.next()?.parse().ok()?,
        }),
        "refused" => Some(DeleteReport::Refused {
            tag: parts.next()?.to_string(),
            message: parts.next()?.to_string(),
        }),
        _ => None,
    }
}

/// Which inventory slots to clear for one item type, from a slot
/// listing of (slot number, item id, count). Returns the slot
/// numbers plus the total item count they hold.
pub fn delete_plan(slots: &[(u32, String, u32)], item_id: &str) -> (Vec<u32>, u32) {
    let mut plan = Vec::new();
    let mut items = 0u32;
    for (slot, id, count) in slots {
        if id == item_id {
            plan.push(*slot);
            items += count;
        }
    }
    (plan, items)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(items: &[&str]) -> BTreeSet<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn join_baseline_never_reports() {
        assert!(new_item_types(None, &set(&["minecraft:stone"])).is_empty());
    }

    #[test]
    fn only_new_types_report_sorted() {
        let prev = set(&["minecraft:stone", "minecraft:dirt"]);
        let cur = set(&[
            "minecraft:dirt",
            "minecraft:apple",
            "minecraft:stone",
            "minecraft:bow",
        ]);
        assert_eq!(
            new_item_types(Some(&prev), &cur),
            vec!["minecraft:apple".to_string(), "minecraft:bow".to_string()]
        );
    }

    #[test]
    fn losing_items_reports_nothing() {
        let prev = set(&["minecraft:stone"]);
        assert!(new_item_types(Some(&prev), &set(&[])).is_empty());
    }

    #[test]
    fn digital_silence_is_silence() {
        let mut stats = MicStats::default();
        stats.push(&vec![0i16; 48_000]);
        assert_eq!(stats.samples, 48_000);
        assert_eq!(stats.peak, 0);
        assert_eq!(stats.rms(), 0.0);
        assert_eq!(stats.verdict(), MicVerdict::Silence);
    }

    #[test]
    fn near_silence_is_still_silence() {
        let mut stats = MicStats::default();
        stats.push(&[1, -1, 2, -2, 0, 3]);
        assert_eq!(stats.verdict(), MicVerdict::Silence);
    }

    #[test]
    fn speech_level_is_signal() {
        let mut stats = MicStats::default();
        let pcm: Vec<i16> = (0..16_000)
            .map(|i| if i % 2 == 0 { 4_000 } else { -4_000 })
            .collect();
        stats.push(&pcm);
        assert_eq!(stats.peak, 4_000);
        assert!((stats.rms() - 4_000.0).abs() < 0.001);
        assert_eq!(stats.verdict(), MicVerdict::Signal);
    }

    #[test]
    fn no_samples_is_its_own_verdict() {
        assert_eq!(MicStats::default().verdict(), MicVerdict::NoSamples);
    }

    #[test]
    fn delete_request_round_trips() {
        let bytes = encode_delete_request("minecraft:brown_mushroom");
        assert_eq!(
            decode_delete_request(&bytes).as_deref(),
            Some("minecraft:brown_mushroom")
        );
        assert_eq!(decode_delete_request(b"delete\t"), None);
        assert_eq!(decode_delete_request(b"give\tminecraft:stone"), None);
        assert_eq!(decode_delete_request(&[0xff, 0xfe]), None);
    }

    #[test]
    fn delete_report_round_trips() {
        let bytes = encode_delete_report("minecraft:stone", 3, 140);
        assert_eq!(
            decode_delete_report(&bytes),
            Some(DeleteReport::Deleted {
                item_id: "minecraft:stone".to_string(),
                slots_cleared: 3,
                items_removed: 140,
            })
        );
        let bytes = encode_refusal("remote", "Not an integrated world.");
        assert_eq!(
            decode_delete_report(&bytes),
            Some(DeleteReport::Refused {
                tag: "remote".to_string(),
                message: "Not an integrated world.".to_string(),
            })
        );
        assert_eq!(decode_delete_report(b"what"), None);
    }

    #[test]
    fn delete_plan_picks_every_copy() {
        let slots = vec![
            (0, "minecraft:stone".to_string(), 64),
            (1, "minecraft:dirt".to_string(), 12),
            (36, "minecraft:stone".to_string(), 5),
            (40, "minecraft:stone".to_string(), 1),
        ];
        assert_eq!(
            delete_plan(&slots, "minecraft:stone"),
            (vec![0, 36, 40], 70)
        );
        assert_eq!(delete_plan(&slots, "minecraft:apple"), (Vec::new(), 0));
    }
}
