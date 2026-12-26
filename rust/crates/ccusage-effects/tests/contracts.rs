use ccusage_effects::{
    Step,
    publication::{Discard, Publish, Staging, Write, commit},
};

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

    fn write(step: Step<'_, Self, Write<'_>>) -> Result<(), Failure> {
        let (stage, Write(bytes)) = step.into_parts();
        if stage.failure == Some(Failure::Write) {
            stage.pending.extend(bytes.iter().take(1));
            return Err(Failure::Write);
        }
        stage.pending.extend_from_slice(bytes);
        Ok(())
    }

    fn publish(step: Step<'_, Self, Publish>) -> Result<(), Failure> {
        let (stage, Publish) = step.into_parts();
        assert_ne!(stage.failure, Some(Failure::Write));
        if stage.failure == Some(Failure::Publish) {
            return Err(Failure::Publish);
        }
        *stage.visible = std::mem::take(&mut stage.pending);
        Ok(())
    }

    fn discard(step: Step<'_, Self, Discard>) {
        let (stage, Discard) = step.into_parts();
        assert!(!*stage.discarded);
        *stage.discarded = true;
        stage.pending.clear();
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
    use ccusage_effects::{
        Step,
        bounded::{Prefix, Source, read},
    };

    struct Input<'a> {
        remaining: &'a [u8],
        fail: bool,
    }

    impl Source for Input<'_> {
        type Error = &'static str;

        fn read_prefix(step: Step<'_, Self, Prefix<'_>>) -> Result<(), Self::Error> {
            let (input, Prefix { cap, bytes }) = step.into_parts();
            assert!(bytes.is_empty());
            let count = usize::try_from(cap)
                .unwrap_or(usize::MAX)
                .min(input.remaining.len());
            let (frame, rest) = input.remaining.split_at(count);
            bytes.extend_from_slice(frame);
            input.remaining = rest;
            if input.fail {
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

mod pipe {
    use ccusage_effects::{
        Step,
        pipe::{Close, Pipe, Wait, deliver},
    };

    struct Stub<'a> {
        write: Result<(), &'static str>,
        wait: Result<(), &'static str>,
        calls: &'a mut Vec<&'static str>,
    }

    impl Pipe for Stub<'_> {
        type Error = &'static str;

        fn write_and_close(step: Step<'_, Self, Close>) -> Result<(), Self::Error> {
            let (pipe, Close) = step.into_parts();
            pipe.calls.push("close");
            pipe.write
        }

        fn wait(step: Step<'_, Self, Wait>) -> Result<(), Self::Error> {
            let (pipe, Wait) = step.into_parts();
            pipe.calls.push("wait");
            pipe.wait
        }
    }

    #[test]
    fn every_delivery_closes_then_waits_and_reports_filter_failure_first() {
        for write in [Ok(()), Err("write")] {
            for wait in [Ok(()), Err("wait")] {
                let mut calls = Vec::new();
                let pipe = Stub {
                    write,
                    wait,
                    calls: &mut calls,
                };
                assert_eq!(deliver(pipe), wait.and(write));
                assert_eq!(calls, ["close", "wait"]);
            }
        }
    }
}
