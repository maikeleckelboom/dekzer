//! Canonical, ordered, hashed views of stored data.
//!
//! A store declares sections: a name and a query whose columns are the
//! meaning of one kind of datum, with every row ordered completely. Two
//! stores then compare by meaning rather than by table layout, which is how
//! a conversion or an upgrade proves it preserved what it must.
use anyhow::{Context, Result};
use rusqlite::{Connection, types::ValueRef};
use sha2::{Digest, Sha256};

/// One section of a view: its name, row count and digest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    pub name: &'static str,
    pub rows: u64,
    pub digest: String,
}

/// A store's canonical view, section by section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct View(pub Vec<Section>);

impl View {
    /// Reads every section. Each section's tables must exist.
    pub fn read(db: &Connection, sections: &[(&'static str, &str)]) -> Result<Self> {
        sections
            .iter()
            .map(|&(name, sql)| section(db, name, sql).with_context(|| format!("Read {name}")))
            .collect::<Result<_>>()
            .map(Self)
    }

    /// The sections whose meaning differs, with both summaries.
    pub fn differences(&self, other: &View) -> Vec<String> {
        let mut differences: Vec<String> = self
            .0
            .iter()
            .zip(&other.0)
            .filter(|(a, b)| a != b)
            .map(|(a, b)| {
                format!(
                    "{}: {} rows {} / {} rows {}",
                    a.name,
                    a.rows,
                    &a.digest[..12],
                    b.rows,
                    &b.digest[..12]
                )
            })
            .collect();
        if self.0.len() != other.0.len() {
            differences.push(format!(
                "{} sections / {} sections",
                self.0.len(),
                other.0.len()
            ));
        }
        differences
    }
}

fn section(db: &Connection, name: &'static str, sql: &str) -> Result<Section> {
    let mut stmt = db.prepare(sql)?;
    let columns = stmt.column_count();
    let mut rows = stmt.query([])?;
    let mut hash = Sha256::new();
    let mut count = 0;
    while let Some(row) = rows.next()? {
        count += 1;
        for i in 0..columns {
            // Type, length and bytes, so distinct values never encode alike.
            let (tag, bytes): (u8, Vec<u8>) = match row.get_ref(i)? {
                ValueRef::Null => (0, vec![]),
                ValueRef::Integer(v) => (1, v.to_le_bytes().to_vec()),
                ValueRef::Real(v) => (2, v.to_le_bytes().to_vec()),
                ValueRef::Text(v) => (3, v.to_vec()),
                ValueRef::Blob(v) => (4, v.to_vec()),
            };
            hash.update([tag]);
            hash.update((bytes.len() as u64).to_le_bytes());
            hash.update(&bytes);
        }
    }
    Ok(Section {
        name,
        rows: count,
        digest: crate::hex(&hash.finalize()),
    })
}
