//! What a bill someone else paid leaves between the user and the payer (#374).
//!
//! The transaction's amount is the user's whole share, because that is what they spent. The
//! split with the payer is what is still owed: the share less the part the user paid.
//!
//! | Share | User paid | Split |
//! | --- | --- | --- |
//! | 30.00 | nothing | -30.00, they owe the payer |
//! | 30.00 | 10.00 | -20.00 |
//! | 30.00 | 30.00 | 0.00 |
//! | 30.00 | 40.00 | 10.00, the payer owes them, but never more than the payer is short |
//!
//! Every place that stores or compares such a split uses [`split_with_payer`].

use std::str::FromStr;

use bigdecimal::BigDecimal;
use diesel::prelude::*;
use uuid::Uuid;

use crate::errors::ApiError;
use crate::models::debt_transaction_metadata::{DebtTransactionMetadata, ExpenseParticipantInput};
use crate::models::{Person, PersonSplitConfig, SplitProvider};
use crate::repositories;
use crate::schema::{debt_transaction_metadata, split_providers, transaction_splits, transactions};
use crate::services::split_sync_service::extract_external_user_id;
use crate::utils::encryption;

/// The split that goes with a transaction of `amount`, of which the user paid `paid`.
///
/// `payer_short` is the payer's own share less what they paid. It only matters when the user
/// paid more than their share: the rest of that is owed by others on the bill.
///
/// Money that came in (a positive amount) is owed to the user whole.
pub fn split_with_payer(
    amount: &BigDecimal,
    paid: &BigDecimal,
    payer_short: &BigDecimal,
) -> BigDecimal {
    let zero = BigDecimal::from(0);
    if *amount > zero {
        return amount.clone();
    }
    let split = amount + paid;
    if split <= zero {
        split
    } else {
        split.min(payer_short.clone().max(zero))
    }
}

/// Who is who among the stored participants of a bill.
pub struct BillPeople {
    /// The user's own ids on the split providers
    own_ids: Vec<String>,
    payer_id: Option<String>,
    payer_name: String,
}

impl BillPeople {
    pub fn new(
        payer: &Person,
        payer_config: Option<&PersonSplitConfig>,
        providers: &[SplitProvider],
    ) -> Self {
        let own_ids = providers
            .iter()
            // Another provider's ids mean other people.
            .filter(|p| payer_config.is_none_or(|config| config.split_provider_id == p.id))
            .filter_map(own_id_on)
            .collect();
        Self {
            own_ids,
            payer_id: payer_config.map(|config| config.external_user_id.clone()),
            payer_name: payer.name.to_lowercase(),
        }
    }

    pub fn read_conn(conn: &mut PgConnection, payer_person_id: Uuid) -> Result<Self, ApiError> {
        let payer = repositories::person::find_by_id_conn(conn, payer_person_id)?;
        let config =
            repositories::person_split_config::find_by_person_id_conn(conn, payer_person_id)?;
        let providers = split_providers::table
            .filter(split_providers::user_id.eq(payer.user_id))
            .load::<SplitProvider>(conn)?;
        Ok(Self::new(&payer, config.as_ref(), &providers))
    }

    fn is_payer(&self, participant: &ExpenseParticipantInput) -> bool {
        match (&self.payer_id, id_of(participant)) {
            (Some(payer_id), Some(id)) => payer_id == id,
            _ => participant.name.to_lowercase() == self.payer_name,
        }
    }

    /// The user among the participants, when something says so: their own id, or having none.
    pub fn known_own<'a>(
        &self,
        participants: &'a [ExpenseParticipantInput],
    ) -> Option<&'a ExpenseParticipantInput> {
        participants
            .iter()
            .find(|p| id_of(p).is_some_and(|id| self.own_ids.iter().any(|own| own == id)))
            .or_else(|| {
                participants
                    .iter()
                    .find(|p| !self.is_payer(p) && id_of(p).is_none())
            })
    }

    /// [`Self::known_own`], else the first participant who isn't the payer.
    pub fn own<'a>(
        &self,
        participants: &'a [ExpenseParticipantInput],
    ) -> Option<&'a ExpenseParticipantInput> {
        self.known_own(participants)
            .or_else(|| participants.iter().find(|p| !self.is_payer(p)))
    }

    /// The split with the payer of a transaction of `amount`. Without participants, nothing
    /// says that the user paid a part.
    pub fn split(
        &self,
        amount: &BigDecimal,
        participants: Option<&[ExpenseParticipantInput]>,
    ) -> BigDecimal {
        let participants = participants.unwrap_or_default();
        let paid = self
            .own(participants)
            .map(|own| number(&own.paid_share))
            .unwrap_or_default();
        let payer_short = participants
            .iter()
            .find(|p| self.is_payer(p))
            .map(|payer| number(&payer.owed_share) - number(&payer.paid_share))
            .unwrap_or_default();
        split_with_payer(amount, &paid, &payer_short)
    }
}

/// Bring the payer's split in line with the amount and the participants stored for the
/// transaction. Does nothing to a transaction the user paid.
pub fn store_split_conn(conn: &mut PgConnection, transaction_id: Uuid) -> Result<(), ApiError> {
    let Some(metadata) = debt_transaction_metadata::table
        .filter(debt_transaction_metadata::transaction_id.eq(transaction_id))
        .first::<DebtTransactionMetadata>(conn)
        .optional()?
    else {
        return Ok(());
    };
    let amount = transactions::table
        .find(transaction_id)
        .select(transactions::amount)
        .first::<BigDecimal>(conn)?;
    let participants = metadata
        .expense_participants
        .and_then(|json| serde_json::from_value::<Vec<ExpenseParticipantInput>>(json).ok());
    let split = BillPeople::read_conn(conn, metadata.payer_person_id)?
        .split(&amount, participants.as_deref());
    diesel::update(
        transaction_splits::table
            .filter(transaction_splits::transaction_id.eq(transaction_id))
            .filter(transaction_splits::person_id.eq(metadata.payer_person_id))
            .filter(transaction_splits::amount.ne(&split)),
    )
    .set(transaction_splits::amount.eq(&split))
    .execute(conn)?;
    Ok(())
}

fn own_id_on(provider: &SplitProvider) -> Option<String> {
    let encrypted = provider.credentials.get("encrypted")?.as_str()?;
    let credentials = encryption::decrypt_credentials(encrypted)
        .inspect_err(|e| tracing::error!("Unreadable credentials {}: {}", provider.id, e))
        .ok()?;
    extract_external_user_id(&credentials)
}

fn id_of(participant: &ExpenseParticipantInput) -> Option<&str> {
    participant
        .external_user_id
        .as_deref()
        .filter(|id| !id.is_empty())
}

fn number(text: &str) -> BigDecimal {
    BigDecimal::from_str(text.trim()).unwrap_or_default()
}
