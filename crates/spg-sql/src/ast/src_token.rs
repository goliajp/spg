//! What a [`SrcToken`] records: the token index and how the name was written.

use super::SrcToken;

impl SrcToken {
    /// A name with no place in any statement.
    pub const NONE: Self = Self(u32::MAX);

    const WHOLE_ROW: u32 = 1 << 31;
    const IN_CATALOG: u32 = 1 << 30;
    const FLAGS: u32 = Self::WHOLE_ROW | Self::IN_CATALOG;

    /// The name that starts at token `index`.
    #[must_use]
    pub fn at(index: usize) -> Self {
        Self(u32::try_from(index).unwrap_or(u32::MAX) & !Self::FLAGS)
    }

    /// A `name.*` in an expression at token `index`: the whole row of the
    /// FROM item `name`, which no column answers to.
    #[must_use]
    pub fn whole_row_at(index: usize) -> Self {
        Self(Self::at(index).0 | Self::WHOLE_ROW)
    }

    /// Written `name.*`, see [`Self::whole_row_at`].
    #[must_use]
    pub fn is_whole_row(self) -> bool {
        self.0 != u32::MAX && self.0 & Self::WHOLE_ROW != 0
    }

    /// The same place, of a name written in `pg_catalog`: a collation
    /// spelled `pg_catalog.name`, which names a built-in or nothing.
    #[must_use]
    pub fn in_catalog(self) -> Self {
        match self.index() {
            Some(_) => Self(self.0 | Self::IN_CATALOG),
            None => self,
        }
    }

    /// Written in `pg_catalog`, see [`Self::in_catalog`].
    #[must_use]
    pub fn is_in_catalog(self) -> bool {
        self.0 != u32::MAX && self.0 & Self::IN_CATALOG != 0
    }

    /// The same place, of a column: a `name.*` spread into its columns.
    #[must_use]
    pub fn of_a_column(self) -> Self {
        self.index().map_or(Self::NONE, Self::at)
    }

    /// The token index, or `None` when there is no place to point at.
    #[must_use]
    pub fn index(self) -> Option<usize> {
        (self.0 != u32::MAX).then_some((self.0 & !Self::FLAGS) as usize)
    }
}

impl PartialEq for SrcToken {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl core::hash::Hash for SrcToken {
    fn hash<H: core::hash::Hasher>(&self, _: &mut H) {}
}

impl Default for SrcToken {
    fn default() -> Self {
        Self::NONE
    }
}
