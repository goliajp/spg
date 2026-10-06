//! The zone database an engine reads named time zones from by default:
//! the system zoneinfo directory where there is a standard library, none
//! where there is not. A host may install its own.

#[cfg(feature = "std")]
pub(crate) const OFFSET: Option<crate::TzOffsetFn> = Some(spg_tzif::tz_offset_at);
#[cfg(feature = "std")]
pub(crate) const LOCALIZE: Option<crate::TzLocalizeFn> = Some(spg_tzif::tz_local_to_utc);
#[cfg(feature = "std")]
pub(crate) const CANON: Option<crate::TzCanonFn> = Some(spg_tzif::tz_canonical);
#[cfg(feature = "std")]
pub(crate) const ABBREV: Option<crate::TzAbbrevFn> = Some(spg_tzif::tz_abbrev_at);
#[cfg(feature = "std")]
pub(crate) const ALL: Option<crate::TzAllFn> = Some(spg_tzif::tz_all_at);

#[cfg(not(feature = "std"))]
pub(crate) const OFFSET: Option<crate::TzOffsetFn> = None;
#[cfg(not(feature = "std"))]
pub(crate) const LOCALIZE: Option<crate::TzLocalizeFn> = None;
#[cfg(not(feature = "std"))]
pub(crate) const CANON: Option<crate::TzCanonFn> = None;
#[cfg(not(feature = "std"))]
pub(crate) const ABBREV: Option<crate::TzAbbrevFn> = None;
#[cfg(not(feature = "std"))]
pub(crate) const ALL: Option<crate::TzAllFn> = None;
