use ccusage_effects::publication::{Permit, Staging, commit};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Failure {
    Write,
    Publish,
}

struct Stage<'a> {
    visible: &'a mut Vec<u8>,
    pending: Vec<u8>,
    failure: Option<Failure>,
    discarded: &'a mut bool,
}

impl Staging for Stage<'_> {
    type Error = Failure;

    fn write(&mut self, _: Permit<Self>, bytes: &[u8]) -> Result<(), Failure> {
        if self.failure == Some(Failure::Write) {
            self.pending.extend(bytes.iter().take(1));
            return Err(Failure::Write);
        }
        self.pending.extend_from_slice(bytes);
        Ok(())
    }

    fn publish(&mut self, _: Permit<Self>) -> Result<(), Failure> {
        assert_ne!(self.failure, Some(Failure::Write));
        if self.failure == Some(Failure::Publish) {
            return Err(Failure::Publish);
        }
        *self.visible = std::mem::take(&mut self.pending);
        Ok(())
    }

    fn discard(&mut self, _: Permit<Self>) {
        assert!(!*self.discarded);
        *self.discarded = true;
        self.pending.clear();
    }
}

#[test]
fn publication_exposes_only_complete_writes_and_preserves_the_first_error() {
    for failure in [None, Some(Failure::Write), Some(Failure::Publish)] {
        let mut visible = b"old".to_vec();
        let mut discarded = false;
        let stage = Stage {
            visible: &mut visible,
            pending: Vec::new(),
            failure,
            discarded: &mut discarded,
        };
        assert_eq!(commit(stage, b"new"), failure.map_or(Ok(()), Err));
        assert_eq!(visible, if failure.is_some() { b"old" } else { b"new" });
        assert_eq!(discarded, failure.is_some());
    }
}

#[cfg(feature = "alloc")]
mod bounded {
    use ccusage_effects::bounded::{Source, read};

    struct Input<'a> {
        remaining: &'a [u8],
        fail: bool,
    }

    impl Source for Input<'_> {
        type Error = &'static str;

        fn read_prefix(&mut self, cap: u64, bytes: &mut Vec<u8>) -> Result<(), Self::Error> {
            assert!(bytes.is_empty());
            let count = usize::try_from(cap)
                .unwrap_or(usize::MAX)
                .min(self.remaining.len());
            let (frame, rest) = self.remaining.split_at(count);
            bytes.extend_from_slice(frame);
            self.remaining = rest;
            if self.fail {
                Err("interrupted")
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn only_a_complete_frame_survives_a_read() {
        let mut source = Input {
            remaining: b"abcd",
            fail: false,
        };
        let mut bytes = b"previous".to_vec();
        assert_eq!(read(&mut source, u64::MAX, &mut bytes), Ok(false));
        assert_eq!(source.remaining, b"abcd");
        assert!(bytes.is_empty());
        assert_eq!(read(&mut source, 0, &mut bytes), Ok(false));
        assert_eq!(source.remaining, b"bcd");
        assert!(bytes.is_empty());
        assert_eq!(read(&mut source, 1, &mut bytes), Ok(false));
        assert_eq!(source.remaining, b"d");
        assert!(bytes.is_empty());
        assert_eq!(read(&mut source, 1, &mut bytes), Ok(true));
        assert_eq!(bytes, b"d");
        assert_eq!(read(&mut source, 0, &mut bytes), Ok(true));
        assert!(bytes.is_empty());
        source.remaining = b"partial";
        source.fail = true;
        assert_eq!(read(&mut source, 20, &mut bytes), Err("interrupted"));
        assert!(bytes.is_empty());
    }
}
