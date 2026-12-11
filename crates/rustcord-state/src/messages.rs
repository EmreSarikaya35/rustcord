use std::collections::VecDeque;

use rustcord_proto::Id;
use rustcord_proto::gateway::MessageUpdate;
use rustcord_proto::model::Message;

/// Most messages kept in memory for one channel.
pub const MAX_MESSAGES_PER_CHANNEL: usize = 200;

/// A bounded window onto one channel's history, ordered oldest to newest.
#[derive(Debug)]
pub(crate) struct MessageBuffer {
    messages: VecDeque<Message>,
    /// Whether the window reaches the newest message. When the user scrolls
    /// far back, the newest messages are dropped and live messages can no
    /// longer be appended without leaving a gap.
    at_latest: bool,
    /// Whether older history may exist before the start of the window.
    has_older: bool,
}

impl MessageBuffer {
    pub(crate) fn latest(messages: Vec<Message>) -> Self {
        let mut buffer = Self {
            messages: VecDeque::new(),
            at_latest: true,
            has_older: true,
        };
        for message in messages {
            buffer.insert(message);
        }
        buffer.trim_oldest();
        buffer
    }

    pub(crate) fn window(messages: Vec<Message>, at_latest: bool) -> Self {
        let mut buffer = Self::latest(messages);
        buffer.at_latest = at_latest;
        buffer
    }

    pub(crate) fn iter(&self) -> impl ExactSizeIterator<Item = &Message> + DoubleEndedIterator {
        self.messages.iter()
    }

    pub(crate) fn is_at_latest(&self) -> bool {
        self.at_latest
    }

    pub(crate) fn has_older(&self) -> bool {
        self.has_older
    }

    pub(crate) fn mark_history_start(&mut self) {
        self.has_older = false;
    }

    fn position(&self, id: Id) -> Result<usize, usize> {
        self.messages.binary_search_by_key(&id, |m| m.id)
    }

    /// Inserts in id order. Returns false if the message is already present.
    fn insert(&mut self, message: Message) -> bool {
        match self.position(message.id) {
            Ok(_) => false,
            Err(index) => {
                self.messages.insert(index, message);
                true
            }
        }
    }

    fn trim_oldest(&mut self) {
        while self.messages.len() > MAX_MESSAGES_PER_CHANNEL {
            self.messages.pop_front();
            self.has_older = true;
        }
    }

    fn trim_newest(&mut self) {
        while self.messages.len() > MAX_MESSAGES_PER_CHANNEL {
            self.messages.pop_back();
            self.at_latest = false;
        }
    }

    /// Adds a live message. Returns whether the window changed.
    pub(crate) fn push_live(&mut self, message: Message) -> bool {
        if !self.at_latest {
            return false;
        }
        let inserted = self.insert(message);
        self.trim_oldest();
        inserted
    }

    /// Adds a page of older history. Returns whether the window changed.
    pub(crate) fn prepend(&mut self, page: Vec<Message>) -> bool {
        let mut changed = false;
        for message in page {
            changed |= self.insert(message);
        }
        self.trim_newest();
        changed
    }

    pub(crate) fn update(&mut self, update: &MessageUpdate) -> bool {
        let Ok(index) = self.position(update.id) else {
            return false;
        };
        let message = &mut self.messages[index];
        if let Some(content) = &update.content {
            message.content.clone_from(content);
        }
        if let Some(edited) = &update.edited_timestamp {
            message.edited_timestamp = Some(edited.clone());
        }
        if let Some(mentions) = &update.mentions {
            message.mentions.clone_from(mentions);
        }
        if let Some(everyone) = update.mention_everyone {
            message.mention_everyone = everyone;
        }
        if let Some(attachments) = &update.attachments {
            message.attachments.clone_from(attachments);
        }
        if let Some(embeds) = &update.embeds {
            message.embeds.clone_from(embeds);
        }
        if let Some(reactions) = &update.reactions {
            message.reactions.clone_from(reactions);
        }
        if let Some(pinned) = update.pinned {
            message.pinned = pinned;
        }
        if let Some(flags) = update.flags {
            message.flags = flags;
        }
        true
    }

    pub(crate) fn get(&self, id: Id) -> Option<&Message> {
        self.position(id).ok().map(|index| &self.messages[index])
    }

    pub(crate) fn edit_reactions(
        &mut self,
        id: Id,
        edit: impl FnOnce(&mut Vec<rustcord_proto::model::Reaction>),
    ) -> bool {
        match self.position(id) {
            Ok(index) => {
                edit(&mut self.messages[index].reactions);
                true
            }
            Err(_) => false,
        }
    }

    pub(crate) fn edit(&mut self, id: Id, edit: impl FnOnce(&mut Message)) -> bool {
        match self.position(id) {
            Ok(index) => {
                edit(&mut self.messages[index]);
                true
            }
            Err(_) => false,
        }
    }

    pub(crate) fn remove(&mut self, id: Id) -> bool {
        match self.position(id) {
            Ok(index) => {
                self.messages.remove(index);
                true
            }
            Err(_) => false,
        }
    }
}
