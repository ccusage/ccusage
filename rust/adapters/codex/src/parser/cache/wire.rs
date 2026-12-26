use super::{
    CodexOwnershipMarker as Marker, CodexRawUsage, CodexServiceTier as Tier, MAX_PAYLOAD, Record,
    Rollout,
};

const REVISION: &[u8] = env!("CCUSAGE_ROLLOUT_REVISION").as_bytes();

fn put_text(out: &mut Vec<u8>, text: Option<&str>) -> Option<()> {
    // NOTE(2026-12-25): Validated identifiers cannot be empty. Reserve zero length for a missing identifier.
    let text = text.unwrap_or_default();
    let len = u16::try_from(text.len()).ok()?;
    out.extend(len.to_le_bytes());
    out.extend_from_slice(text.as_bytes());
    Some(())
}

impl Rollout {
    pub(super) fn encode(&self) -> Option<Vec<u8>> {
        if self.compactions.len() > MAX_PAYLOAD / size_of::<(String, i64)>() {
            return None;
        }
        let mut out = REVISION.to_vec();
        out.extend([u8::from(self.is_session_meta), u8::from(self.spawned)]);
        put_text(&mut out, self.session_id.as_deref())?;
        put_text(&mut out, self.parent_id.as_deref())?;
        put_text(&mut out, self.lineage_parent_id.as_deref())?;
        out.push(u8::from(self.timestamp.is_some()));
        if let Some(ms) = self.timestamp {
            out.extend(ms.to_le_bytes());
        }
        out.extend(u32::try_from(self.compactions.len()).ok()?.to_le_bytes());
        for (id, ms) in &self.compactions {
            put_text(&mut out, Some(id))?;
            out.extend(ms.to_le_bytes());
            if out.len() > MAX_PAYLOAD {
                return None;
            }
        }
        out.extend(u32::try_from(self.records.len()).ok()?.to_le_bytes());
        for record in &self.records {
            match record {
                Record::Marker(marker, thread) => {
                    out.push(match marker {
                        Marker::UsageRecord => 0,
                        Marker::ThreadSettings => 1,
                    });
                    put_text(&mut out, thread.as_deref())?;
                }
                Record::Usage {
                    timestamp,
                    activity,
                    model,
                    fallback,
                    tier,
                    usage,
                    response,
                    record,
                } => {
                    out.push(2);
                    out.extend(timestamp.to_le_bytes());
                    put_text(&mut out, Some(activity))?;
                    put_text(&mut out, Some(model))?;
                    out.push(u8::from(*fallback));
                    out.push(match tier {
                        None => 0,
                        Some(Tier::Standard) => 1,
                        Some(Tier::Fast) => 2,
                        Some(Tier::Flex) => 3,
                        Some(Tier::Ultrafast) => 4,
                    });
                    out.extend(usage.input_tokens.to_le_bytes());
                    out.extend(usage.cached_input_tokens.to_le_bytes());
                    out.extend(usage.cache_creation_tokens.to_le_bytes());
                    out.extend(usage.output_tokens.to_le_bytes());
                    out.extend(usage.reasoning_output_tokens.to_le_bytes());
                    out.extend(usage.total_tokens.to_le_bytes());
                    put_text(&mut out, response.as_deref())?;
                    put_text(&mut out, record.as_deref())?;
                }
            }
            if out.len() > MAX_PAYLOAD {
                return None;
            }
        }
        (out.len() <= MAX_PAYLOAD).then_some(out)
    }

    pub(super) fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > MAX_PAYLOAD {
            return None;
        }
        let mut input = Input(bytes.strip_prefix(REVISION)?);
        let is_session_meta = input.flag()?;
        let spawned = input.flag()?;
        let session_id = input.identifier()?;
        let parent_id = input.identifier()?;
        let lineage_parent_id = input.identifier()?;
        let timestamp = if input.flag()? {
            Some(input.timestamp()?)
        } else {
            None
        };
        let mut compactions = Vec::new();
        for _ in 0..input.count::<(String, i64)>(11)? {
            compactions.push((input.identifier()??, input.timestamp()?));
        }
        let count = input.count::<Record>(3)?;
        let mut records = Vec::with_capacity(count);
        for _ in 0..count {
            records.push(input.record()?);
        }
        input.0.is_empty().then_some(Self {
            is_session_meta,
            spawned,
            session_id,
            parent_id,
            lineage_parent_id,
            timestamp,
            compactions,
            records,
        })
    }
}

struct Input<'a>(&'a [u8]);

impl Input<'_> {
    fn byte(&mut self) -> Option<u8> {
        self.0.split_off_first().copied()
    }

    fn flag(&mut self) -> Option<bool> {
        match self.byte()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    fn timestamp(&mut self) -> Option<i64> {
        Some(i64::from_le_bytes(self.0.split_off(..8)?.try_into().ok()?))
    }

    fn counter(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.0.split_off(..8)?.try_into().ok()?))
    }

    fn count<T>(&mut self, min_bytes: usize) -> Option<usize> {
        let n =
            usize::try_from(u32::from_le_bytes(self.0.split_off(..4)?.try_into().ok()?)).ok()?;
        super::limits::fits_count(n, size_of::<T>(), min_bytes, MAX_PAYLOAD, self.0.len())
            .then_some(n)
    }

    fn text(&mut self) -> Option<&str> {
        let len = usize::from(u16::from_le_bytes(self.0.split_off(..2)?.try_into().ok()?));
        str::from_utf8(self.0.split_off(..len)?).ok()
    }

    fn identifier(&mut self) -> Option<Option<String>> {
        let text = self.text()?;
        (text.len() <= 256).then(|| (!text.is_empty()).then(|| text.to_owned()))
    }

    fn record(&mut self) -> Option<Record> {
        match self.byte()? {
            0 => Some(Record::Marker(Marker::UsageRecord, self.identifier()?)),
            1 => Some(Record::Marker(Marker::ThreadSettings, self.identifier()?)),
            2 => Some(Record::Usage {
                timestamp: self.timestamp()?,
                activity: self.text()?.to_owned(),
                model: self.identifier()??,
                fallback: self.flag()?,
                tier: match self.byte()? {
                    0 => None,
                    1 => Some(Tier::Standard),
                    2 => Some(Tier::Fast),
                    3 => Some(Tier::Flex),
                    4 => Some(Tier::Ultrafast),
                    _ => return None,
                },
                usage: CodexRawUsage {
                    input_tokens: self.counter()?,
                    cached_input_tokens: self.counter()?,
                    cache_creation_tokens: self.counter()?,
                    output_tokens: self.counter()?,
                    reasoning_output_tokens: self.counter()?,
                    total_tokens: self.counter()?,
                },
                response: self.identifier()?,
                record: self.identifier()?,
            }),
            _ => None,
        }
    }
}
