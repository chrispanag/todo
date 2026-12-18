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

pub fn excerpt(text: &str, range: Range<usize>) -> (String, Range<usize>) {
    // Start at the matching line, cropping long prefixes at a word boundary.
    let before = &text[..range.start];
    let line = before.rsplit_once('\n').map_or(before, |(_, line)| line);
    let mut snippet = if line.chars().nth(24).is_some() {
        let (start, _) = line.char_indices().rev().nth(15).unwrap();
        let tail = &line[start..];
        let context = tail
            .split_once(char::is_whitespace)
            .map_or(tail, |(_, rest)| rest);
        format!("…{context}")
    } else {
        line.to_owned()
    };
    let start = snippet.len();
    snippet.push_str(&text[range.clone()]);
    snippet.extend(
        text[range.end..]
            .chars()
            .take(100)
            .take_while(|&ch| ch != '\n'),
    );
    (
        snippet.replace(['\t', '\r'], " "),
        start..start + range.len(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_preserves_short_titles_and_highlight_offsets_in_long_notes() {
        let title = "File last year's budget report";
        assert_eq!(excerpt(title, 17..23), (title.into(), 17..23));
        let note = "First line\n🚉 Verify the travel budget and research passes.\nLast line";
        let start = note.find("budget").unwrap();
        let (text, highlight) = excerpt(note, start..start + 6);
        assert_eq!(text, "🚉 Verify the travel budget and research passes.");
        assert_eq!(&text[highlight], "budget");
        let long = format!("{}travel budget", "Café ".repeat(20));
        let (text, highlight) = excerpt(&long, long.len() - 6..long.len());
        assert!(text.starts_with('…'));
        assert!(text.ends_with("travel budget"));
        assert_eq!(&text[highlight], "budget");
    }
}
