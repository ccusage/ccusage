use ring::digest::{Context, SHA256};
use serde::{Deserialize, Serialize};

use crate::{
    ModelBreakdown, UsageSummary,
    cache::index::{Archive, MAX_BYTES},
};

use super::super::accumulate::DailyAccumulator;

#[derive(Serialize, Deserialize)]
struct Day {
    date: String,
    tokens: [u64; 4],
    cost: u64,
    models: Vec<String>,
    breakdowns: Vec<Model>,
}

#[derive(Serialize, Deserialize)]
struct Model {
    name: String,
    tokens: [u64; 4],
    creation_1h: Option<u64>,
    cost: u64,
    missing: bool,
    estimated: bool,
    stored: Option<u64>,
}

impl Day {
    fn save(row: &UsageSummary) -> Option<Self> {
        // NOTE(2026-12-26): Parsing decimal JSON can move the last bit of a cost. Preserve the exact amounts used by weekly and monthly sums.
        Some(Self {
            date: row.date.clone()?,
            tokens: [
                row.input_tokens,
                row.output_tokens,
                row.cache_creation_tokens,
                row.cache_read_tokens,
            ],
            cost: row.total_cost.to_bits(),
            models: row.models_used.clone(),
            breakdowns: row
                .model_breakdowns
                .iter()
                .map(|m| Model {
                    name: m.model_name.clone(),
                    tokens: [
                        m.input_tokens,
                        m.output_tokens,
                        m.cache_creation_tokens,
                        m.cache_read_tokens,
                    ],
                    creation_1h: m.cache_creation_1h_tokens,
                    cost: m.cost.to_bits(),
                    missing: m.missing_pricing,
                    estimated: m.estimated_pricing,
                    stored: m.stored_cost.map(f64::to_bits),
                })
                .collect(),
        })
    }

    fn restore(self) -> UsageSummary {
        let [
            input_tokens,
            output_tokens,
            cache_creation_tokens,
            cache_read_tokens,
        ] = self.tokens;
        UsageSummary {
            date: Some(self.date),
            input_tokens,
            output_tokens,
            cache_creation_tokens,
            cache_read_tokens,
            total_cost: f64::from_bits(self.cost),
            models_used: self.models,
            model_breakdowns: self
                .breakdowns
                .into_iter()
                .map(|m| {
                    let [
                        input_tokens,
                        output_tokens,
                        cache_creation_tokens,
                        cache_read_tokens,
                    ] = m.tokens;
                    ModelBreakdown {
                        model_name: m.name,
                        input_tokens,
                        output_tokens,
                        cache_creation_tokens,
                        cache_read_tokens,
                        cache_creation_1h_tokens: m.creation_1h,
                        cost: f64::from_bits(m.cost),
                        missing_pricing: m.missing,
                        estimated_pricing: m.estimated,
                        stored_cost: m.stored.map(f64::from_bits),
                        ..ModelBreakdown::default()
                    }
                })
                .collect(),
            ..DailyAccumulator::default().into_summary()
        }
    }
}

fn signature(key: &[u8; 32], bytes: &[u8]) -> ring::digest::Digest {
    let mut hash = Context::new(&SHA256);
    hash.update(b"ccusage-claude-days-1");
    hash.update(key);
    hash.update(bytes);
    hash.finish()
}

pub(super) fn encode(key: &[u8; 32], mut bytes: Vec<u8>, rows: &[UsageSummary]) -> Option<Vec<u8>> {
    let index_len = u32::try_from(bytes.len()).ok()?;
    if rows.is_empty() {
        return None;
    }
    let rows = rows.iter().map(Day::save).collect::<Option<Vec<_>>>()?;
    serde_json::to_writer(&mut bytes, &rows).ok()?;
    if bytes.len() > MAX_BYTES - 36 {
        return None;
    }
    bytes.extend_from_slice(&index_len.to_le_bytes());
    bytes.extend_from_slice(signature(key, &bytes).as_ref());
    Some(bytes)
}

pub(super) fn decode<'a>(
    key: &[u8; 32],
    bytes: &'a [u8],
) -> Option<(Archive<'a>, Vec<UsageSummary>)> {
    let (body, digest) = bytes.split_at_checked(bytes.len().checked_sub(32)?)?;
    if signature(key, body).as_ref() != digest {
        return None;
    }
    let (data, len) = body.split_last_chunk::<4>()?;
    let (index, rows) = data.split_at_checked(u32::from_le_bytes(*len) as usize)?;
    let archive = Archive::decode(index)?;
    let rows = serde_json::from_slice::<Vec<Day>>(rows).ok()?;
    Some((archive, rows.into_iter().map(Day::restore).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_cost_bits_ttl_breakdowns_and_display_order() {
        let cost = f64::from_bits(0x3fa0_0000_0000_0021);
        let row = UsageSummary {
            date: Some("2026-01-01".to_owned()),
            total_cost: cost,
            models_used: vec!["first".to_owned(), "second".to_owned()],
            model_breakdowns: vec![
                ModelBreakdown {
                    model_name: "second".to_owned(),
                    input_tokens: u64::MAX,
                    output_tokens: 4,
                    cache_creation_tokens: 42,
                    cache_creation_1h_tokens: Some(12),
                    cache_read_tokens: u64::MAX - 5,
                    cost,
                    missing_pricing: true,
                    estimated_pricing: true,
                    stored_cost: Some(cost),
                    ..ModelBreakdown::default()
                },
                ModelBreakdown {
                    model_name: "first".to_owned(),
                    ..ModelBreakdown::default()
                },
            ],
            ..DailyAccumulator::default().into_summary()
        };
        let bytes = serde_json::to_vec(&Day::save(&row).unwrap()).unwrap();
        let restored = serde_json::from_slice::<Day>(&bytes).unwrap().restore();
        assert_eq!(
            restored.model_breakdowns[0].stored_cost.unwrap().to_bits(),
            cost.to_bits()
        );
        assert_eq!(
            serde_json::to_vec(&restored).unwrap(),
            serde_json::to_vec(&row).unwrap()
        );
    }
}
