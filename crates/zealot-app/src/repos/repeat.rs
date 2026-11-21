use std::fmt::Debug;

use chrono::NaiveDate;
use zealot_domain::{
    account::Account,
    common::id::Id,
    repeat::{RepeatEntryCore, UpdateRepeatEntryDto},
};

use crate::repos::common::RepoError;

pub trait RepeatRepo: Debug + Send + Sync {
    // Get the status for each repeat for a day.
    fn get_for_day(
        &self,
        day: &NaiveDate,
        account: &Account,
    ) -> Result<Vec<RepeatEntryCore>, RepoError>;

    // Get the status for each repeat across an inclusive date range.
    fn get_for_range(
        &self,
        start: &NaiveDate,
        end: &NaiveDate,
        account: &Account,
    ) -> Result<Vec<RepeatEntryCore>, RepoError>;

    // For the item with a repeat type, set what occurred
    // on that day (complete, skip, etc.).
    // A "Not Complete" status marks the day's entry deleted. Returns the
    // entry written, if any; the same row is reused for the same day.
    fn set_status(
        &self,
        dto: &UpdateRepeatEntryDto,
        account: &Account,
    ) -> Result<Option<Id>, RepoError>;

    // The entry for this item and day: the live one, else the newest deleted one.
    fn find_entry_id(
        &self,
        item_id: i64,
        date: &str,
        account: &Account,
    ) -> Result<Option<Id>, RepoError>;
}
