//! Products of a fixed input, pinned by producer. An output whose bytes
//! change must change its producer, so stored products of the earlier
//! output are outdated rather than mixed with the new ones. Decoder changes
//! that alter decoded samples change `media_core::DECODE_REVISION`.
use super::*;
use analysis_core::ENGINES;
use std::fmt::Write as _;

/// `output producer digest`, one line per product of the fixture.
const GOLDEN: &str = include_str!("golden_products.txt");

#[test]
fn product_bytes_change_only_with_their_producer() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("golden.au");
    audio(&path, 48000, 11)?;
    let profile = dir.path().join("profile");
    let c = Coordinator::open(&profile, Default::default())?;
    let whole = Target::bind(&path, None, CueSpan::default())?;
    let region = BoundSource::open(&path, None)?.frames(8000, 40000)?;
    for engine in ENGINES {
        for &output in engine.outputs {
            let target = if output == Output::CenterResidual {
                &region
            } else {
                &whole
            };
            let id = submit(&c, &format!("{output:?}"), 1, target, output)?;
            wait(&c, id, |s| s.fulfilled == 1)?;
        }
    }
    drop(c);
    let db = Connection::open(profile.join(analysis_core::schema::FILE_NAME))?;
    let mut actual = String::new();
    let mut rows = db.prepare(
        "SELECT a.product, j.producer, lower(hex(a.digest)) FROM artifacts a JOIN jobs j ON j.id = a.job
         UNION ALL
         SELECT 3, j.producer, lower(hex(c.digest)) || '@' || c.first FROM center_residual_chunks c JOIN jobs j ON j.id = c.job
         ORDER BY 1, 2, 3",
    )?;
    let mut query = rows.query([])?;
    while let Some(row) = query.next()? {
        let (product, producer, digest): (i64, String, String) =
            (row.get(0)?, row.get(1)?, row.get(2)?);
        writeln!(actual, "{product} {producer} {digest}")?;
    }
    let expected = GOLDEN.replace("\r\n", "\n");
    assert!(
        actual == expected,
        "Products of the fixture changed. If the producer changed deliberately, \
         record the new lines in tests/lifecycle/golden_products.txt. If only a \
         digest changed, the producer must change too (an engine revision, or \
         media_core::DECODE_REVISION for decoded samples).\n--- recorded\n{expected}--- actual\n{actual}"
    );
    Ok(())
}
