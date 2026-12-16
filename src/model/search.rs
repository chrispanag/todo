use super::{List, Uuid};
use regex::RegexBuilder;
use std::ops::Range;

pub struct Hit {
    pub index: usize,
    pub id: Uuid,
    pub title: Option<Range<usize>>,
    pub description: Option<Range<usize>>,
}

#[derive(Default)]
pub struct SearchResults {
    pub hits: Vec<Hit>,
    pub selected: usize,
}

impl SearchResults {
    pub fn new(list: &List, query: &str, preferred: Option<Uuid>) -> Self {
        let query = query.trim();
        // Literal Unicode case-insensitive matches, with byte ranges in the original text.
        let Ok(pattern) = RegexBuilder::new(&regex::escape(query))
            .case_insensitive(true)
            .build()
        else {
            return Self::default();
        };
        let find = |text: &str| {
            pattern
                .find(text)
                .filter(|m| !m.is_empty())
                .map(|m| m.range())
        };
        let hits: Vec<_> = list
            .ordered_indices(true)
            .into_iter()
            .filter_map(|index| {
                let item = &list.items[index];
                let title = find(&item.todo.title);
                let description = find(&item.todo.description);
                (query.is_empty() || title.is_some() || description.is_some()).then_some(Hit {
                    index,
                    id: item.key.id,
                    title,
                    description,
                })
            })
            .collect();
        let selected = preferred
            .and_then(|id| hits.iter().position(|hit| hit.id == id))
            .unwrap_or(0);
        Self { hits, selected }
    }

    pub fn selected_id(&self) -> Option<Uuid> {
        self.hits.get(self.selected).map(|hit| hit.id)
    }

    pub fn step(&mut self, offset: isize) {
        self.selected = self
            .selected
            .saturating_add_signed(offset)
            .min(self.hits.len().saturating_sub(1));
    }
}

impl List {
    pub fn select_result(&mut self, id: Uuid) {
        if let Some(i) = self.index(id) {
            self.completed_expanded |= self.in_completed(i);
            self.selected = Some(i);
        }
    }
}
