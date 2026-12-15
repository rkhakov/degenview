//! The screener's hidden columns, kept as one `setting` every tab shares.

use super::Store;
use crate::model::screener::Column;

pub const KEY: &str = "screener.hiddenColumns";

impl Store {
    /// The columns the screener leaves out, in the table's order; none when nothing was saved or
    /// the saved value cannot be decoded. The ticker is never among them.
    pub fn screener_hidden_columns(&self) -> Vec<Column> {
        let saved = self.setting::<Vec<Column>>(KEY).unwrap_or_default();
        Column::HIDEABLE
            .into_iter()
            .filter(|column| saved.contains(column))
            .collect()
    }

    /// Saves `hidden`; the ticker, which cannot be hidden, is left out of it.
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
