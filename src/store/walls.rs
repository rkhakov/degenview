//! What the walls panel was last set to list: one `setting`, kept on this computer.

use super::Store;
use crate::model::walls::Filters;

const KEY: &str = "walls.filters";

impl Store {
    pub fn walls_filters(&self) -> Filters {
        self.setting(KEY).unwrap_or_default()
    }

    pub fn set_walls_filters(&self, filters: &Filters) -> rusqlite::Result<()> {
        self.set_setting(KEY, filters)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::walls::{Column, Sides, Sort, Threshold};
    use degenview_market_core::exchange::Market;

    #[test]
    fn filters_are_kept_and_what_a_saved_row_lacks_is_the_default() {
        let store = Store::open_in_memory().expect("open");
        assert_eq!(store.walls_filters(), Filters::default());
        let filters = Filters {
            market: Market::Spot,
            sides: Sides::Asks,
            threshold: Threshold {
                size: 1.5e6,
                strength: 4.5,
                within: 0.5,
                minutes: 0.0,
            },
            min_volume: 1e9,
            sort: Sort {
                column: Column::Distance,
                descending: false,
            },
            hidden: vec![Column::Minutes],
        };
        store.set_walls_filters(&filters).expect("write");
        assert_eq!(store.walls_filters(), filters);

        let older = serde_json::json!({ "min_volume": 5e6, "threshold": { "size": 1e6 } });
        store.set_setting(KEY, &older).expect("write");
        let read = store.walls_filters();
        assert_eq!((read.min_volume, read.threshold.size), (5e6, 1e6));
        assert_eq!(read.threshold.strength, Threshold::default().strength);
    }
}
