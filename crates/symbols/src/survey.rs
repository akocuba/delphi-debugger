//! Everything in the debug information that the reader cannot use, not only the
//! first place. Holds numbers and texts of this project, nothing from the file
//! that is a name.

use std::collections::BTreeSet;
use std::time::Duration;

use crate::{Damage, DebugInfoCounts};

/// More kinds of trouble are only counted.
const MOST_GROUPS: usize = 20;
const MOST_EXAMPLES: usize = 3;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Survey {
    /// Where the debug information begins in the file.
    pub start: usize,
    pub sections: usize,
    /// In the order they were met in the directory.
    pub tables: Vec<TableTotal>,
    pub names: usize,
    /// Read as longer than their length says, and where the first one is. No
    /// program seen so far has one. A wrong one moves all names behind it.
    pub long_names: usize,
    pub first_long_name: Option<usize>,
    pub types: usize,
    pub modules: usize,
    pub procedures: usize,
    pub files: usize,
    /// What a reader that leaves out the unusable places would know.
    pub usable: DebugInfoCounts,
    /// Entries for lines that are left out, because their address lies behind the
    /// section. The rest of the file is used, so they do not count below.
    pub lost_lines: Vec<Place>,
    /// How many places cannot be used.
    pub total: usize,
    /// The ones in tables that belong to no single module.
    pub in_shared_tables: usize,
    /// Modules with at least one such place.
    pub damaged_modules: BTreeSet<u16>,
    /// The same trouble in the same kind of record, in the order it was met.
    pub groups: Vec<Group>,
}

/// All tables of one kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TableTotal {
    pub kind: u16,
    pub count: usize,
    pub bytes: usize,
    pub elapsed: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub count: usize,
    /// The first ones.
    pub examples: Vec<Place>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub damage: Damage,
    /// Nothing in the directory of the tables.
    pub table: Option<Table>,
    pub record: Option<Record>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Table {
    pub kind: u16,
    /// 0 for tables that belong to no single module.
    pub module: u16,
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record {
    pub start: usize,
    pub length: u16,
    pub kind: u16,
}

impl Survey {
    /// The one a strict reader stops at.
    pub fn first(&self) -> Option<Damage> {
        let group = self.groups.first()?;
        group.examples.first().map(|place| place.damage)
    }

    pub(crate) fn add_table(&mut self, table: &Table) {
        let bytes = table.end.saturating_sub(table.start);
        match self.find_table(table.kind) {
            Some(total) => {
                total.count = total.count.saturating_add(1);
                total.bytes = total.bytes.saturating_add(bytes);
            }
            None => self.tables.push(TableTotal {
                kind: table.kind,
                count: 1,
                bytes,
                elapsed: Duration::ZERO,
            }),
        }
    }

    pub(crate) fn add_time(&mut self, kind: u16, elapsed: Duration) {
        if let Some(total) = self.find_table(kind) {
            total.elapsed = elapsed;
        }
    }

    pub(crate) fn add_place(&mut self, place: Place) {
        self.total = self.total.saturating_add(1);
        match place.table {
            Some(table) if table.module != 0 => {
                self.damaged_modules.insert(table.module);
            }
            _ => self.in_shared_tables = self.in_shared_tables.saturating_add(1),
        }
        let describe = |place: &Place| {
            let table = place.table.map(|table| table.kind);
            (
                place.damage.reason,
                table,
                place.record.map(|record| record.kind),
            )
        };
        let wanted = describe(&place);
        let mut groups = self.groups.iter_mut();
        let known = groups.find(|group| group.examples.first().map(describe) == Some(wanted));
        if let Some(group) = known {
            group.count = group.count.saturating_add(1);
            if group.examples.len() < MOST_EXAMPLES {
                group.examples.push(place);
            }
        } else if self.groups.len() < MOST_GROUPS {
            self.groups.push(Group {
                count: 1,
                examples: vec![place],
            });
        }
    }

    fn find_table(&mut self, kind: u16) -> Option<&mut TableTotal> {
        self.tables.iter_mut().find(|total| total.kind == kind)
    }
}
