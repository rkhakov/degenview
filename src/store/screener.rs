use super::Store;
use crate::model::screener::{Column, Filters};

pub const KEY: &str = "screener.hiddenColumns";
const FILTERS_KEY: &str = "screener.filters";

impl Store {
    /// The filters last chosen in any panel; `None` before the first choice.
    pub fn screener_filters(&self) -> Option<Filters> {
        self.setting(FILTERS_KEY)
    }

    pub fn set_screener_filters(&self, filters: &Filters) -> rusqlite::Result<()> {
        self.set_setting(FILTERS_KEY, filters)
    }

    pub fn screener_hidden_columns(&self) -> Vec<Column> {
        let saved = self.setting::<Vec<Column>>(KEY).unwrap_or_default();
        Column::HIDEABLE
            .into_iter()
            .filter(|column| saved.contains(column))
            .collect()
    }

    pub fn set_screener_hidden_columns(&self, hidden: &[Column]) -> rusqlite::Result<()> {
        let hidden: Vec<Column> = Column::HIDEABLE
            .into_iter()
            .filter(|column| hidden.contains(column))
            .collect();
        self.set_setting(KEY, &hidden)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::screener::{Basis, ChangeSort, Sort};

    #[test]
    fn filters_round_trip_and_an_unreadable_value_is_none() {
        let store = Store::open_in_memory().expect("store");
        assert_eq!(store.screener_filters(), None, "nothing chosen yet");
        let sorts = [
            Sort::Change(ChangeSort::FallFirst),
            Sort::Other {
                column: Column::Volume,
                descending: false,
            },
        ];
        for sort in sorts {
            let filters = Filters {
                min_volume: 1.5e6,
                highlight: 2.5,
                sort,
                ..Filters::new(Basis::UtcDay)
            };
            store.set_screener_filters(&filters).expect("save");
            assert_eq!(store.screener_filters(), Some(filters));
        }
        store.set_setting(FILTERS_KEY, &"spot").expect("save");
        assert_eq!(store.screener_filters(), None);
    }

    #[test]
    fn hidden_columns_round_trip_and_default_to_none() {
        let store = Store::open_in_memory().expect("store");
        assert!(store.screener_hidden_columns().is_empty(), "nothing saved");

        store
            .set_screener_hidden_columns(&[Column::Volume, Column::Ticker, Column::Trades])
            .expect("save");
        assert_eq!(
            store.screener_hidden_columns(),
            [Column::Trades, Column::Volume],
            "read back in the table's order, without the ticker"
        );

        store.set_screener_hidden_columns(&[]).expect("save");
        assert!(store.screener_hidden_columns().is_empty());

        store.set_setting(KEY, &"every other column").expect("save");
        assert!(
            store.screener_hidden_columns().is_empty(),
            "an unreadable value shows every column"
        );
        store.set_setting(KEY, &["Ticker", "Price"]).expect("save");
        assert_eq!(
            store.screener_hidden_columns(),
            [Column::Price],
            "a saved ticker is never hidden"
        );
    }
}
