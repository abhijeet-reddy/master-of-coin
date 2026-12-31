//! The value lists of the units x price tables and of Zerodha's products. They are TEXT
//! columns with a CHECK.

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
        /// The daily price files of the NSE and the BSE.
        IndiaExchanges = "INDIA_EXCHANGES",
        /// The daily fund prices of India's fund association.
        Amfi = "AMFI",
        /// What Zerodha gave as the last price when the units were read.
        Zerodha = "ZERODHA",
        /// The average price paid, for want of any market price.
        Cost = "COST",
    }
}

text_enum! {
    /// What an account follows at Zerodha. One sign-in serves both.
    ZerodhaProduct {
        /// Shares and exchange-traded funds.
        Kite = "KITE",
        /// Mutual funds.
        Coin = "COIN",
    }
}

impl ZerodhaProduct {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Kite => "Kite",
            Self::Coin => "Coin",
        }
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
            Self::IndiaExchanges => "NSE and BSE",
            Self::Amfi => "AMFI",
            Self::Zerodha => "Zerodha",
            Self::Cost => "your average cost",
        }
    }
}
