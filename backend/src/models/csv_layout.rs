//! Which column is which in a bank's CSV, as the user matched them (#445).
//!
//! The web app reads the file. The server only remembers the choice.

use diesel::prelude::*;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::errors::ApiError;
use crate::schema::csv_layouts;

const MAX_COLUMNS: usize = 100;
const MAX_NAME_CHARS: usize = 200;

/// How a date such as 03/04/2026 reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DateOrder {
    Dmy,
    Mdy,
    Ymd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    In,
    Out,
}

/// Where the amounts are. Columns are counted from 0.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AmountColumns {
    One {
        column: usize,
        /// What an amount with no minus is.
        plain: Direction,
        /// The column that says debit or credit, when that decides instead.
        direction_column: Option<usize>,
    },
    Two {
        money_out: usize,
        money_in: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CsvColumns {
    pub date: usize,
    /// `None` while every date the user has imported could be read one way only.
    pub date_order: Option<DateOrder>,
    pub description: usize,
    pub amounts: AmountColumns,
}

impl CsvColumns {
    fn used(&self) -> Vec<usize> {
        let mut used = vec![self.date, self.description];
        match &self.amounts {
            AmountColumns::One {
                column,
                direction_column,
                ..
            } => {
                used.push(*column);
                used.extend(direction_column);
            }
            AmountColumns::Two {
                money_out,
                money_in,
            } => used.extend([money_out, money_in]),
        }
        used
    }
}

/// The columns of one kind of file. In requests and responses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CsvLayout {
    /// The column names in order, in lower case with single spaces.
    pub header: Vec<String>,
    pub columns: CsvColumns,
}

impl CsvLayout {
    /// The row to store, if the layout makes sense.
    pub fn into_row(self, user_id: Uuid) -> Result<CsvLayoutRow, ApiError> {
        let refuse = |why: &str| Err(ApiError::Validation(why.to_string()));
        let count = self.header.len();
        if !(2..=MAX_COLUMNS).contains(&count) {
            return refuse("A file needs between 2 and 100 columns");
        }
        let fits = |n: &String| n.chars().count() <= MAX_NAME_CHARS && !n.contains(['\n', '\0']);
        if !self.header.iter().all(fits) {
            return refuse("A column name is too long or has a line break in it");
        }
        if self.columns.used().iter().any(|&c| c >= count) {
            return refuse("A chosen column is not in the file");
        }
        if let AmountColumns::Two {
            money_out,
            money_in,
        } = self.columns.amounts
            && money_out == money_in
        {
            return refuse("Money in and money out can't be the same column");
        }
        Ok(CsvLayoutRow {
            user_id,
            header: self.header.join("\n"),
            picks: serde_json::to_value(self.columns).map_err(|_| ApiError::Internal)?,
        })
    }
}

#[derive(Debug, Clone, Queryable, Selectable, Insertable)]
#[diesel(table_name = csv_layouts)]
pub struct CsvLayoutRow {
    pub user_id: Uuid,
    pub header: String,
    /// [`CsvColumns`] as JSON.
    pub picks: serde_json::Value,
}

impl TryFrom<CsvLayoutRow> for CsvLayout {
    type Error = serde_json::Error;

    fn try_from(row: CsvLayoutRow) -> Result<Self, Self::Error> {
        Ok(Self {
            header: row.header.split('\n').map(str::to_string).collect(),
            columns: serde_json::from_value(row.picks)?,
        })
    }
}
