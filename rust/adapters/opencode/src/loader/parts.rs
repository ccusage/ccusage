use std::sync::Arc;

use crate::parser::{NativeLink, part_native_session_id};

// NOTE(2026-12-02, #2626): Newer OpenCode moves message content to session_part, so the Claude Code session link for a claude-agent row comes from its parts ordered by ordinal.
pub(super) struct PartLinks<'a>(Option<sqlite::Statement<'a>>);

impl<'a> PartLinks<'a> {
    pub(super) fn new(connection: &'a sqlite::Connection) -> Self {
        let statement = connection
            .prepare("SELECT data FROM session_part WHERE message_id = ?1 ORDER BY ordinal");
        Self(statement.ok())
    }

    pub(super) fn resolve(
        &mut self,
        link: NativeLink,
        message_id: Option<&str>,
    ) -> Option<Arc<str>> {
        match link {
            NativeLink::None => None,
            NativeLink::Session(session) => Some(session),
            NativeLink::InParts => self.session(message_id?),
        }
    }

    fn session(&mut self, message_id: &str) -> Option<Arc<str>> {
        let statement = self.0.as_mut()?;
        statement.reset().ok()?;
        statement.bind((1, message_id)).ok()?;
        let mut session = None;
        while session.is_none() && matches!(statement.next(), Ok(sqlite::State::Row)) {
            session = statement
                .read::<String, _>(0)
                .ok()
                .and_then(|data| part_native_session_id(&data));
        }
        // NOTE(2026-12-02, #2626): Reset releases the statement's read cursor until the next lookup.
        let _ = statement.reset();
        session
    }
}
