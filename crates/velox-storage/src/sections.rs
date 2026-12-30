//! Scrubber sections of the sorted library wall.

use crate::library::{library_union, order_clause};
use crate::sort::index_letter;
use crate::util::{current_revision, now_epoch_sec};
use crate::{StorageError, VeloxDatabase};
use rusqlite::{params_from_iter, Row};
use velox_model::library::{
    LibraryFilter, LibrarySection, LibrarySections, LibrarySort, SectionLabel, SortDirection,
};

/// No time zone is further than this from UTC.
const MAX_OFFSET_MINUTES: u32 = 24 * 60;

impl VeloxDatabase {
    /// Returns the runs of equal labels of the wall that
    /// [`Self::get_library_page`] pages through with the same filter, sort and
    /// direction, with the total and revision read in the same transaction.
    ///
    /// Labels follow the sort: first letter for titles, release year, the
    /// month added at `utc_offset_minutes` east of UTC, or the rating rounded
    /// to one decimal. Sorting by last played has no sections.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn get_library_sections(
        &self,
        filter: &LibraryFilter,
        sort: LibrarySort,
        direction: SortDirection,
        utc_offset_minutes: i32,
    ) -> Result<LibrarySections, StorageError> {
        self.get_library_sections_at(filter, sort, direction, utc_offset_minutes, now_epoch_sec())
    }

    /// [`Self::get_library_sections`] with an explicit current time, which the
    /// long-unwatched filter counts its days from.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn get_library_sections_at(
        &self,
        filter: &LibraryFilter,
        sort: LibrarySort,
        direction: SortDirection,
        utc_offset_minutes: i32,
        now_epoch_sec: i64,
    ) -> Result<LibrarySections, StorageError> {
        if sort == LibrarySort::LastPlayed {
            return Err(StorageError::InvalidData(
                "sorting by last played has no sections".into(),
            ));
        }
        if utc_offset_minutes.unsigned_abs() > MAX_OFFSET_MINUTES {
            return Err(StorageError::InvalidData(format!(
                "UTC offset of {utc_offset_minutes} minutes"
            )));
        }
        let offset_sec = i64::from(utc_offset_minutes) * 60;
        let mut conn = self.read_conn()?;
        let tx = conn.transaction()?;
        let revision = current_revision(&tx)?;
        let need_progress = filter.watched.is_some();
        let (with_clause, inner, params) = library_union(filter, need_progress, now_epoch_sec);
        // Only the column the labels come from is read.
        let column = match sort {
            LibrarySort::Title => "sort_key",
            LibrarySort::Year => "year",
            LibrarySort::Rating => "rating",
            _ => "added_at",
        };
        let sql = format!(
            "{with_clause}SELECT {column} FROM ({inner}) ORDER BY {}",
            order_clause(sort, direction)
        );
        let mut sections: Vec<LibrarySection> = Vec::new();
        let mut total = 0_u64;
        {
            let mut stmt = tx.prepare(&sql)?;
            let mut rows = stmt.query(params_from_iter(params.iter()))?;
            while let Some(row) = rows.next()? {
                let label = label_of(row, sort, offset_sec)?;
                if sections.last().is_none_or(|last| last.label != label) {
                    sections.push(LibrarySection {
                        label,
                        start_index: total,
                    });
                }
                total += 1;
            }
        }
        tx.commit()?;
        Ok(LibrarySections {
            sections,
            total,
            revision,
        })
    }
}

fn label_of(row: &Row<'_>, sort: LibrarySort, offset_sec: i64) -> rusqlite::Result<SectionLabel> {
    Ok(match sort {
        LibrarySort::Title => {
            let key = row.get_ref(0)?.as_str().unwrap_or_default();
            SectionLabel::Letter(index_letter(key))
        }
        LibrarySort::Year => SectionLabel::Year(
            row.get::<_, Option<i64>>(0)?
                .and_then(|year| u16::try_from(year).ok()),
        ),
        LibrarySort::Rating => SectionLabel::Rating(
            row.get::<_, Option<f64>>(0)?
                .map(|rating| (rating * 10.0).round() / 10.0),
        ),
        _ => {
            let local = row.get::<_, i64>(0)?.saturating_add(offset_sec);
            let (year, month) = year_and_month(local.div_euclid(86_400));
            SectionLabel::Month { year, month }
        }
    })
}

/// Gregorian year and month of a day counted from 1970-01-01.
fn year_and_month(days: i64) -> (i32, u8) {
    // Counted in eras of 400 years that start on 1 March, so that the leap day
    // is the last day of a year.
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let march_month = (5 * day_of_year + 2) / 153;
    let month = if march_month < 10 {
        march_month + 3
    } else {
        march_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year as i32, month as u8)
}
