//! A single row in the list.

use crate::markup::Styled;

#[derive(Debug, Clone, Default)]
pub struct Entry {
    /// What is shown (and matched/highlighted). Plain text has no spans.
    pub display: Styled,
    /// Additional text that is matched but not shown (keywords, exec, ...).
    pub meta: String,
    /// Icon name (themed) or absolute path.
    pub icon: Option<String>,
    pub urgent: bool,
    pub active: bool,
    pub nonselectable: bool,
    /// Always shown, regardless of the filter.
    pub permanent: bool,
    /// Mode specific payload (index into the mode's own data).
    pub id: usize,
}

impl Entry {
    pub fn new(text: impl Into<String>) -> Entry {
        Entry { display: Styled::plain(text), ..Default::default() }
    }

    pub fn with_id(mut self, id: usize) -> Entry {
        self.id = id;
        self
    }

    pub fn with_icon(mut self, icon: Option<String>) -> Entry {
        self.icon = icon;
        self
    }

    pub fn text(&self) -> &str {
        &self.display.text
    }
}
