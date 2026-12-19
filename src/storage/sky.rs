use super::*;
use chrono::{Datelike, NaiveDate};

#[derive(serde::Serialize, Clone)]
pub struct Star {
    pub x: usize,
    pub y: usize,
}

#[derive(serde::Serialize, Clone)]
pub struct SkyDay {
    pub date: String,
    pub label: String,
    pub count: usize,
    pub stars: Vec<Star>,
}

impl SkyDay {
    fn new(day: NaiveDate, view: TodoView, count: usize) -> Self {
        // Begin near the center, then trace a zigzag before filling in the
        // edges. Keep positions stable as new stars appear during the day.
        let mut seed = day.num_days_from_ce() as u32
            ^ if view == TodoView::Work {
                0x12345678
            } else {
                0
            };
        let mut next = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 16) as usize
        };
        let flip_x = next() % 2 == 0;
        let flip_y = next() % 2 == 0;
        let stars = [
            (1, 2),
            (2, 0),
            (3, 2),
            (4, 1),
            (5, 2),
            (4, 3),
            (2, 3),
            (0, 2),
            (0, 1),
            (1, 0),
            (3, 0),
            (5, 1),
            (5, 0),
            (4, 0),
            (3, 1),
            (2, 1),
            (1, 1),
            (0, 0),
            (0, 3),
            (1, 3),
            (2, 2),
            (3, 3),
            (4, 2),
            (5, 3),
        ]
        .into_iter()
        .take(count)
        .map(|(col, row)| {
            let x = 10 + col * 15 + next() % 6;
            let y = 8 + row * 11 + next() % 6;
            Star {
                x: if flip_x { 100 - x } else { x },
                y: if flip_y { 54 - y } else { y },
            }
        })
        .collect();
        Self {
            date: day.to_string(),
            label: day.format("%a").to_string(),
            count,
            stars,
        }
    }
}

impl Store {
    pub fn sky(&self, view: TodoView, today: NaiveDate) -> Result<Vec<SkyDay>> {
        let start = today - chrono::Days::new(6);
        let mut days = self.db.prepare_cached(
            "SELECT day,count(*) FROM stars WHERE view_name=?1 AND day BETWEEN ?2 AND ?3 GROUP BY day"
        )?;
        let counts = days
            .query_map(
                params![view.name(), start.to_string(), today.to_string()],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as usize)),
            )?
            .collect::<Result<HashMap<_, _>, _>>()?;
        Ok((0..7)
            .map(|i| {
                let day = start + chrono::Days::new(i);
                SkyDay::new(
                    day,
                    view,
                    counts.get(&day.to_string()).copied().unwrap_or_default(),
                )
            })
            .collect())
    }

    pub(crate) fn write_toggle(
        &mut self,
        key: Key,
        todo: &Todo,
        day: NaiveDate,
    ) -> Result<(Key, bool)> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let saved = write_row(&tx, self.view, Some(key), Some(todo))?;
        let changed = if todo.parent.is_some() {
            check_hierarchy(&tx)?;
            false
        } else {
            set_star(&tx, self.view, day, key.id, todo.done)?
        };
        tx.commit()?;
        Ok((saved, changed))
    }
}

pub(super) fn set_star(
    db: &Connection,
    view: TodoView,
    day: NaiveDate,
    id: Uuid,
    done: bool,
) -> Result<bool> {
    let sql = if done {
        "INSERT INTO stars VALUES (?1,?2,?3) ON CONFLICT DO NOTHING"
    } else {
        "DELETE FROM stars WHERE view_name=?1 AND day=?2 AND todo_id=?3"
    };
    Ok(db.execute(sql, params![view.name(), day.to_string(), id])? > 0)
}
