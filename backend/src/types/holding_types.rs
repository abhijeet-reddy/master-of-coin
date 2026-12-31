//! The value lists of the units x price tables. They are TEXT columns with a CHECK.

use diesel::deserialize::{self, FromSql};
use diesel::pg::Pg;
use diesel::serialize::{self, Output, ToSql};
use diesel::sql_types::Text;
use serde::{Deserialize, Serialize};
use std::io::Write;

macro_rules! text_enum {
    ($(#[$meta:meta])* $name:ident { $($(#[$note:meta])* $variant:ident = $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(
            Debug,
            Clone,
            Copy,
            PartialEq,
            Eq,
            Hash,
            Serialize,
            Deserialize,
            diesel::AsExpression,
            diesel::FromSqlRow,
        )]
        #[diesel(sql_type = Text)]
        pub enum $name {
            $($(#[$note])* #[serde(rename = $text)] $variant),+
        }

        impl $name {
            pub fn as_str(&self) -> &'static str {
                match self {
                    $(Self::$variant => $text),+
                }
            }
        }

        impl ToSql<Text, Pg> for $name {
            fn to_sql<'b>(&'b self, out: &mut Output<'b, '_, Pg>) -> serialize::Result {
                out.write_all(self.as_str().as_bytes())?;
                Ok(serialize::IsNull::No)
            }
        }

        impl FromSql<Text, Pg> for $name {
            fn from_sql(bytes: diesel::pg::PgValue) -> deserialize::Result<Self> {
                match bytes.as_bytes() {
                    $(value if value == $text.as_bytes() => Ok(Self::$variant),)+
                    _ => Err(concat!("Unrecognized value for ", stringify!($name)).into()),
                }
            }
        }
    };
}

text_enum! {
    /// How an account's value is worked out.
    ValueMethod {
        /// Units x latest price + cash.
        Units = "UNITS",
        /// The sum of the account's transactions: entered by hand or synced.
        Ledger = "LEDGER",
    }
}

text_enum! {
    HoldingKind {
        Stock = "STOCK",
        Fund = "FUND",
        Crypto = "CRYPTO",
    }
}

text_enum! {
    HoldingChangeKind {
        /// What the account held when it was first valued by units.
        Start = "START",
        Buy = "BUY",
        Sell = "SELL",
        /// The user set the total.
        Correction = "CORRECTION",
        /// The user set the cash.
        Cash = "CASH",
        /// Units of a vest arrived, and the user may have set the cash.
        Vest = "VEST",
    }
}

text_enum! {
    VestStatus {
        Scheduled = "SCHEDULED",
        Received = "RECEIVED",
        NotVested = "NOT_VESTED",
    }
}

text_enum! {
    PriceSourceType {
        Eodhd = "EODHD",
        AlphaVantage = "ALPHA_VANTAGE",
        /// Typed by hand.
        User = "USER",
    }
}

impl HoldingKind {
    /// Whether it trades every day, weekends included.
    pub fn trades_daily(&self) -> bool {
        matches!(self, Self::Crypto)
    }
}

impl PriceSourceType {
    /// The name shown to the user.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Eodhd => "EODHD",
            Self::AlphaVantage => "Alpha Vantage",
            Self::User => "you",
        }
    }
}
