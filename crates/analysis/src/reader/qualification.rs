//! Read-only qualification of a small native journey's sealed workload.
//! The caller independently resolves the current catalog and media. Recompute
//! once per distinct interval so even a valid payload copied with its digest
//! from another job cannot satisfy the journey.
use super::*;
use crate::{Member, Scope, pcm::Cursor, spectral, spectral_summary};
use media_core::{MediaSource, VerifiedSource};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

pub struct ExpectedWorkload<'a> {
    pub catalog: [u8; 16],
    pub scope: &'a Scope,
    pub products: &'a [Output],
    pub members: &'a [Member],
    pub missing: Option<i64>,
    pub dismissed: bool,
}

impl AnalysisReader {
    pub fn verify_workload(
        &mut self,
        leader: RequestId,
        expected: ExpectedWorkload<'_>,
    ) -> Result<()> {
        let tx = self.0.transaction()?;
        let ids = requests::group(&tx, leader)?;
        let batch = (expected.products.len() > 1).then_some(leader);
        let control = if expected.dismissed {
            "canceled"
        } else {
            "active"
        };
        ensure!(
            !expected.members.is_empty() && !ids.is_empty() && ids.len() == expected.products.len(),
            "Incomplete workload"
        );
        let tracks: HashSet<_> = expected.members.iter().map(|m| m.track).collect();
        ensure!(
            tracks.len() == expected.members.len()
                && expected.missing.is_none_or(|t| !tracks.contains(&t)),
            "Ambiguous expected membership"
        );
        let generation = requests::info(&tx, leader)?.generation;
        for (&id, &product) in ids.iter().zip(expected.products) {
            let r = requests::info(&tx, id)?;
            ensure!(
                r.catalog == expected.catalog
                    && &r.scope == expected.scope
                    && r.batch == batch
                    && r.sealed
                    && r.generation == generation
                    && r.control == control
                    && !r.retry_pending
                    && r.resolution_error.is_none()
                    && r.output == product,
                "Unexpected request {}",
                id.0
            );
            let count: i64 = tx.query_row(
                "SELECT count(*) FROM members WHERE request=?",
                [id.0],
                |r| r.get(0),
            )?;
            ensure!(
                count == tracks.len() as i64 + i64::from(expected.missing.is_some()),
                "Unexpected membership"
            );
            if let Some(track) = expected.missing {
                ensure!(
                    tx.prepare(
                        "SELECT 1 FROM members WHERE request=? AND track=? AND canceled=?
                    AND binding_state='unavailable' AND job IS NULL"
                    )?
                    .exists(params![id.0, track, expected.dismissed])?,
                    "Expected an unavailable Track"
                );
            }
        }
        let mut verified = HashSet::new();
        for member in expected.members {
            let mut reference = Vec::new();
            for (&id, &product) in ids.iter().zip(expected.products) {
                let job = tx
                    .prepare_cached(
                        "SELECT job FROM members WHERE request=? AND track=?
                     AND canceled=0 AND binding_state IS NULL",
                    )?
                    .query_row(params![id.0, member.track], |r| r.get(0))
                    .with_context(|| {
                        format!(
                            "Track {}, request {} has no current job",
                            member.track, id.0
                        )
                    })?;
                verify_product(&tx, member, job, product, &mut reference, &mut verified)?;
            }
        }
        Ok(())
    }
}

fn verify_product(
    tx: &rusqlite::Transaction<'_>,
    member: &Member,
    job: i64,
    product: Output,
    reference: &mut Vec<(Output, Vec<u8>)>,
    verified: &mut HashSet<(i64, i64)>,
) -> Result<()> {
    let spec = &member.target.spec;
    let engine = product.engine();
    // Check each binding, even when another Track already verified the bytes.
    ensure!(tx.prepare_cached(
        "SELECT 1 FROM jobs WHERE id=? AND key=? AND source=? AND spec=? AND engine=? AND producer=?
         AND state='ready' AND obsolete=0 AND computation IS NOT NULL"
    )?.exists(params![
        job, store::recipe_key(spec, product)?, spec.source_key()?, serde_json::to_string(spec)?,
        engine.name, engine.producer()
    ])?, "Track {} has the wrong job for {product:?}", member.track);
    if !verified.insert((job, product as i64)) {
        return Ok(());
    }

    // A summary-only request has no preview member. Verify the input through
    // the frozen dependency edge, including its bytes and producer.
    let count: i64 = tx.query_row(
        "SELECT count(*) FROM job_dependencies WHERE job=?",
        [job],
        |r| r.get(0),
    )?;
    ensure!(
        count == engine.dependencies.len() as i64,
        "Unexpected input manifest"
    );
    for &input in engine.dependencies {
        let prerequisite = tx
            .prepare_cached(
                "SELECT d.prerequisite FROM job_dependencies d
             JOIN artifacts a ON a.job=d.prerequisite AND a.product=d.product
             WHERE d.job=? AND d.product=? AND d.digest=a.digest",
            )?
            .query_row(params![job, input as i64], |r| r.get(0))
            .context("Mismatched prerequisite")?;
        verify_product(tx, member, prerequisite, input, reference, verified)?;
    }
    // Already bound above. This checks the computation without installing
    // one. The connection is read-only throughout.
    store::bind_computation(tx, job)?;
    let (data, digest): (Vec<u8>, [u8; 32]) = tx.query_row(
        "SELECT data,digest FROM artifacts WHERE job=? AND product=?",
        params![job, product as i64],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    ensure!(
        <[u8; 32]>::from(Sha256::digest(&data)) == digest,
        "Bad product digest"
    );
    (engine.validate_payload)(spec, product, &data)?;
    if reference.is_empty() {
        *reference = reproduce(&member.target)?;
    }
    ensure!(
        reference
            .iter()
            .any(|(output, bytes)| *output == product && *bytes == data),
        "Track {} has incorrect {product:?} bytes",
        member.track
    );
    Ok(())
}

fn reproduce(target: &Target) -> Result<Vec<(Output, Vec<u8>)>> {
    let alive = || true;
    let source = VerifiedSource::open_while(target.path(), &alive)?;
    ensure!(
        source.revision().as_bytes() == &target.container,
        "Source changed during qualification"
    );
    let spec = &target.spec;
    let reader =
        MediaSource::from_file_while(source.reader()?, &alive)?.select(Some(spec.stream.id))?;
    let mut cursor = Cursor::new(&source, reader, false, spec.first, &alive)?;
    let mut products = Vec::new();
    spectral::measure(
        &mut cursor,
        vec![spectral::Measurement::new(spec.clone())?],
        &alive,
        |_| true,
        |_| Ok(()),
        |_, measurement| {
            products = measurement.finish(true, true)?;
            Ok(())
        },
    )?;
    source.revalidate_while(&alive)?;
    let preview = &products
        .iter()
        .find(|(kind, _)| *kind == Output::SpectralPreview)
        .context("Missing reference preview")?
        .1;
    products.push((
        Output::SpectralSummary,
        spectral_summary::summarize(spec, preview)?,
    ));
    Ok(products)
}
