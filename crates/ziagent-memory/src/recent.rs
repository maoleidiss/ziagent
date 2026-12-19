use std::sync::Arc;

use ziagent_core::completion::Message;
use ziagent_core::conversation::pairing::safe_start;

use crate::HeuristicTokenCounter;

pub trait Recent: Send + Sync {
    fn start(&self, messages: &[Arc<Message>]) -> usize;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LastMessages(pub usize);

impl Recent for LastMessages {
    fn start(&self, messages: &[Arc<Message>]) -> usize {
        messages.len().saturating_sub(self.0)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct TokenBudget {
    pub max_tokens: usize,
}

impl TokenBudget {
    pub fn new(max_tokens: usize) -> Self {
        Self { max_tokens }
    }
}

impl Recent for TokenBudget {
    fn start(&self, messages: &[Arc<Message>]) -> usize {
        let counter = HeuristicTokenCounter::default();
        let mut budget = self.max_tokens;
        let mut start = messages.len();
        for (index, message) in messages.iter().enumerate().rev() {
            let cost = counter.count(message);
            if cost > budget {
                break;
            }
            budget -= cost;
            start = index;
        }
        start
    }
}

pub fn view<'m>(messages: &'m [Arc<Message>], recent: &dyn Recent) -> &'m [Arc<Message>] {
    let start = safe_start(messages, recent.start(messages));
    messages.get(start..).unwrap_or_default()
}
